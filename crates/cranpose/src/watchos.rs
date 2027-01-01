//! Experimental watchOS host runtime.
//!
//! watchOS gives an app no Metal of its own, so the host draws with
//! SpriteKit: each frame the runtime hands it the scene as sprites
//! ([`Application::sprites`]), and SpriteKit puts them on the GPU. The same
//! scene rasterizes on the CPU as well ([`Application::pixels`]), which is
//! what snapshots and tests read.
//!
//! The native host owns presentation and feeds physical surface sizes, touch
//! positions in points, crown deltas, and lifecycle changes into this runtime.
//! Application content remains an ordinary Rust composable. No wgpu or winit
//! dependency is required. The host installs the application's folders and
//! taps. [`start_services`] adds the services that the application declares.
//! Audio playback, purchases, and accessibility are not yet implemented by this
//! experimental host.

pub use cranpose_render_pixels::sprites::{SPRITE_FLOATS, SpriteFrame, TextureUpload, field};
use cranpose_services::SystemTheme;
use cranpose_ui::EdgeInsets;

pub use crate::framebuffer::{NextTick, SurfaceError};
use crate::{
    capabilities::AppCapabilities,
    framebuffer::{Framebuffer, PixelRect, TouchPhase, frame_bytes},
};

/// Starts the services declared by the application's build script, before the
/// host creates the [`Application`]: the microphone, and with their cargo
/// features the heart rate, the rotation of the watch and the link to the
/// iPhone app. The first call of a service that nothing started logs the line
/// that the build script needs.
///
/// ```ignore
/// cranpose::app_capabilities!();
///
/// cranpose::watchos::start_services(&CAPABILITIES);
/// ```
#[cfg_attr(
    not(target_os = "watchos"),
    expect(unused_variables, reason = "only a watch starts services")
)]
pub fn start_services(capabilities: &AppCapabilities) {
    #[cfg(target_os = "watchos")]
    capabilities.start(crate::capabilities::LAUNCH);
}

/// One watch UI composition, drawn as sprites or into a retained RGBA
/// framebuffer on request.
///
/// Create and use this object on the native host's main thread.
pub struct Application {
    framebuffer: Framebuffer,
    pixels: Vec<u8>,
    areas: Vec<PixelRect>,
    sprites: SpriteFrame,
    sprites_picture: Option<u64>,
}

