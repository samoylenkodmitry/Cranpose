// The choosers of a platform without one.

use crate::{
    content::{ContentFolderRef, ContentHandle, ContentSinkRef},
    file_picker::{FilePickerError, FilePickerOptions, PickerFuture, SaveDocumentRequest},
};

pub(super) fn pick_file(
    _options: FilePickerOptions,
) -> PickerFuture<Result<Option<ContentHandle>, FilePickerError>> {
    Box::pin(async { Err(FilePickerError::UnsupportedPlatform) })
}

pub(super) fn pick_files(
    _options: FilePickerOptions,
) -> PickerFuture<Result<Vec<ContentHandle>, FilePickerError>> {
    Box::pin(async { Err(FilePickerError::UnsupportedPlatform) })
}

pub(super) fn pick_folder(
    _options: FilePickerOptions,
) -> PickerFuture<Result<Option<ContentFolderRef>, FilePickerError>> {
    Box::pin(async { Err(FilePickerError::UnsupportedPlatform) })
}

pub(super) fn save_document(
    _request: SaveDocumentRequest,
) -> PickerFuture<Result<Option<ContentSinkRef>, FilePickerError>> {
    Box::pin(async { Err(FilePickerError::UnsupportedPlatform) })
}

pub(super) fn pick_writable_folder(
    _options: FilePickerOptions,
) -> PickerFuture<Result<Option<String>, FilePickerError>> {
    Box::pin(async { Err(FilePickerError::UnsupportedPlatform) })
}
