// The system's choosers, through `CranposeFilePicker` and the present activity.

use std::{
    future::Future,
    pin::Pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

use jni::{
    EnvUnowned, jni_sig, jni_str,
    objects::{JClass, JString, JValue},
    strings::JNIStr,
    sys::{jboolean, jlong},
};

use super::{
    context::call_activity_class,
    documents::{content_of, folder_of, parse_documents, sink_of},
    java_class::{CachedClass, decode_optional_string},
    requests::Requests,
};
use crate::{
    content::{ContentFolderRef, ContentHandle, ContentMetadata, ContentSinkRef},
    file_picker::{
        FilePickerError, FilePickerOptions, PickerFuture, RecoveredPick, SaveDocumentRequest,
    },
    natives,
};

const FLAG_FOLDER: i32 = 1;
const FLAG_WRITABLE: i32 = 4;

static FILE_PICKER_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeFilePicker",
    natives! {
        fn native_on_file_picked(token: jlong, entries: JString, cancelled: jboolean, error: JString);
        fn native_on_folder_picked(token: jlong, uri: JString, cancelled: jboolean, error: JString);
        fn native_on_document_created(token: jlong, uri: JString, cancelled: jboolean, error: JString);
    },
);
static DOCUMENT_PICKS: Requests<Pick<Vec<ContentMetadata>>> = Requests::new();
static TREE_PICKS: Requests<Pick<Option<String>>> = Requests::new();
static CREATED_DOCUMENTS: Requests<Pick<Option<String>>> = Requests::new();
static RECOVERABLE: Mutex<Vec<RecoverablePick>> = Mutex::new(Vec::new());

pub(crate) fn pick_file(
    options: FilePickerOptions,
) -> PickerFuture<Result<Option<ContentHandle>, FilePickerError>> {
    let picked = present_documents(jni_str!("pickFile"), &options);
    Box::pin(async move { Ok(picked.await?.into_iter().next().map(content_of)) })
}

pub(crate) fn pick_files(
    options: FilePickerOptions,
) -> PickerFuture<Result<Vec<ContentHandle>, FilePickerError>> {
    let picked = present_documents(jni_str!("pickFiles"), &options);
    Box::pin(async move { Ok(picked.await?.into_iter().map(content_of).collect()) })
}

pub(crate) fn pick_folder(
    _options: FilePickerOptions,
) -> PickerFuture<Result<Option<ContentFolderRef>, FilePickerError>> {
    let granted = present_tree(jni_str!("pickFolder"));
    Box::pin(async move { Ok(granted.await?.map(folder_of)) })
}

pub(crate) fn pick_writable_folder(
    _options: FilePickerOptions,
) -> PickerFuture<Result<Option<String>, FilePickerError>> {
    present_tree(jni_str!("pickWritableFolder"))
}

pub(crate) fn save_document(
    request: SaveDocumentRequest,
) -> PickerFuture<Result<Option<ContentSinkRef>, FilePickerError>> {
    let created = begin(&CREATED_DOCUMENTS, |token| {
        call_activity_class(&FILE_PICKER_CLASS, |env, activity, class| {
            let name = env.new_string(&request.file_name)?;
            let mime = env.new_string(&request.mime_type)?;
            env.call_static_method(
                class,
                jni_str!("createDocument"),
                jni_sig!(
                    "(Ldev/cranpose/android/CranposeActivity;JLjava/lang/String;Ljava/lang/String;)V"
                ),
                &[
                    JValue::Object(activity),
                    JValue::Long(token),
                    JValue::Object(name.as_ref()),
                    JValue::Object(mime.as_ref()),
                ],
            )
            .map(|_| ())
        })
    });
    Box::pin(async move { Ok(created.await?.map(sink_of)) })
}

fn present_documents(
    method: &'static JNIStr,
    options: &FilePickerOptions,
) -> PickerFuture<Result<Vec<ContentMetadata>, FilePickerError>> {
    let mime_types = options.mime_types().join("\n");
    begin(&DOCUMENT_PICKS, |token| {
        call_activity_class(&FILE_PICKER_CLASS, |env, activity, class| {
            let types = env.new_string(&mime_types)?;
            env.call_static_method(
                class,
                method,
                jni_sig!("(Ldev/cranpose/android/CranposeActivity;JLjava/lang/String;)V"),
                &[
                    JValue::Object(activity),
                    JValue::Long(token),
                    JValue::Object(types.as_ref()),
                ],
            )
            .map(|_| ())
        })
    })
}

