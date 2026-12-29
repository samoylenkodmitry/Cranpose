//! Built-in vector icon set (24×24 viewBox path data, Material Design icons,
//! Apache-2.0), rasterized through [`cranpose_ui_graphics::VectorPath`] and
//! tinted at draw time.

use cranpose_ui::{
    Modifier,
    widgets::{IconSpec, IconWith},
};
use cranpose_ui_graphics::Color;

/// Path data of a chevron that points left, for [`Icon`].
pub const CHEVRON_LEFT: &str = "M15.41 7.41L14 6l-6 6 6 6 1.41-1.41L10.83 12z";
/// Path data of a chevron that points right, for [`Icon`].
pub const CHEVRON_RIGHT: &str = "M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z";
/// Path data of a chevron that points down, for [`Icon`].
pub const CHEVRON_DOWN: &str = "M16.59 8.59L12 13.17 7.41 8.59 6 10l6 6 6-6z";
/// Path data of a chevron that points up, for [`Icon`].
pub const CHEVRON_UP: &str = "M12 8l-6 6 1.41 1.41L12 10.83l4.59 4.58L18 14z";
/// Path data of an arrow that points left, for [`Icon`].
pub const ARROW_BACK: &str = "M20 11H7.83l5.59-5.59L12 4l-8 8 8 8 1.41-1.41L7.83 13H20v-2z";
/// Path data of a magnifying glass, for [`Icon`].
pub const SEARCH: &str = "M15.5 14h-.79l-.28-.27C15.41 12.59 16 11.11 16 9.5 16 5.91 13.09 3 9.5 3S3 5.91 3 9.5 5.91 16 9.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0C7.01 14 5 11.99 5 9.5S7.01 5 9.5 5 14 7.01 14 9.5 11.99 14 9.5 14z";
/// Path data of a gear, for [`Icon`].
pub const SETTINGS: &str = "M19.14 12.94c.04-.3.06-.61.06-.94 0-.32-.02-.64-.07-.94l2.03-1.58c.18-.14.23-.41.12-.61l-1.92-3.32c-.12-.22-.37-.29-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94L14.4 2.81c-.04-.24-.24-.41-.48-.41h-3.84c-.24 0-.43.17-.47.41L9.25 5.35c-.59.24-1.13.57-1.62.94l-2.39-.96c-.22-.08-.47 0-.59.22L2.74 8.87c-.12.21-.08.47.12.61l2.03 1.58c-.05.3-.09.63-.09.94s.02.64.07.94l-2.03 1.58c-.18.14-.23.41-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6c-1.98 0-3.6-1.62-3.6-3.6s1.62-3.6 3.6-3.6 3.6 1.62 3.6 3.6-1.62 3.6-3.6 3.6z";
/// Path data of three vertical dots, for [`Icon`].
pub const MORE_VERT: &str = "M12 8c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zm0 2c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm0 6c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2z";
/// Path data of three horizontal dots, for [`Icon`].
pub const MORE_HORIZ: &str = "M6 10c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm12 0c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm-6 0c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2z";
/// Path data of a framed picture of hills under a sun, for [`Icon`].
pub const PHOTO: &str = "M4.86 4.29L19.14 4.29A2.71 2.71 0 0 1 21.86 7L21.86 17A2.71 2.71 0 0 1 19.14 19.71L4.86 19.71A2.71 2.71 0 0 1 2.14 17L2.14 7A2.71 2.71 0 0 1 4.86 4.29zM4.79 5.64A1.29 1.29 0 0 0 3.5 6.93L3.5 16.14L6.14 13.79A1.1 1.1 0 0 1 8 13.71L9.79 15.36L13.57 11.93A1.7 1.7 0 0 1 16.14 11.93L20.5 16L20.5 6.93A1.29 1.29 0 0 0 19.21 5.64zM6.29 10.14A2 2 0 0 1 10.29 10.14A2 2 0 0 1 6.29 10.14z";
/// Path data of a plus sign, for [`Icon`].
pub const PLUS: &str = "M19 13h-6v6h-2v-6H5v-2h6V5h2v6h6z";
/// Path data of a plus sign with thin round lines, for [`Icon`].
pub const PLUS_OUTLINE: &str = "M5.65 11.23L18.35 11.23A0.77 0.77 0 0 1 18.35 12.77L5.65 12.77A0.77 0.77 0 0 1 5.65 11.23zM12.77 5.65L12.77 18.35A0.77 0.77 0 0 1 11.23 18.35L11.23 5.65A0.77 0.77 0 0 1 12.77 5.65z";
/// Path data of an arrow that points up from a base line, for [`Icon`].
pub const SHARE: &str = "M9 16h6v-6h4l-7-7-7 7h4zm-4 2h14v2H5z";
/// Path data of an arrow that points up out of an outlined box, for [`Icon`].
pub const SHARE_OUTLINE: &str = "M14.2 7.55L16.3 7.55A3.3 3.3 0 0 1 19.6 10.85L19.6 18A3.3 3.3 0 0 1 16.3 21.3L7.7 21.3A3.3 3.3 0 0 1 4.4 18L4.4 10.85A3.3 3.3 0 0 1 7.7 7.55L9.8 7.55L9.8 8.99L7.7 8.99A1.86 1.86 0 0 0 5.84 10.85L5.84 18A1.86 1.86 0 0 0 7.7 19.86L16.3 19.86A1.86 1.86 0 0 0 18.16 18L18.16 10.85A1.86 1.86 0 0 0 16.3 8.99L14.2 8.99zM12.72 2.6L12.72 14A0.72 0.72 0 0 1 11.28 14L11.28 2.6A0.72 0.72 0 0 1 12.72 2.6zM12.49 3.13L9.49 5.93A0.72 0.72 0 0 1 8.51 4.87L11.51 2.07A0.72 0.72 0 0 1 12.49 3.13zM12.49 2.07L15.49 4.87A0.72 0.72 0 0 1 14.51 5.93L11.51 3.13A0.72 0.72 0 0 1 12.49 2.07z";
/// Path data of a waste bin, for [`Icon`].
pub const TRASH: &str =
    "M6 19c0 1.1.9 2 2 2h8c1.1 0 2-.9 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z";
