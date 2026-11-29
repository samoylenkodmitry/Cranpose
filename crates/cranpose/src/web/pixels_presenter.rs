use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, FrameUpdateResult};
use cranpose_render_pixels::{Picture, PixelRect};
use wasm_bindgen::{JsCast, JsValue, prelude::wasm_bindgen};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use super::renderer::WebRenderer;

const MAX_PENDING_DAMAGE: usize = 16;

#[wasm_bindgen(inline_js = r#"
export class CanvasImageBuffer {
    constructor(context) {
        this.context = context;
        this.image = null;
        this.buffer = null;
        this.ptr = 0;
        this.width = 0;
        this.height = 0;
    }

    bind(memory, ptr, width, height) {
        const buf = memory.buffer;
        if (
            !this.image ||
            this.buffer !== buf ||
            this.ptr !== ptr ||
            this.width !== width ||
            this.height !== height
        ) {
            const len = width * height * 4;
            const view = new Uint8ClampedArray(buf, ptr, len);
            this.image = new ImageData(view, width, height);
            this.buffer = buf;
            this.ptr = ptr;
            this.width = width;
            this.height = height;
        }
    }

    putRect(x, y, w, h) {
        this.context.putImageData(this.image, 0, 0, x, y, w, h);
    }

    reset() {
        this.image = null;
        this.buffer = null;
        this.ptr = 0;
        this.width = 0;
        this.height = 0;
    }
}
"#)]
extern "C" {
    type CanvasImageBuffer;

    #[wasm_bindgen(constructor)]
    fn new(context: CanvasRenderingContext2d) -> CanvasImageBuffer;

    #[wasm_bindgen(method, catch)]
    fn bind(
        this: &CanvasImageBuffer,
        memory: &JsValue,
        ptr: u32,
        width: u32,
        height: u32,
    ) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch, js_name = putRect)]
    fn put_rect(this: &CanvasImageBuffer, x: u32, y: u32, w: u32, h: u32) -> Result<(), JsValue>;

    #[wasm_bindgen(method)]
    fn reset(this: &CanvasImageBuffer);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelsPresentOutcome {
    Presented,
    Skipped,
    RetryUpload,
}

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

fn rects_overlap_or_touch(a: PixelRect, b: PixelRect) -> bool {
    let a_right = a.x.saturating_add(a.width);
    let a_bottom = a.y.saturating_add(a.height);
    let b_right = b.x.saturating_add(b.width);
    let b_bottom = b.y.saturating_add(b.height);
    a.x <= b_right && b.x <= a_right && a.y <= b_bottom && b.y <= a_bottom
}

fn union_rect(a: PixelRect, b: PixelRect) -> PixelRect {
    let min_x = a.x.min(b.x);
    let min_y = a.y.min(b.y);
    let max_x = a.x.saturating_add(a.width).max(b.x.saturating_add(b.width));
    let max_y =
        a.y.saturating_add(a.height)
            .max(b.y.saturating_add(b.height));
    PixelRect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }
}

fn push_damage(pending: &mut Vec<PixelRect>, mut rect: PixelRect) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let mut index = 0;
    while index < pending.len() {
        if rects_overlap_or_touch(pending[index], rect) {
            rect = union_rect(pending.swap_remove(index), rect);
            index = 0;
        } else {
            index += 1;
        }
    }
    if pending.len() >= MAX_PENDING_DAMAGE {
        let merged = pending.drain(..).fold(rect, union_rect);
        pending.push(merged);
    } else {
        pending.push(rect);
    }
}

// Presents frames drawn by `PixelsRenderer` onto an HTML 2D canvas, keeping one
// `ImageData` over the full RGBA buffer (recreated only on resize or Wasm
// memory growth) and uploading only damaged rectangles each frame.
pub(crate) struct PixelsCanvasPresenter {
    image: CanvasImageBuffer,
    picture: RefCell<Picture>,
    size: Cell<(u32, u32)>,
    scale: Cell<f32>,
    dirty: Rc<Cell<bool>>,
    changed: RefCell<Vec<PixelRect>>,
    pending: RefCell<Vec<PixelRect>>,
    frame: RefCell<Vec<u8>>,
}

