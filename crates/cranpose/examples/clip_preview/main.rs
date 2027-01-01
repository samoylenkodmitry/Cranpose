//! Previews the video file that the first argument names:
//! `cargo run -p cranpose --example clip_preview --features desktop,renderer-wgpu,video -- clip.mp4`

mod preview;

use cranpose::{AppLauncher, uri_for_path};
use preview::ClipPreview;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let clip = std::env::args_os().nth(1).ok_or("name a video file")?;
    let uri = uri_for_path(clip.as_ref());
    AppLauncher::new()
        .with_title("Clip preview")
        .with_size(640, 404)
        .try_run(move || ClipPreview(uri.clone()))?;
    Ok(())
}