/// Path data of an outlined waste bin, for [`Icon`].
pub const TRASH_OUTLINE: &str = "M4.3 5.18L19.7 5.18A0.72 0.72 0 0 1 19.7 6.62L4.3 6.62A0.72 0.72 0 0 1 4.3 5.18zM8.3 5.9L8.3 3.9A1.7 1.7 0 0 1 10 2.2L14 2.2A1.7 1.7 0 0 1 15.7 3.9L15.7 5.9L14.26 5.9L14.26 4.04A0.5 0.5 0 0 0 13.76 3.54L10.24 3.54A0.5 0.5 0 0 0 9.74 4.04L9.74 5.9zM5.6 5.9L7.04 5.9L7.66 19.39A0.6 0.6 0 0 0 8.26 19.96L15.74 19.96A0.6 0.6 0 0 0 16.34 19.39L16.96 5.9L18.4 5.9L17.74 19.4A2 2 0 0 1 15.75 21.3L8.25 21.3A2 2 0 0 1 6.26 19.4zM9.7 8.79L9.9 17.99A0.5 0.5 0 0 1 8.9 18.01L8.7 8.81A0.5 0.5 0 0 1 9.7 8.79zM12.5 8.8L12.5 18A0.5 0.5 0 0 1 11.5 18L11.5 8.8A0.5 0.5 0 0 1 12.5 8.8zM15.3 8.81L15.1 18.01A0.5 0.5 0 0 1 14.1 17.99L14.3 8.79A0.5 0.5 0 0 1 15.3 8.81z";
/// Path data of a page with text lines, for [`Icon`].
pub const DOCUMENT: &str = "M14 2H6c-1.1 0-1.99.9-1.99 2L4 20c0 1.1.89 2 1.99 2H18c1.1 0 2-.9 2-2V8l-6-6zm2 16H8v-2h8v2zm0-4H8v-2h8v2zm-3-5V3.5L18.5 9H13z";
/// Path data of a camera, for [`Icon`].
pub const CAMERA: &str = "M12 12m-3.2 0a3.2 3.2 0 1 0 6.4 0a3.2 3.2 0 1 0-6.4 0M9 2L7.17 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2h-3.17L15 2H9zm3 15c-2.76 0-5-2.24-5-5s2.24-5 5-5 5 2.24 5 5-2.24 5-5 5z";
/// Path data of two letters in different scripts, for [`Icon`].
pub const TRANSLATE: &str = "M12.87 15.07l-2.54-2.51.03-.03c1.74-1.94 2.98-4.17 3.71-6.53H17V4h-7V2H8v2H1v2h11.17C11.5 7.92 10.44 9.75 9 10.35 7.91 9.12 7.07 7.7 6.47 6h-2c.73 2.21 1.94 4.27 3.54 6.06l-5.09 5.02 1.42 1.42L9 13.83l2.9 2.9.97-1.66zM18.5 10h-2L12 22h2l1.12-3h4.75L21 22h2l-4.5-12zm-2.62 7 1.62-4.33L19.12 17h-3.24z";
/// Path data of two people, for [`Icon`].
pub const GROUP: &str = "M16 11c1.66 0 3-1.34 3-3s-1.34-3-3-3c-.32 0-.63.05-.91.14.57.8.91 1.79.91 2.86s-.34 2.06-.91 2.86c.28.09.59.14.91.14zM8 11c1.66 0 3-1.34 3-3S9.66 5 8 5 5 6.34 5 8s1.34 3 3 3zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5C15 14.17 10.33 13 8 13zm8 0c-.29 0-.62.02-.97.05C16.19 13.89 17 15.02 17 16.5V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z";
/// Path data of a folder, for [`Icon`].
pub const FOLDER: &str =
    "M10 4H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z";
