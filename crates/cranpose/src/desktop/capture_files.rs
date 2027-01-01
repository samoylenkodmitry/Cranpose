//! Where the desktop screen capture backends put a screenshot: a PNG in the
//! application's cache folder, where Android writes its screenshots too.

use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn shot_path() -> Result<PathBuf, String> {
    let folder = cranpose_services::application_directories()
        .map_err(|error| format!("no cache folder for the screenshot: {error}"))?
        .cache
        .join("cranpose-captures");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    Ok(folder.join(format!("shot-{millis}.png")))
}

#[cfg(any(
    all(target_os = "linux", feature = "desktop-x11"),
    target_os = "windows"
))]
pub(crate) fn bgrx_to_rgba(bgrx: &[u8]) -> Vec<u8> {
    bgrx.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[blue, green, red, _]| [*red, *green, *blue, u8::MAX])
        .collect()
}

#[cfg(all(
    test,
    any(
        all(target_os = "linux", feature = "desktop-x11"),
        target_os = "windows"
    )
))]
pub(crate) fn write_bgrx_png(
    path: PathBuf,
    width: u32,
    height: u32,
    bgrx: &[u8],
) -> Result<String, String> {
    let rgba = bgrx_to_rgba(bgrx);
    write_rgba_png(path, width, height, &rgba)
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn write_rgba_png(
    path: PathBuf,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<String, String> {
    let file = std::fs::File::create(&path).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // An app waits for this file to show the screen. The default compression
    // takes over ten times as long: 700 ms against 55 ms for a 4K display.
    encoder.set_compression(png::Compression::Fastest);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer
        .write_image_data(rgba)
        .map_err(|error| error.to_string())?;
    writer.finish().map_err(|error| error.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(all(
    test,
    any(
        all(target_os = "linux", feature = "desktop-x11"),
        target_os = "windows"
    )
))]
#[path = "tests/capture_files.rs"]
mod tests;
