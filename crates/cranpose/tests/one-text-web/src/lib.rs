// An application of one text. `just web-one-text-page` checks what its page
// downloads, so nothing beyond the text belongs here.
#![cfg(target_arch = "wasm32")]

use cranpose::{AppLauncher, prelude::*};
use wasm_bindgen::prelude::*;

#[global_allocator]
static HEAP: cranpose::web::Heap = cranpose::web::Heap::new();

static FONTS: &[&[u8]] = &[include_bytes!(
    "../../../../cranpose-ui/assets/CranposeTestMono.ttf"
)];

#[composable]
fn OneText() {
    Text("Hello", Modifier::empty(), TextStyle::default());
}

#[wasm_bindgen]
pub async fn run_app(canvas_id: &str) -> Result<(), JsValue> {
    AppLauncher::new()
        .with_fonts(FONTS)
        .run_web(canvas_id, OneText)
        .await
}