/// Path data of an outlined folder, for [`Icon`].
pub const FOLDER_OUTLINE: &str = "M2.4 7.4A2.8 2.8 0 0 1 5.2 4.6L8.68 4.6A1.4 1.4 0 0 1 9.59 4.94L10.96 6.11A1.2 1.2 0 0 0 11.74 6.4L18.8 6.4A2.8 2.8 0 0 1 21.6 9.2L21.6 16.6A2.8 2.8 0 0 1 18.8 19.4L5.2 19.4A2.8 2.8 0 0 1 2.4 16.6zM5.2 6.04A1.36 1.36 0 0 0 3.84 7.4L3.84 16.6A1.36 1.36 0 0 0 5.2 17.96L18.8 17.96A1.36 1.36 0 0 0 20.16 16.6L20.16 9.2A1.36 1.36 0 0 0 18.8 7.84L11.29 7.84A1.2 1.2 0 0 1 10.51 7.55L9.03 6.28A1 1 0 0 0 8.38 6.04zM3.12 9.3L20.88 9.3L20.88 10.74L3.12 10.74z";
/// Path data of a check mark, for [`Icon`].
pub const CHECK: &str = "M9 16.17L4.83 12l-1.42 1.41L9 19 21 7l-1.41-1.41z";
/// Path data of a cross, for [`Icon`].
pub const CLOSE: &str = "M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z";
/// Path data of a star, for [`Icon`].
pub const STAR: &str =
    "M12 17.27L18.18 21l-1.64-7.03L22 9.24l-7.19-.61L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21z";
