//! A tray application with no Dock icon that takes a screenshot of the main
//! display on a global shortcut, Command-Shift-2 on macOS and Control-Shift-2
//! elsewhere, then covers that display with an overlay that Escape closes.
//! The overlay names the PNG and its pixel size beside the size the display
//! has in physical pixels: the two match when the capture is right.
//!
//! It exercises what a screenshot tool needs from Cranpose: an accessory
//! application, a global shortcut, the list of displays, a screenshot and a
//! window above the menu bar and full-screen spaces. On macOS the first
//! screenshot asks for Screen Recording in System Settings.
//!
//! ```text
//! cargo run -p cranpose --example screenshot_overlay \
//!     --features desktop,renderer-wgpu,global-shortcuts,screen-capture-desktop
//! ```

use cranpose::{
    AppLauncher, ApplicationPresence, GlobalShortcut, KeyShortcut, MenuEntry, MenuItem, Tray,
    TraySpec, WindowConfig, WindowFocus, WindowLevel, WindowModifierExt,
};
use cranpose_core::{CollectEvents, MutableState, SideEffect, mutableStateOf, remember};
use cranpose_services::{
    Screen, ScreenCaptureConfig, ScreenCaptureEvent, rememberScreenCaptureEvents, screens,
    take_screen_capture_screenshot,
};
use cranpose_ui::{
    Box, BoxSpec, Color, FocusRequester, ImageBitmap, KeyEventType, Modifier, Modifiers, Text,
    TextStyle, composable,
};

#[derive(Clone, PartialEq)]
struct Shot {
    screen: Screen,
    caption: String,
}

fn main() {
    AppLauncher::new()
        .with_title("Screenshot overlay")
        .with_presence(ApplicationPresence::Accessory)
        .run(|| {
            let target = remember(|| mutableStateOf(None::<Screen>)).with(|state| *state);
            let shot = remember(|| mutableStateOf(None::<Shot>)).with(|state| *state);
            let take = move || capture(target);
            CollectEvents(rememberScreenCaptureEvents(), (), move |event| {
                show(event, target, shot);
            });
            GlobalShortcut(
                KeyShortcut::new(
                    cranpose_ui::Key::Two,
                    Modifiers {
                        ctrl: true,
                        shift: true,
                        ..Modifiers::NONE
                    },
                ),
                take,
            );
            if let Ok(icon) = ImageBitmap::from_rgba8(2, 2, vec![255; 16]) {
                Tray(TraySpec::new(icon, "Screenshot overlay").menu(vec![
                    MenuEntry::Item(MenuItem::new("Capture", take)),
                    MenuEntry::Item(MenuItem::new("Quit", cranpose_services::exit_app)),
                ]));
            }
            if let Some(shot_now) = shot.get() {
                Overlay(shot_now, shot);
            }
        });
}

// Asks for a screenshot of the display at the desktop's origin, the main one,
// at its physical pixel size.
fn capture(target: MutableState<Option<Screen>>) {
    let all = screens();
    let Some(screen) = all
        .iter()
        .find(|screen| screen.x == 0.0 && screen.y == 0.0)
        .or(all.first())
        .copied()
    else {
        log::warn!("no display to capture");
        return;
    };
    target.set(Some(screen));
    let config = ScreenCaptureConfig {
        width: (screen.width * screen.scale).round() as u32,
        height: (screen.height * screen.scale).round() as u32,
        screen: Some(screen.id),
        ..ScreenCaptureConfig::default()
    };
    if let Err(error) = take_screen_capture_screenshot(config) {
        log::warn!("the screenshot did not start: {error}");
    }
}

fn show(
    event: ScreenCaptureEvent,
    target: MutableState<Option<Screen>>,
    shot: MutableState<Option<Shot>>,
) {
    let Some(screen) = target.get_non_reactive() else {
        return;
    };
    let caption = match event {
        ScreenCaptureEvent::ScreenshotReady { path } => format!(
            "{path}\nPNG {}, display {}x{} physical pixels.\nEscape closes the overlay.",
            png_size(&path).map_or_else(|| "unreadable".to_owned(), |(w, h)| format!("{w}x{h}")),
            (screen.width * screen.scale).round(),
            (screen.height * screen.scale).round(),
        ),
        ScreenCaptureEvent::Failed { reason, .. } => {
            format!("The screenshot failed: {reason}\nEscape closes the overlay.")
        }
        _ => return,
    };
    shot.set(Some(Shot { screen, caption }));
}

// The width and height a PNG's header states.
fn png_size(path: &str) -> Option<(u32, u32)> {
    let bytes = std::fs::read(path).ok()?;
    let header = bytes.get(16..24)?;
    let width = u32::from_be_bytes(header.get(0..4)?.try_into().ok()?);
    let height = u32::from_be_bytes(header.get(4..8)?.try_into().ok()?);
    Some((width, height))
}

#[composable(no_skip)]
fn Overlay(shot_now: Shot, shot: MutableState<Option<Shot>>) {
    let screen = shot_now.screen;
    let focus = remember(FocusRequester::new).with(Clone::clone);
    let asked = focus.clone();
    SideEffect(move || {
        if let Err(error) = asked.request_focus() {
            log::debug!("the overlay is not focusable yet: {error:?}");
        }
    });
    Box(
        Modifier::empty()
            .window(
                WindowConfig::borderless("Screenshot", screen.width, screen.height)
                    .with_position(screen.x, screen.y)
                    .with_level(WindowLevel::Overlay)
                    .with_transparent(true)
                    .with_shadow(false)
                    .with_focus(WindowFocus::Always),
            )
            .fill_max_size()
            .background(Color::rgba(1.0, 1.0, 1.0, 0.7))
            .on_key_event(move |event| {
                let close = event.key() == cranpose_ui::Key::Escape
                    && event.type_() == KeyEventType::KeyDown;
                if close {
                    shot.set(None);
                }
                close
            })
            .focus_requester(&focus)
            .focusable(),
        BoxSpec::default(),
        move || {
            Text(
                shot_now.caption.clone(),
                Modifier::empty().padding(48.0),
                TextStyle::default(),
            );
        },
    );
}
