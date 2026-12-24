#![expect(unsafe_code, reason = "a `File` takes a descriptor from Java")]

// A folder that the person granted for writing, through `CranposeWritableFolder`
// and the application context.

use std::{
    fs::File,
    io::{Read, Write},
    os::fd::FromRawFd,
    sync::Arc,
};

use jni::{
    jni_sig, jni_str,
    objects::{JByteArray, JValue, JValueOwned},
    strings::JNIStr,
};

use super::{
    context::call_class,
    java_class::{CachedClass, nullable_string},
};
use crate::{
    content::DEFAULT_CHUNK_LEN,
    writable_folder::{
        FolderEntry, FolderError, FolderReader, FolderWriter, WritableFolderStore,
        WritableFolderStoreRef,
    },
};

static WRITABLE_FOLDER_CLASS: CachedClass =
    CachedClass::new("dev/cranpose/android/CranposeWritableFolder");

const STAGING_SUFFIX: &str = ".tmp";

pub(crate) fn open(tree: &str) -> WritableFolderStoreRef {
    Arc::new(AndroidWritableFolder {
        tree: tree.to_string(),
    })
}

fn checked<T>(tree: &str, call: impl FnOnce() -> Result<T, FolderError>) -> Result<T, FolderError> {
    call().map_err(
        |error| match call_tree_check(tree, jni_str!("accessible")) {
            Ok(false) => FolderError::AccessLost(tree.to_string()),
            _ => error,
        },
    )
}

struct AndroidWritableFolder {
    tree: String,
}

impl WritableFolderStore for AndroidWritableFolder {
    fn write(&self, name: &str, contents: &[u8]) -> Result<(), FolderError> {
        checked(&self.tree, || {
            match call_folder_write(&self.tree, name, contents).map_err(FolderError::Io)? {
                0 => Ok(()),
                1 => Err(FolderError::ReadOnly),
                _ => Err(FolderError::Io("SAF write failed".to_string())),
            }
        })
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, FolderError> {
        checked(&self.tree, || {
            call_folder_read(&self.tree, name)
                .map_err(FolderError::Io)?
                .ok_or_else(|| FolderError::NotFound(name.to_string()))
        })
    }

    fn list(&self) -> Result<Vec<FolderEntry>, FolderError> {
        checked(&self.tree, || {
            let text = call_folder_list(&self.tree)
                .map_err(FolderError::Io)?
                .ok_or_else(|| FolderError::Io("SAF list failed".to_string()))?;
            Ok(text.lines().filter_map(parse_entry).collect())
        })
    }

    fn remove(&self, name: &str) -> Result<(), FolderError> {
        checked(&self.tree, || {
            match call_with_name(&self.tree, name, jni_str!("remove")).map_err(FolderError::Io)? {
                0 => Ok(()),
                _ => Err(FolderError::Io("SAF remove failed".to_string())),
            }
        })
    }

    fn open_read(&self, name: &str) -> Result<Box<dyn FolderReader>, FolderError> {
        let fd = checked(&self.tree, || {
            match call_with_name(&self.tree, name, jni_str!("openRead")).map_err(FolderError::Io)? {
                fd if fd < 0 => Err(FolderError::NotFound(name.to_string())),
                fd => Ok(fd),
            }
        })?;
        // SAFETY: the Java side detaches the descriptor from its
        // `ParcelFileDescriptor`, transferring ownership to this process; the
        // `File` closes it on drop.
        Ok(Box::new(AndroidFolderReader {
            file: Some(unsafe { File::from_raw_fd(fd) }),
        }))
    }

    fn open_write(&self, name: &str) -> Result<Box<dyn FolderWriter>, FolderError> {
        let staging = format!("{name}{STAGING_SUFFIX}");
        let fd = checked(&self.tree, || {
            match call_with_name(&self.tree, &staging, jni_str!("openWrite"))
                .map_err(FolderError::Io)?
            {
                fd if fd < 0 => Err(FolderError::ReadOnly),
                fd => Ok(fd),
            }
        })?;
        // SAFETY: as above — ownership of the detached descriptor moves here.
        Ok(Box::new(AndroidFolderWriter {
            tree: self.tree.clone(),
            staging,
            target: name.to_string(),
            file: Some(unsafe { File::from_raw_fd(fd) }),
        }))
    }

    fn is_writable(&self) -> bool {
        call_tree_check(&self.tree, jni_str!("writable")).unwrap_or(false)
    }

    fn handle(&self) -> String {
        self.tree.clone()
    }
}

fn parse_entry(row: &str) -> Option<FolderEntry> {
    let mut fields = row.split('\t');
    let name = fields.next()?;
    if name.is_empty() {
        return None;
    }
    Some(FolderEntry {
        name: name.to_string(),
        len: fields.next().unwrap_or_default().parse().unwrap_or(0),
        modified_millis: fields.next().unwrap_or_default().parse().ok(),
    })
}

struct AndroidFolderReader {
    file: Option<File>,
}

impl FolderReader for AndroidFolderReader {
    fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, FolderError> {
        let Some(file) = self.file.as_mut() else {
            return Ok(None);
        };
        let mut buffer = vec![0u8; DEFAULT_CHUNK_LEN];
        let mut filled = 0;
        while filled < buffer.len() {
            match file.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(FolderError::Io(error.to_string())),
            }
        }
        if filled == 0 {
            self.file = None;
            return Ok(None);
        }
        buffer.truncate(filled);
        Ok(Some(buffer))
    }
}