impl Application {
    /// Composes shared application content at the display's physical resolution.
    /// `density` is physical pixels per point, as reported by the watch.
    /// Text draws in `fonts`; with none, in the embedded default font of the
    /// `embedded-default-font` feature.
    /// The host calls [`Self::set_active`] when the scene enters the foreground
    /// and [`Self::set_visible`] when it goes to the background or returns.
    pub fn new(
        width: u32,
        height: u32,
        density: f32,
        fonts: &[&'static [u8]],
        content: impl FnMut() + 'static,
    ) -> Result<Self, SurfaceError> {
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(frame_bytes(width, height, density)?)
            .map_err(|_| SurfaceError)?;
        #[cfg(target_os = "watchos")]
        crate::watchos_services::register();
        // A watch shows its apps on black.
        let framebuffer =
            Framebuffer::new(width, height, density, SystemTheme::Dark, fonts, content)?;
        pixels.resize(pixels.capacity(), 0);
        let mut sprites = SpriteFrame::default();
        apply_sprite_budget(&mut sprites);
        Ok(Self {
            framebuffer,
            pixels,
            areas: Vec::new(),
            sprites,
            sprites_picture: None,
        })
    }

    /// Applies the screen's safe area in points: the edges the system draws
    /// on, such as the clock. Content reads it from `local_safe_area_insets`.
    /// Negative and non-finite edges count as none.
    pub fn set_safe_area(&mut self, left: f32, top: f32, right: f32, bottom: f32) {
        let edge = |value: f32| {
            if value.is_finite() {
                value.max(0.0)
            } else {
                0.0
            }
        };
        self.framebuffer.set_safe_area(EdgeInsets::from_components(
            edge(left),
            edge(top),
            edge(right),
            edge(bottom),
        ));
    }

    /// Applies a new physical surface size without replacing the composition.
    pub fn resize(&mut self, width: u32, height: u32, density: f32) -> Result<(), SurfaceError> {
        let len = frame_bytes(width, height, density)?;
        if len > self.pixels.len() {
            self.pixels
                .try_reserve_exact(len - self.pixels.len())
                .map_err(|_| SurfaceError)?;
        }
        self.framebuffer.resize(width, height, density)?;
        self.pixels.resize(len, 0);
        Ok(())
    }

    /// Advances the shared frame clock. Returns whether the picture changed,
    /// so a new frame should be presented.
    pub fn tick(&mut self, elapsed_nanos: u64) -> bool {
        self.framebuffer.tick(elapsed_nanos)
    }

    /// Runs the tasks woken since they last ran and says when the host must
    /// call [`Self::tick`] next. Until then the host stops its frame loop, so
    /// a still screen wakes the watch for no frames.
    pub fn next_tick(&mut self) -> NextTick {
        self.framebuffer.next_tick()
    }

    /// Calls `waker` from any thread when work arrives for the main thread,
    /// such as a coroutine's continuation, so a host resting on
    /// [`NextTick::OnWake`] ticks again.
    pub fn set_frame_waker(&mut self, waker: impl Fn() + Send + Sync + 'static) {
        self.framebuffer.set_frame_waker(waker);
    }

    /// The current picture as a row-major, straight-alpha RGBA8 image,
    /// rasterized on the CPU when it changed.
    pub fn pixels(&mut self) -> &[u8] {
        self.framebuffer.changed_areas(&mut self.areas);
        self.areas.sort_unstable_by_key(|area| area.y);
        let width = self.framebuffer.width();
        let row_bytes = width as usize * 4;
        let mut spans = self.areas.iter().map(|area| (area.y, area.y + area.height));
        let mut current = spans.next();
        while let Some((top, bottom)) = current {
            let mut bottom = bottom;
            current = None;
            for (next_top, next_bottom) in spans.by_ref() {
                if next_top > bottom {
                    current = Some((next_top, next_bottom));
                    break;
                }
                bottom = bottom.max(next_bottom);
            }
            let rows = top as usize * row_bytes..bottom as usize * row_bytes;
            self.framebuffer.draw_area(
                PixelRect {
                    x: 0,
                    y: top,
                    width,
                    height: bottom - top,
                },
                &mut self.pixels[rows],
            );
        }
        &self.pixels
    }

    /// The sprites [`Self::sprites`] composed last, without composing.
    pub fn last_sprites(&self) -> &SpriteFrame {
        &self.sprites
    }

    /// The current picture as sprites for SpriteKit, with the textures it
    /// first uses and those it no longer does; see
    /// [`cranpose_render_pixels::sprites`]. Composed when the picture
    /// changed; until it changes again, the same frame, uploads included.
    pub fn sprites(&mut self) -> &SpriteFrame {
        let picture = self.framebuffer.picture();
        if self.sprites_picture != Some(picture) {
            let sprites = &mut self.sprites;
            apply_sprite_budget(sprites);
            self.framebuffer
                .with_renderer(|renderer, width, height, density| {
                    renderer.compose_sprites(sprites, width, height, density);
                });
            self.sprites_picture = Some(picture);
        }
        &self.sprites
    }

    /// Returns the physical image width.
    pub fn width(&self) -> u32 {
        self.framebuffer.width()
    }

    /// Returns the physical image height.
    pub fn height(&self) -> u32 {
        self.framebuffer.height()
    }

    /// Routes one touch sample in display points: down=0, move=1, up=2, cancel=3.
    /// Invalid phases and non-finite coordinates are ignored.
    pub fn touch(&mut self, phase: u8, x: f32, y: f32) {
        let phase = match phase {
            0 => TouchPhase::Down,
            1 => TouchPhase::Move,
            2 => TouchPhase::Up,
            3 => TouchPhase::Cancel,
            _ => return,
        };
        self.framebuffer.touch(phase, x, y);
    }

    /// Routes crown units through Cranpose's existing detent-to-scroll conversion.
    /// The native host supplies the timestamp in milliseconds since launch.
    pub fn crown(&mut self, delta: f32, elapsed_millis: u64) -> bool {
        self.framebuffer.rotary(delta, elapsed_millis)
    }

    /// Suspends frame production and cancels held touches when leaving the foreground.
    /// Content sees [`LifecycleState::Paused`](cranpose_services::LifecycleState::Paused)
    /// while the scene is inactive. The app may still be on the screen then,
    /// as with the wrist down in Always On.
    pub fn set_active(&mut self, active: bool) {
        self.framebuffer.set_active(active);
    }

    /// Marks whether the app is on the screen. The host passes `false` when
    /// the scene goes to the background. Content sees that as
    /// [`LifecycleState::Stopped`](cranpose_services::LifecycleState::Stopped).
    /// The host passes `true` when the scene comes back.
    pub fn set_visible(&mut self, visible: bool) {
        self.framebuffer.set_visible(visible);
    }
}

fn apply_sprite_budget(sprites: &mut SpriteFrame) {
    if let Some(limit) = cranpose_services::device_info().process_memory_limit_bytes() {
        sprites.set_texture_budget_bytes(SpriteFrame::budget_from_process_limit(limit));
    }
}
