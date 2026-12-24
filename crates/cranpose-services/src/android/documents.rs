#![expect(unsafe_code, reason = "a `File` takes a descriptor from Java")]

// Documents behind `content://` addresses, through `CranposeDocuments` and the
// application context, so a process without an activity reads them too.

use std::{
    fs::File,
    io::{self, Write},
    os::fd::{AsRawFd, FromRawFd},
    rc::Rc,
};

use jni::{
    jni_sig, jni_str,
    objects::{JObject, JValue, JValueOwned},
};

use super::{
    context::call_class,
    folder_walk::walk_files,
    java_class::{CachedClass, nullable_string},
};
use crate::content::{
    BlockingSink, Content, ContentEntry, ContentError, ContentFolder, ContentFolderRef,
    ContentFuture, ContentHandle, ContentMetadata, ContentReaderRef, ContentSinkRef,
    ContentStreamRef, open_threaded, threaded_sink,
};

static DOCUMENTS_CLASS: CachedClass = CachedClass::new("dev/cranpose/android/CranposeDocuments");

// The document at `uri`, for the addresses that the content resolver opens.
pub(crate) fn resolve(uri: &str) -> Option<ContentHandle> {
    if !uri.starts_with("content://") && !uri.starts_with("file://") {
        return None;
    }
    Some(content_of(document_info(uri).unwrap_or_else(|| {
        ContentMetadata::named(
            uri.rsplit('/')
                .find(|segment| !segment.is_empty())
                .unwrap_or(uri),
        )
        .with_identifier(uri)
    })))
}

fn document_info(uri: &str) -> Option<ContentMetadata> {
    let row = call_class(&DOCUMENTS_CLASS, |env, context, class| {
        let argument = env.new_string(uri)?;
        let row = env
            .call_static_method(
                class,
                jni_str!("info"),
                jni_sig!("(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(context), JValue::Object(argument.as_ref())],
            )
            .and_then(JValueOwned::l)?;
        nullable_string(env, row)
    })
    .ok()
    .flatten()?;
    parse_document(&format!("{uri}\t{row}"))
}

pub(super) fn parse_documents(text: &str) -> Vec<ContentMetadata> {
    text.lines().filter_map(parse_document).collect()
}

fn parse_document(row: &str) -> Option<ContentMetadata> {
    let mut fields = row.split('\t');
    let uri = fields.next()?;
    if uri.is_empty() {
        return None;
    }
    let name = fields.next().unwrap_or_default();
    let mime = fields.next().unwrap_or_default();
    let len = fields.next().unwrap_or_default();
    let modified = fields.next().unwrap_or_default();
    Some(ContentMetadata {
        name: if name.is_empty() {
            uri.rsplit('/').next().unwrap_or(uri).to_string()
        } else {
            name.to_string()
        },
        mime_type: (!mime.is_empty()).then(|| mime.to_string()),
        len: len.parse().ok(),
        modified_millis: modified.parse().ok(),
        identifier: uri.to_string(),
    })
}

fn is_directory(metadata: &ContentMetadata) -> bool {
    metadata.mime_type.as_deref() == Some("vnd.android.document/directory")
}

pub(super) fn content_of(metadata: ContentMetadata) -> ContentHandle {
    Rc::new(AndroidDocument { metadata })
}

struct AndroidDocument {
    metadata: ContentMetadata,
}

impl Content for AndroidDocument {
    fn metadata(&self) -> ContentMetadata {
        self.metadata.clone()
    }

    fn media_uri(&self) -> Result<String, ContentError> {
        Ok(self.metadata.identifier.clone())
    }

    // The provider opens and reads the document on a thread of its own: a
    // cloud provider may download it first.
    fn open(&self) -> ContentFuture<'_, Result<ContentReaderRef, ContentError>> {
        let uri = self.metadata.identifier.clone();
        open_threaded(
            move || open_content_uri(&uri).map_err(|error| ContentError::Io(error.to_string())),
            |error| ContentError::Io(error.to_string()),
        )
    }
}

pub(super) fn sink_of(uri: String) -> ContentSinkRef {
    threaded_sink(AndroidSink { uri, file: None })
}

// A document that the person created, opened for writing at the first write, on
// the sink's thread.
struct AndroidSink {
    uri: String,
    file: Option<File>,
}

impl AndroidSink {
    fn writer(&mut self) -> Result<&mut File, ContentError> {
        if self.file.is_none() {
            let fd = descriptor(&self.uri, jni_str!("openWrite")).map_err(ContentError::Io)?;
            if fd < 0 {
                return Err(ContentError::PermissionDenied(self.uri.clone()));
            }
            // SAFETY: `openWrite` detaches a copy of the
            // descriptor from its `ParcelFileDescriptor`, transferring
            // ownership of the copy to this process; the `File` closes it on
            // drop.
            self.file = Some(unsafe { File::from_raw_fd(fd) });
        }
        self.file
            .as_mut()
            .ok_or_else(|| ContentError::Io("sink is already finished".into()))
    }