struct AndroidFolderWriter {
    tree: String,
    staging: String,
    target: String,
    file: Option<File>,
}

impl FolderWriter for AndroidFolderWriter {
    fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), FolderError> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| FolderError::Io("folder writer is already finished".into()))?;
        file.write_all(bytes)
            .map_err(|error| FolderError::Io(error.to_string()))
    }

    fn finish(mut self: Box<Self>) -> Result<(), FolderError> {
        let Some(mut file) = self.file.take() else {
            return Ok(());
        };
        file.flush()
            .map_err(|error| FolderError::Io(error.to_string()))?;
        file.sync_all()
            .map_err(|error| FolderError::Io(error.to_string()))?;
        drop(file);
        checked(&self.tree, || {
            match call_folder_commit(&self.tree, &self.staging, &self.target)
                .map_err(FolderError::Io)?
            {
                0 => Ok(()),
                1 => Err(FolderError::ReadOnly),
                _ => Err(FolderError::Io("SAF commit failed".to_string())),
            }
        })
    }
}

impl Drop for AndroidFolderWriter {
    fn drop(&mut self) {
        if self.file.is_some() {
            let _ = call_with_name(&self.tree, &self.staging, jni_str!("remove"));
        }
    }
}

// Calls a method of a folder and a file name that answers a status or a
// descriptor.
fn call_with_name(tree: &str, name: &str, method: &'static JNIStr) -> Result<i32, String> {
    call_class(&WRITABLE_FOLDER_CLASS, |env, context, class| {
        let tree = env.new_string(tree)?;
        let name = env.new_string(name)?;
        env.call_static_method(
            class,
            method,
            jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)I"),
            &[
                JValue::Object(context),
                JValue::Object(tree.as_ref()),
                JValue::Object(name.as_ref()),
            ],
        )
        .and_then(JValueOwned::i)
    })
}

fn call_folder_commit(tree: &str, staging: &str, target: &str) -> Result<i32, String> {
    call_class(&WRITABLE_FOLDER_CLASS, |env, context, class| {
        let tree = env.new_string(tree)?;
        let staging = env.new_string(staging)?;
        let target = env.new_string(target)?;
        env.call_static_method(
            class,
            jni_str!("commit"),
            jni_sig!(
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)I"
            ),
            &[
                JValue::Object(context),
                JValue::Object(tree.as_ref()),
                JValue::Object(staging.as_ref()),
                JValue::Object(target.as_ref()),
            ],
        )
        .and_then(JValueOwned::i)
    })
}

fn call_folder_write(tree: &str, name: &str, contents: &[u8]) -> Result<i32, String> {
    call_class(&WRITABLE_FOLDER_CLASS, |env, context, class| {
        let tree = env.new_string(tree)?;
        let name = env.new_string(name)?;
        let bytes = env.byte_array_from_slice(contents)?;
        env.call_static_method(
            class,
            jni_str!("write"),
            jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;[B)I"),
            &[
                JValue::Object(context),
                JValue::Object(tree.as_ref()),
                JValue::Object(name.as_ref()),
                JValue::Object(bytes.as_ref()),
            ],
        )
        .and_then(JValueOwned::i)
    })
}

fn call_folder_read(tree: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
    call_class(&WRITABLE_FOLDER_CLASS, |env, context, class| {
        let tree = env.new_string(tree)?;
        let name = env.new_string(name)?;
        let bytes = env
            .call_static_method(
                class,
                jni_str!("read"),
                jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)[B"),
                &[
                    JValue::Object(context),
                    JValue::Object(tree.as_ref()),
                    JValue::Object(name.as_ref()),
                ],
            )
            .and_then(JValueOwned::l)?;
        if bytes.is_null() {
            return Ok(None);
        }
        let bytes = JByteArray::cast_local(env, bytes)?;
        env.convert_byte_array(&bytes).map(Some)
    })
}

fn call_folder_list(tree: &str) -> Result<Option<String>, String> {
    call_class(&WRITABLE_FOLDER_CLASS, |env, context, class| {
        let tree = env.new_string(tree)?;
        let rows = env
            .call_static_method(
                class,
                jni_str!("list"),
                jni_sig!("(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(context), JValue::Object(tree.as_ref())],
            )
            .and_then(JValueOwned::l)?;
        nullable_string(env, rows)
    })
}

fn call_tree_check(tree: &str, method: &'static JNIStr) -> Result<bool, String> {
    call_class(&WRITABLE_FOLDER_CLASS, |env, context, class| {
        let tree = env.new_string(tree)?;
        env.call_static_method(
            class,
            method,
            jni_sig!("(Landroid/content/Context;Ljava/lang/String;)Z"),
            &[JValue::Object(context), JValue::Object(tree.as_ref())],
        )
        .and_then(JValueOwned::z)
    })
}

#[cfg(test)]
#[path = "tests/writable_folder_tests.rs"]
mod tests;