fn present_tree(method: &'static JNIStr) -> PickerFuture<Result<Option<String>, FilePickerError>> {
    begin(&TREE_PICKS, |token| {
        call_activity_class(&FILE_PICKER_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                method,
                jni_sig!("(Ldev/cranpose/android/CranposeActivity;J)V"),
                &[JValue::Object(activity), JValue::Long(token)],
            )
            .map(|_| ())
        })
    })
}

// One open chooser.
struct Pick<T> {
    answer: Option<Result<T, FilePickerError>>,
    waker: Option<Waker>,
}

fn begin<T: Default + Send + 'static>(
    picks: &'static Requests<Pick<T>>,
    launch: impl FnOnce(i64) -> Result<(), String>,
) -> PickerFuture<Result<T, FilePickerError>> {
    clear_recoverable();
    let token = picks.insert(Pick {
        answer: None,
        waker: None,
    });
    if let Err(error) = launch(token) {
        picks.remove(token);
        let error = format!("failed to launch the Android chooser: {error}");
        return Box::pin(async move { Err(FilePickerError::Failed(error)) });
    }
    Box::pin(Answer { picks, token })
}

fn deliver<T>(picks: &Requests<Pick<T>>, token: i64, answer: Result<T, FilePickerError>) {
    let waker = picks.with(token, |pick| {
        pick.answer = Some(answer);
        pick.waker.take()
    });
    if let Some(waker) = waker.flatten() {
        waker.wake();
    }
}

struct Answer<T: 'static> {
    picks: &'static Requests<Pick<T>>,
    token: i64,
}

impl<T: Default + 'static> Future for Answer<T> {
    type Output = Result<T, FilePickerError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let answer = self.picks.with(self.token, |pick| {
            if pick.answer.is_none() {
                pick.waker = Some(context.waker().clone());
            }
            pick.answer.take()
        });
        match answer {
            None => Poll::Ready(Ok(T::default())),
            Some(None) => Poll::Pending,
            Some(Some(answer)) => {
                self.picks.remove(self.token);
                clear_recoverable();
                Poll::Ready(answer)
            }
        }
    }
}

// What the person chose for an activity that the system then closed.
struct RecoverablePick {
    flags: i32,
    entries: String,
}

// Keeps a choice until its request takes the answer, or until the next start
// of the application asks for it.
pub fn record_recoverable_pick(flags: i32, entries: String) {
    RECOVERABLE
        .lock()
        .expect("resume inbox poisoned")
        .push(RecoverablePick { flags, entries });
}

fn clear_recoverable() {
    RECOVERABLE.lock().expect("resume inbox poisoned").clear();
}

pub(crate) fn take_recovered_pick() -> Option<RecoveredPick> {
    let RecoverablePick { flags, entries } =
        RECOVERABLE.lock().expect("resume inbox poisoned").pop()?;
    if flags & FLAG_WRITABLE != 0 {
        return Some(RecoveredPick::WritableFolder(entries));
    }
    if flags & FLAG_FOLDER != 0 {
        return Some(RecoveredPick::Folder(folder_of(entries)));
    }
    let mut documents = parse_documents(&entries).into_iter().map(content_of);
    let first = documents.next()?;
    let rest: Vec<_> = documents.collect();
    if rest.is_empty() {
        return Some(RecoveredPick::File(first));
    }
    Some(RecoveredPick::Files(
        std::iter::once(first).chain(rest).collect(),
    ))
}

fn native_on_file_picked<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    token: jlong,
    entries: JString<'local>,
    cancelled: jboolean,
    error: JString<'local>,
) {
    let answer = answer(&mut env, entries, cancelled, error)
        .map(|rows| parse_documents(rows.as_deref().unwrap_or_default()));
    deliver(&DOCUMENT_PICKS, token, answer);
}

fn native_on_folder_picked<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    token: jlong,
    uri: JString<'local>,
    cancelled: jboolean,
    error: JString<'local>,
) {
    let answer = answer(&mut env, uri, cancelled, error);
    deliver(&TREE_PICKS, token, answer);
}

fn native_on_document_created<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    token: jlong,
    uri: JString<'local>,
    cancelled: jboolean,
    error: JString<'local>,
) {
    let answer = answer(&mut env, uri, cancelled, error);
    deliver(&CREATED_DOCUMENTS, token, answer);
}

fn answer(
    env: &mut EnvUnowned<'_>,
    chosen: JString<'_>,
    cancelled: jboolean,
    error: JString<'_>,
) -> Result<Option<String>, FilePickerError> {
    if cancelled {
        return Ok(None);
    }
    match decode_optional_string(env, error) {
        Some(error) => Err(FilePickerError::Failed(error)),
        None => Ok(decode_optional_string(env, chosen)),
    }
}