    // Closes the provider's descriptor, so it records the document as
    // complete, or with `error` as failed; then this copy closes.
    fn close(&mut self, error: Option<&str>) {
        let Some(file) = self.file.take() else { return };
        let fd = file.as_raw_fd();
        let closed = call_class(&DOCUMENTS_CLASS, |env, _, class| {
            let error = match error {
                Some(error) => JObject::from(env.new_string(error)?),
                None => JObject::null(),
            };
            env.call_static_method(
                class,
                jni_str!("finishWrite"),
                jni_sig!("(ILjava/lang/String;)V"),
                &[JValue::Int(fd), JValue::Object(&error)],
            )
            .map(|_| ())
        });
        if let Err(error) = closed {
            log::warn!("cranpose: the document {} did not close: {error}", self.uri);
        }
        drop(file);
    }
}

impl Drop for AndroidSink {
    fn drop(&mut self) {
        self.close(Some("the app stopped writing the document"));
    }
}

impl BlockingSink for AndroidSink {
    fn write(&mut self, bytes: &[u8]) -> Result<(), ContentError> {
        self.writer()?
            .write_all(bytes)
            .map_err(|error| ContentError::Io(error.to_string()))
    }

    fn finish(&mut self) -> Result<(), ContentError> {
        let file = self.writer()?;
        file.flush()
            .map_err(|error| ContentError::Io(error.to_string()))?;
        file.sync_all()
            .map_err(|error| ContentError::Io(error.to_string()))?;
        self.close(None);
        Ok(())
    }
}

pub(super) fn folder_of(uri: String) -> ContentFolderRef {
    Rc::new(AndroidFolder { uri })
}

// A granted tree, or a folder inside it.
struct AndroidFolder {
    uri: String,
}

impl AndroidFolder {
    fn children(&self) -> Result<Vec<ContentMetadata>, ContentError> {
        let rows = call_class(&DOCUMENTS_CLASS, |env, context, class| {
            let folder = env.new_string(&self.uri)?;
            let rows = env
                .call_static_method(
                    class,
                    jni_str!("children"),
                    jni_sig!("(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(context), JValue::Object(folder.as_ref())],
                )
                .and_then(JValueOwned::l)?;
            nullable_string(env, rows)
        })
        .map_err(ContentError::Io)?;
        let rows = rows.ok_or_else(|| ContentError::Io("folder is not readable".into()))?;
        Ok(parse_documents(&rows))
    }
}

impl ContentFolder for AndroidFolder {
    fn metadata(&self) -> ContentMetadata {
        ContentMetadata::named(
            self.uri
                .rsplit(['/', ':'])
                .find(|segment| !segment.is_empty())
                .unwrap_or(&self.uri)
                .to_string(),
        )
        .with_identifier(self.uri.clone())
    }

    fn entries(&self) -> ContentFuture<'_, Result<Vec<ContentEntry>, ContentError>> {
        Box::pin(async move {
            Ok(self
                .children()?
                .into_iter()
                .map(|metadata| {
                    if is_directory(&metadata) {
                        ContentEntry::Folder(folder_of(metadata.identifier))
                    } else {
                        ContentEntry::File(content_of(metadata))
                    }
                })
                .collect())
        })
    }

    fn stream_files(&self) -> Option<ContentStreamRef> {
        Some(walk_files(&self.uri))
    }
}

// The length that the provider names for a document.
pub fn content_uri_length(uri: &str) -> Option<u64> {
    let length = call_class(&DOCUMENTS_CLASS, |env, context, class| {
        let uri = env.new_string(uri)?;
        env.call_static_method(
            class,
            jni_str!("length"),
            jni_sig!("(Landroid/content/Context;Ljava/lang/String;)J"),
            &[JValue::Object(context), JValue::Object(uri.as_ref())],
        )
        .and_then(JValueOwned::j)
    })
    .ok()?;
    u64::try_from(length).ok().filter(|length| *length > 0)
}

/// Opens a `content://` document for reading, returning a [`File`] backed by
/// the provider's descriptor. Nothing is copied; the descriptor is detached
/// from its `ParcelFileDescriptor` so the returned `File` owns and closes it.
/// Callable from any thread (it attaches to the JVM as needed), so a media
/// engine can stream a track straight from the provider.
pub fn open_content_uri(uri: &str) -> io::Result<File> {
    let fd = descriptor(uri, jni_str!("open")).map_err(io::Error::other)?;
    if fd < 0 {
        return Err(io::Error::other(format!(
            "ContentResolver returned no descriptor for {uri}"
        )));
    }
    // SAFETY: `open` detaches the descriptor from its `ParcelFileDescriptor`,
    // transferring ownership to this process; the returned `File` closes it on
    // drop.
    Ok(unsafe { File::from_raw_fd(fd) })
}

// The descriptor that the method `method(Context, String)` answers.
fn descriptor(uri: &str, method: &'static jni::strings::JNIStr) -> Result<i32, String> {
    call_class(&DOCUMENTS_CLASS, |env, context, class| {
        let uri = env.new_string(uri)?;
        env.call_static_method(
            class,
            method,
            jni_sig!("(Landroid/content/Context;Ljava/lang/String;)I"),
            &[JValue::Object(context), JValue::Object(uri.as_ref())],
        )
        .and_then(JValueOwned::i)
    })
}

#[cfg(test)]
#[path = "tests/documents_tests.rs"]
mod tests;