impl PixelsCanvasPresenter {
    pub(crate) fn new(
        context: CanvasRenderingContext2d,
        size: (u32, u32),
        scale: f32,
        dirty: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            image: CanvasImageBuffer::new(context),
            picture: RefCell::new(Picture::default()),
            size: Cell::new(size),
            scale: Cell::new(scale),
            dirty,
            changed: RefCell::new(Vec::new()),
            pending: RefCell::new(Vec::new()),
            frame: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        self.size.get()
    }

    pub(crate) fn resize(&self, width: u32, height: u32, scale: f32) {
        self.size.set((width, height));
        self.scale.set(scale);
        // Setting `canvas.width`/`canvas.height` clears the 2D backing store
        // even when dimensions are unchanged, so discard the cached picture and
        // `ImageData` to force a full repaint on the next present.
        *self.picture.borrow_mut() = Picture::default();
        self.pending.borrow_mut().clear();
        self.image.reset();
        self.dirty.set(true);
    }

    pub(crate) fn presents(&self, update: FrameUpdateResult) -> bool {
        self.dirty.get() || update.visual_changed
    }

    pub(crate) fn present(
        &self,
        app: &RefCell<AppShell<WebRenderer>>,
        started_at: web_time::Instant,
    ) -> PixelsPresentOutcome {
        let (width, height) = self.size.get();
        if width == 0 || height == 0 {
            self.dirty.set(false);
            return PixelsPresentOutcome::Skipped;
        }
        let scale = self.scale.get();
        let mut app_mut = app.borrow_mut();
        let Some(pixels) = app_mut.renderer().as_pixels() else {
            return PixelsPresentOutcome::Skipped;
        };
        let mut picture = self.picture.borrow_mut();
        let mut changed = self.changed.borrow_mut();
        let mut pending = self.pending.borrow_mut();
        pixels.update_picture(&mut picture, width, height, scale, &mut changed);
        for &rect in changed.iter() {
            push_damage(&mut pending, rect);
        }
        if !pending.is_empty() {
            let Some(bytes) = (width as usize)
                .checked_mul(height as usize)
                .and_then(|count| count.checked_mul(4))
            else {
                log::error!("web 2d canvas frame size overflowed for {width}x{height}");
                self.dirty.set(true);
                return PixelsPresentOutcome::RetryUpload;
            };
            let mut frame = self.frame.borrow_mut();
            if frame.len() != bytes {
                frame.resize(bytes, 0);
            }
            for &rect in pending.iter() {
                pixels.draw_picture_area_in_frame(&picture, rect, &mut frame, width);
            }
            // Bind `ImageData` after all Rust rasterization finishes so any
            // glyph-cache allocation that grows Wasm linear memory happens
            // before JS creates or validates the view over `memory.buffer`.
            let memory = wasm_bindgen::memory();
            let ptr = frame.as_ptr() as u32;
            if let Err(error) = self.image.bind(&memory, ptr, width, height) {
                log::error!("web 2d canvas ImageData creation failed: {error:?}");
                self.dirty.set(true);
                return PixelsPresentOutcome::RetryUpload;
            }
            let mut failed = 0usize;
            for index in 0..pending.len() {
                let rect = pending[index];
                if let Err(error) = self.image.put_rect(rect.x, rect.y, rect.width, rect.height) {
                    log::error!("web 2d canvas putImageData failed: {error:?}");
                    pending[failed] = rect;
                    failed += 1;
                }
            }
            pending.truncate(failed);
            if !pending.is_empty() {
                self.dirty.set(true);
                return PixelsPresentOutcome::RetryUpload;
            }
        }
        app_mut.record_presented_frame(started_at, web_time::Instant::now());
        self.dirty.set(false);
        PixelsPresentOutcome::Presented
    }
}
