//! Screenshots of a display on Windows through GDI: the screen's device
//! context copied into a 32-bit bitmap. The screenshot holds the
//! application's own windows too.
#![expect(unsafe_code, reason = "GDI calls")]

use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SRCCOPY, SelectObject,
};

use super::{
    capture_files::{bgrx_to_rgba, shot_path, write_rgba_png},
    threaded_capture::{self, Region},
};

pub(crate) fn register() {
    threaded_capture::register(shoot, Some(capture_rgba));
}

fn shoot(region: Region) -> Result<String, String> {
    let (width, height, rgba) = capture_rgba(region)?;
    write_rgba_png(shot_path()?, width, height, &rgba)
}

fn capture_rgba(region: Region) -> Result<(u32, u32, Vec<u8>), String> {
    let width = i32::try_from(region.width).map_err(|error| error.to_string())?;
    let height = i32::try_from(region.height).map_err(|error| error.to_string())?;
    let mut bgra = vec![0u8; region.width as usize * region.height as usize * 4];
    // SAFETY: each handle is checked before use and released on every path;
    // the bitmap info asks for top-down 32-bit rows that fill `bgra` exactly.
    let copied = unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return Err("no device context for the screen".to_owned());
        }
        let memory = CreateCompatibleDC(screen);
        let bitmap = if memory.is_null() {
            std::ptr::null_mut()
        } else {
            CreateCompatibleBitmap(screen, width, height)
        };
        let mut lines = 0;
        if !bitmap.is_null() {
            let previous = SelectObject(memory, bitmap);
            let blitted = BitBlt(
                memory,
                0,
                0,
                width,
                height,
                screen,
                region.x,
                region.y,
                SRCCOPY | CAPTUREBLT,
            );
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            SelectObject(memory, previous);
            if blitted != 0 {
                lines = GetDIBits(
                    memory,
                    bitmap,
                    0,
                    region.height,
                    bgra.as_mut_ptr().cast(),
                    &mut info,
                    DIB_RGB_COLORS,
                );
            }
            DeleteObject(bitmap);
        }
        if !memory.is_null() {
            DeleteDC(memory);
        }
        ReleaseDC(std::ptr::null_mut(), screen);
        lines == height
    };
    if !copied {
        return Err("the screen could not be copied".to_owned());
    }
    Ok((region.width, region.height, bgrx_to_rgba(&bgra)))
}
