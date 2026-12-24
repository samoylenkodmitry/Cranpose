// The files of a folder, found by a Java thread and handed over in batches.

use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

use jni::{
    EnvUnowned, jni_sig, jni_str,
    objects::{JClass, JString, JValue},
    sys::{jboolean, jlong},
};

use super::{
    context::call_class,
    documents::{content_of, parse_documents},
    java_class::{CachedClass, decode_optional_string},
    requests::Requests,
};
use crate::{
    content::{
        ContentError, ContentFuture, ContentHandle, ContentMetadata, ContentStream,
        ContentStreamRef,
    },
    natives,
};

static FOLDER_WALK_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeFolderWalk",
    natives! {
        fn native_on_folder_entries(token: jlong, entries: JString) -> jboolean;
        fn native_on_folder_finished(token: jlong, error: JString);
    },
);
static WALKS: Requests<FolderWalk> = Requests::new();

// Starts a walk through the folder at `uri`.
pub(super) fn walk_files(uri: &str) -> ContentStreamRef {
    let token = WALKS.insert(FolderWalk::default());
    let launched = call_class(&FOLDER_WALK_CLASS, |env, context, class| {
        let uri = env.new_string(uri)?;
        env.call_static_method(
            class,
            jni_str!("stream"),
            jni_sig!("(Landroid/content/Context;JLjava/lang/String;)V"),
            &[
                JValue::Object(context),
                JValue::Long(token),
                JValue::Object(uri.as_ref()),
            ],
        )
        .map(|_| ())
    });
    if let Err(error) = launched {
        finish_walk(token, Some(error));
    }
    Rc::new(AndroidFolderStream { token })
}

fn finish_walk(token: i64, error: Option<String>) {
    let waker = WALKS.with(token, |walk| {
        walk.finished = true;
        walk.error = error;
        walk.waker.take()
    });
    if let Some(waker) = waker.flatten() {
        waker.wake();
    }
}

#[derive(Default)]
struct FolderWalk {
    documents: VecDeque<ContentMetadata>,
    finished: bool,
    error: Option<String>,
    produced: usize,
    waker: Option<Waker>,
}

struct AndroidFolderStream {
    token: i64,
}

impl ContentStream for AndroidFolderStream {
    fn next(&self) -> ContentFuture<'_, Result<Option<ContentHandle>, ContentError>> {
        Box::pin(FolderNext { token: self.token })
    }

    fn produced(&self) -> Option<usize> {
        WALKS.with(self.token, |walk| walk.produced)
    }
}

impl Drop for AndroidFolderStream {
    fn drop(&mut self) {
        WALKS.remove(self.token);
    }
}

struct FolderNext {
    token: i64,
}

impl Future for FolderNext {
    type Output = Result<Option<ContentHandle>, ContentError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        WALKS
            .with(self.token, |walk| {
                if let Some(metadata) = walk.documents.pop_front() {
                    walk.produced += 1;
                    return Poll::Ready(Ok(Some(content_of(metadata))));
                }
                if let Some(error) = walk.error.take() {
                    return Poll::Ready(Err(ContentError::Io(error)));
                }
                if walk.finished {
                    return Poll::Ready(Ok(None));
                }
                walk.waker = Some(context.waker().clone());
                Poll::Pending
            })
            .unwrap_or(Poll::Ready(Ok(None)))
    }
}

// Returns whether anybody still takes files of this walk.
fn native_on_folder_entries<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    token: jlong,
    entries: JString<'local>,
) -> jboolean {
    let documents =
        decode_optional_string(&mut env, entries).map_or_default(|rows| parse_documents(&rows));
    let walk = WALKS.with(token, |walk| {
        walk.documents.extend(documents);
        walk.waker.take()
    });
    let walks = walk.is_some();
    if let Some(waker) = walk.flatten() {
        waker.wake();
    }
    walks
}

fn native_on_folder_finished<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    token: jlong,
    error: JString<'local>,
) {
    let error = decode_optional_string(&mut env, error);
    finish_walk(token, error);
}
