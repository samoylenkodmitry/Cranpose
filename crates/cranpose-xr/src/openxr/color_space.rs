//! The OpenXR session color space: asks supporting runtimes to read sRGB swapchains as Rec. 709.

use openxr as xr;

use super::graphics::Api;

// Declares `XR_COLOR_SPACE_REC709_FB` when the runtime offers `XR_FB_color_space`. Without this,
// runtimes whose unmanaged default is Rec. 2020 apply a wide-gamut-to-Rec.709 matrix to sRGB
// swapchains, oversaturating colors and clipping low channels (such as red in blue sky).
pub(super) fn request_rec709(instance: &xr::Instance, session: &xr::Session<Api>) {
    if instance.exts().fb_color_space.is_none() {
        return;
    }
    let offered = match session.enumerate_color_spaces() {
        Ok(spaces) => spaces,
        Err(error) => {
            log::warn!("cranpose xr: color spaces: {error}");
            return;
        }
    };
    if !offered.contains(&xr::sys::ColorSpaceFB::REC709) {
        log::info!("cranpose xr: color spaces {offered:?} omit REC709; keeping runtime default");
        return;
    }
    match session.set_color_space(xr::sys::ColorSpaceFB::REC709) {
        Ok(()) => log::info!("cranpose xr: color space set to REC709 (offered {offered:?})"),
        Err(error) => log::warn!("cranpose xr: set color space REC709: {error}"),
    }
}