/// Path data of a bookmark, for [`Icon`].
pub const BOOKMARK: &str = "M17 3H7c-1.1 0-2 .9-2 2v16l7-3 7 3V5c0-1.1-.9-2-2-2z";
/// Path data of an eye, for [`Icon`].
pub const EYE: &str = "M12 4.5C7 4.5 2.73 7.61 1 12c1.73 4.39 6 7.5 11 7.5s9.27-3.11 11-7.5c-1.73-4.39-6-7.5-11-7.5zM12 17c-2.76 0-5-2.24-5-5s2.24-5 5-5 5 2.24 5 5-2.24 5-5 5zm0-8c-1.66 0-3 1.34-3 3s1.34 3 3 3 3-1.34 3-3-1.34-3-3-3z";
/// Path data of a house, for [`Icon`].
pub const HOME: &str = "M10 20v-6h4v6h5v-8h3L12 3 2 12h3v8z";
/// Path data of an apple with a leaf, for [`Icon`].
pub const APPLE: &str = "M17.05 20.28c-.98.95-2.05.8-3.08.35-1.09-.47-2.09-.48-3.24 0-1.44.62-2.2.44-3.06-.35C2.79 15.25 3.51 7.59 8.57 7.31c1.34-.07 2.29.74 3.08.74.76 0 2.21-.91 3.72-.77.63.03 2.4.25 3.54 1.92-3.27 1.79-2.76 6.08.57 7.41-.67 1.76-1.54 3.5-2.89 4.87M12.03 7.25C11.88 4.62 13.99 2.45 16.44 2.25c.34 3.04-2.76 5.3-4.41 5";
/// Path data of a person in a circle, for [`Icon`].
pub const ACCOUNT_CIRCLE: &str = "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm0 3c1.66 0 3 1.34 3 3s-1.34 3-3 3-3-1.34-3-3 1.34-3 3-3zm0 14.2c-2.5 0-4.71-1.28-6-3.22.03-1.99 4-3.08 6-3.08 1.99 0 5.97 1.09 6 3.08-1.29 1.94-3.5 3.22-6 3.22z";
/// Path data of a shopping bag, for [`Icon`].
pub const SHOPPING_BAG: &str = "M5 8h14c1.1 0 2 .9 2 2v9c0 1.1-.9 2-2 2H5c-1.1 0-2-.9-2-2v-9c0-1.1.9-2 2-2zM5 5h14v2H5zM7 2h10v2H7z";
/// Path data of stacked layers, for [`Icon`].
pub const LAYERS: &str = "M12 2 2 7l10 5 10-5-10-5zM2 12l10 5 10-5v3l-10 5-10-5v-3z";
/// Path data of a rocket, for [`Icon`].
pub const ROCKET: &str = "M13.5 2C17 3 20 6.5 20 10l-5.2 5.2-6-6L13.5 2zM8.8 9.2 4 10.5 2 14l5.5-.5 1.3-4.3zM14.8 15.2 13.5 22l3.5-2 1.3-4.8h-3.5zM6 17c-2 0-3 2-3 4 2 0 4-1 4-3l-1-1zM15.5 6.5a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3z";
/// Path data of a joystick, for [`Icon`].
pub const JOYSTICK: &str = "M11 2h2v7h-2V2zm1 6c4.42 0 8 2.24 8 5s-3.58 5-8 5-8-2.24-8-5 3.58-5 8-5zm-5 5h2v-2h2v2h2v2h-2v2H9v-2H7v-2zm8-1h2v2h-2v-2zM5 18h14l2 4H3l2-4z";
/// Path data of filled tiles in a grid, for [`Icon`].
pub const GRID: &str =
    "M4 11h5V5H4v6zm0 7h5v-6H4v6zm6 0h5v-6h-5v6zm6 0h5v-6h-5v6zm-6-7h5V5h-5v6zm6-6v6h5V5h-5z";
/// Path data of a list of filled rows with square bullets, for [`Icon`].
pub const LIST: &str =
    "M4 5h3v3H4V5zm5 0h11v3H9V5zM4 10.5h3v3H4v-3zm5 0h11v3H9v-3zM4 16h3v3H4v-3zm5 0h11v3H9v-3z";
