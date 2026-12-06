//! Screenshots of a display on Linux. Under X11 the backend reads the root
//! window of the X server; under Wayland, where no client may read the
//! screen, it asks the xdg-desktop-portal Screenshot interface, which may
//! show the person a dialog first. The screenshot holds the application's
//! own windows too.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicU32, Ordering},
};

#[cfg(feature = "desktop-x11")]
use super::capture_files::write_bgrx_png;
use super::{
    capture_files::write_rgba_png,
    threaded_capture::{self, Region},
};

pub(crate) fn register() {
    threaded_capture::register(shoot);
}

fn shoot(region: Region) -> Result<String, String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return portal(region);
    }
    #[cfg(feature = "desktop-x11")]
    {
        x11(region)
    }
    #[cfg(not(feature = "desktop-x11"))]
    {
        portal(region)
    }
}

// The root window of the X server under `region`, which holds 32-bit pixels
// in blue, green, red order on every server of a little-endian machine.
#[cfg(feature = "desktop-x11")]
fn x11(region: Region) -> Result<String, String> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConnectionExt, ImageFormat, ImageOrder},
    };

    let (connection, screen) =
        x11rb::connect(None).map_err(|error| format!("no X server: {error}"))?;
    let setup = connection.setup();
    if setup.image_byte_order != ImageOrder::LSB_FIRST {
        return Err("the X server sends pixels in an order this backend does not read".to_owned());
    }
    let root = setup
        .roots
        .get(screen)
        .ok_or("the X server has no screen")?
        .root;
    let narrow = |value: i32| i16::try_from(value).map_err(|error| error.to_string());
    let short = |value: u32| u16::try_from(value).map_err(|error| error.to_string());
    let reply = connection
        .get_image(
            ImageFormat::Z_PIXMAP,
            root,
            narrow(region.x)?,
            narrow(region.y)?,
            short(region.width)?,
            short(region.height)?,
            u32::MAX,
        )
        .map_err(|error| error.to_string())?
        .reply()
        .map_err(|error| format!("the X server gave no picture: {error}"))?;
    if !matches!(reply.depth, 24 | 32) {
        return Err(format!("the X screen has depth {}", reply.depth));
    }
    write_bgrx_png(region.width, region.height, &reply.data)
}

// Asks the desktop portal for a screenshot of the whole desktop and keeps
// the part under `region`. The portal answers on a request object whose path
// it derives from the bus name and the token.
fn portal(region: Region) -> Result<String, String> {
    use zbus::{
        blocking::{Connection, Proxy},
        zvariant::{OwnedObjectPath, OwnedValue, Value},
    };

    let fail = |what: &str| move |error: zbus::Error| format!("{what}: {error}");
    let connection = Connection::session().map_err(fail("no session bus"))?;
    static REQUESTS: AtomicU32 = AtomicU32::new(0);
    let token = format!(
        "cranpose_shot_{}_{}",
        std::process::id(),
        REQUESTS.fetch_add(1, Ordering::Relaxed)
    );
    let sender = connection
        .unique_name()
        .ok_or("no name on the session bus")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let request_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let request = Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        request_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .map_err(fail("no portal request"))?;
    let mut responses = request
        .receive_signal("Response")
        .map_err(fail("no portal answer"))?;
    let screenshot = Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
    )
    .map_err(fail("no screenshot portal"))?;
    let options: HashMap<&str, Value<'_>> = HashMap::from([
        ("handle_token", Value::from(token.as_str())),
        ("interactive", Value::from(false)),
    ]);
    let _: OwnedObjectPath = screenshot
        .call("Screenshot", &("", options))
        .map_err(fail("the screenshot portal refused"))?;
    let answer = responses
        .next()
        .ok_or("the screenshot portal did not answer")?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = answer
        .body()
        .deserialize()
        .map_err(fail("the screenshot portal answered in an unknown form"))?;
    if code != 0 {
        return Err("the screenshot was refused or cancelled".to_owned());
    }
    let uri = results
        .get("uri")
        .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
        .ok_or("the screenshot portal gave no picture")?;
    let path = uri
        .strip_prefix("file://")
        .map(cranpose_services::percent_decode_lossy)
        .ok_or("the screenshot portal gave a picture that is not a file")?;
    let shot = crop_png(std::path::Path::new(&path), region);
    if let Err(error) = std::fs::remove_file(&path) {
        log::warn!("cranpose: the portal's screenshot stayed at {path}: {error}");
    }
    shot
}

// The part of the PNG at `path` under `region`, written as a new shot.
fn crop_png(path: &std::path::Path, region: Region) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("the picture is too large")?
    ];
    let frame = reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    let channels = match frame.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        other => return Err(format!("the screenshot has {other:?} pixels")),
    };
    let left = u32::try_from(region.x).unwrap_or(0).min(frame.width);
    let top = u32::try_from(region.y).unwrap_or(0).min(frame.height);
    let width = region.width.min(frame.width - left);
    let height = region.height.min(frame.height - top);
    let stride = frame.line_size;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for row in top..top + height {
        let start = row as usize * stride + left as usize * channels;
        let line = &pixels[start..start + width as usize * channels];
        for pixel in line.chunks_exact(channels) {
            rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
    }
    write_rgba_png(width, height, &rgba)
}

#[cfg(test)]
#[path = "tests/linux_screen_capture.rs"]
mod tests;
