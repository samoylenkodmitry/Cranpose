use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, FrameUpdateResult};
use cranpose_render_pixels::{Picture, PixelRect};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use super::renderer::WebRenderer;

pub(crate) fn open_2d_context(
    canvas: &HtmlCanvasElement,
) -> Result<CanvasRenderingContext2d, JsValue> {
    let options = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&options, &"alpha".into(), &JsValue::FALSE);
    let raw = canvas
        .get_context_with_context_options("2d", &options)
        .ok()
        .flatten()
        .or_else(|| canvas.get_context("2d").ok().flatten())
        .ok_or_else(|| JsValue::from_str("canvas.getContext(\"2d\") returned null"))?;
    raw.dyn_into::<CanvasRenderingContext2d>()
        .map_err(|_| JsValue::from_str("canvas 2d context is not a CanvasRenderingContext2d"))
}

// Presents frames drawn by `PixelsRenderer` onto an HTML 2D canvas, updating
// only the damaged rectangles each frame while reusing the RGBA scratch buffer.
pub(crate) struct PixelsCanvasPresenter {
    context: CanvasRenderingContext2d,
    picture: RefCell<Picture>,
    size: Cell<(u32, u32)>,
    scale: Cell<f32>,
    dirty: Rc<Cell<bool>>,
    changed: RefCell<Vec<PixelRect>>,
    scratch: RefCell<Vec<u8>>,
}

impl PixelsCanvasPresenter {
    pub(crate) fn new(
        context: CanvasRenderingContext2d,
        size: (u32, u32),
        scale: f32,
        dirty: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            context,
            picture: RefCell::new(Picture::default()),
            size: Cell::new(size),
            scale: Cell::new(scale),
            dirty,
            changed: RefCell::new(Vec::new()),
            scratch: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        self.size.get()
    }

    pub(crate) fn resize(&self, width: u32, height: u32, scale: f32) {
        self.size.set((width, height));
        self.scale.set(scale);
        // Setting `canvas.width`/`canvas.height` clears the 2D backing store
        // even when dimensions are unchanged, so discard the cached picture to
        // force a full repaint on the next present.
        *self.picture.borrow_mut() = Picture::default();
        self.dirty.set(true);
    }

    pub(crate) fn presents(&self, update: FrameUpdateResult) -> bool {
        self.dirty.get() || update.visual_changed
    }

    pub(crate) fn present(
        &self,
        app: &RefCell<AppShell<WebRenderer>>,
        started_at: web_time::Instant,
    ) -> bool {
        let (width, height) = self.size.get();
        if width == 0 || height == 0 {
            self.dirty.set(false);
            return false;
        }
        let scale = self.scale.get();
        let mut app_mut = app.borrow_mut();
        let Some(pixels) = app_mut.renderer().as_pixels() else {
            return false;
        };
        let mut picture = self.picture.borrow_mut();
        let mut changed = self.changed.borrow_mut();
        pixels.update_picture(&mut picture, width, height, scale, &mut changed);
        if !changed.is_empty() {
            let mut scratch = self.scratch.borrow_mut();
            for &rect in changed.iter() {
                if rect.width == 0 || rect.height == 0 {
                    continue;
                }
                let Some(bytes) = (rect.width as usize)
                    .checked_mul(rect.height as usize)
                    .and_then(|count| count.checked_mul(4))
                else {
                    continue;
                };
                if scratch.len() < bytes {
                    scratch.resize(bytes, 0);
                }
                let buf = &mut scratch[..bytes];
                pixels.draw_picture_area(&picture, rect, buf);
                match ImageData::new_with_u8_clamped_array_and_sh(
                    Clamped(buf),
                    rect.width,
                    rect.height,
                ) {
                    Ok(image) => {
                        if let Err(error) = self.context.put_image_data(
                            &image,
                            f64::from(rect.x),
                            f64::from(rect.y),
                        ) {
                            log::error!("web 2d canvas putImageData failed: {error:?}");
                        }
                    }
                    Err(error) => {
                        log::error!("web 2d canvas ImageData creation failed: {error:?}");
                    }
                }
            }
        }
        app_mut.record_presented_frame(started_at, web_time::Instant::now());
        self.dirty.set(false);
        true
    }
}