/// Path data of outlined squares in a grid, for [`Icon`].
pub const GRID_OUTLINE: &str = "M3 3h8v8H3V3zm2 2v4h4V5H5zm8-2h8v8h-8V3zm2 2v4h4V5h-4zM3 13h8v8H3v-8zm2 2v4h4v-4H5zm8-2h8v8h-8v-8zm2 2v4h4v-4h-4z";
/// Path data of a list of thin lines with square bullets, for [`Icon`].
pub const LIST_OUTLINE: &str = "M4 5h2v2H4V5zm5 .25h11v1.5H9v-1.5zM4 11h2v2H4v-2zm5 .25h11v1.5H9v-1.5zM4 17h2v2H4v-2zm5 .25h11v1.5H9v-1.5z";
/// Path data of a clock, for [`Icon`].
pub const SCHEDULE: &str = "M11.99 2C6.47 2 2 6.48 2 12s4.47 10 9.99 10C17.52 22 22 17.52 22 12S17.52 2 11.99 2zM12 20c-4.42 0-8-3.58-8-8s3.58-8 8-8 8 3.58 8 8-3.58 8-8 8zm.5-13H11v6l5.25 3.15.75-1.23-4.5-2.67z";
/// Path data of an arrow that points down onto a base line, for [`Icon`].
pub const DOWNLOAD: &str = "M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z";
/// Path data of a pencil, for [`Icon`].
pub const EDIT: &str = "M3 17.25V21h3.75L17.81 9.94l-3.75-3.75L3 17.25zM20.71 7.04c.39-.39.39-1.02 0-1.41l-2.34-2.34c-.39-.39-1.02-.39-1.41 0l-1.83 1.83 3.75 3.75 1.83-1.83z";
/// Path data of a gear, the same icon as `SETTINGS`, for [`Icon`].
pub const GEAR: &str = SETTINGS;
/// Path data of a triangle that points right and starts playback, for [`Icon`].
pub const PLAY: &str = "M8 5v14l11-7z";
/// Path data of two bars that pause playback, for [`Icon`].
pub const PAUSE: &str = "M6 19h4V5H6v14zm8-14v14h4V5h-4z";
/// Path data of a loudspeaker with sound, for [`Icon`].
pub const VOLUME_UP: &str = "M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z";
/// Path data of a crossed loudspeaker, for [`Icon`].
pub const VOLUME_OFF: &str = "M16.5 12c0-1.77-1.02-3.29-2.5-4.03v2.21l2.45 2.45c.03-.2.05-.41.05-.63zm2.5 0c0 .94-.2 1.82-.54 2.64l1.51 1.51C20.63 14.91 21 13.5 21 12c0-4.28-2.99-7.86-7-8.77v2.06c2.89.86 5 3.54 5 6.71zM4.27 3L3 4.27 7.73 9H3v6h4l5 5v-6.73l4.25 4.25c-.67.52-1.42.93-2.25 1.18v2.06c1.38-.31 2.63-.95 3.69-1.81L19.73 21 21 19.73l-9-9L4.27 3zM12 4L9.91 6.09 12 8.18V4z";
/// Path data of three horizontal lines that shorten from top to bottom, for [`Icon`].
pub const FILTER: &str = "M10 18h4v-2h-4v2zM3 6v2h18V6H3zm3 7h12v-2H6v2z";

/// A tinted vector icon. `path` is 24×24 viewBox path data (one of this
/// module's constants or any compatible data); `size` is the rendered square
/// in dp.
#[track_caller]
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn Icon(path: &'static str, content_description: Option<String>, size: f32, color: Color) {
    let spec = IconSpec::sized(size).with_tint(color);
    IconWith(Modifier::empty(), path, spec, content_description);
}

#[cfg(test)]
#[path = "tests/icons_tests.rs"]
mod tests;
