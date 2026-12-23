//! The color of the icons the platform draws in its status and navigation bars
//! over an app that paints its own background under them.

use std::sync::{Mutex, PoisonError, atomic::Ordering};

use cranpose_core::DisposableEffect;
use portable_atomic::AtomicU64;

use crate::host_controller;

/// The color of the icons the platform draws in its status and navigation bars
/// over the app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SystemBarIcons {
    /// What the platform shows for the system's light or dark theme.
    #[default]
    FollowSystem,
    /// Dark icons, readable over a light background.
    Dark,
    /// Light icons, readable over a dark background.
    Light,
}

// Who asks for the icons, the weaker first: an app overrules its theme.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Asker {
    Theme,
    App,
}

struct Request {
    id: u64,
    asker: Asker,
    icons: SystemBarIcons,
}

// Every active request, oldest first.
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(0);

fn strongest(requests: &[Request]) -> SystemBarIcons {
    requests
        .iter()
        .max_by_key(|request| request.asker)
        .map_or(SystemBarIcons::FollowSystem, |request| request.icons)
}

/// The icons the most recent active [`SystemBarAppearance`] asks for. With
/// none in composition, the icons the most recent [`ThemeSystemBarAppearance`]
/// asks for, or [`SystemBarIcons::FollowSystem`].
pub fn system_bar_icons() -> SystemBarIcons {
    strongest(&REQUESTS.lock().unwrap_or_else(PoisonError::into_inner))
}

pub(crate) fn show_current_system_bar_icons() {
    show(system_bar_icons());
}

fn show(icons: SystemBarIcons) {
    if let Some(host) = host_controller() {
        host.set_system_bar_icons(icons);
    }
}

// Applies `change` and tells the host when other icons result.
fn change_requests(change: impl FnOnce(&mut Vec<Request>)) {
    let mut requests = REQUESTS.lock().unwrap_or_else(PoisonError::into_inner);
    let before = strongest(&requests);
    change(&mut requests);
    let after = strongest(&requests);
    drop(requests);
    if after != before {
        show(after);
    }
}

fn request(asker: Asker, icons: SystemBarIcons) -> u64 {
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    // A theme that follows the system leaves the bars to the other themes.
    if (asker, icons) != (Asker::Theme, SystemBarIcons::FollowSystem) {
        change_requests(|requests| requests.push(Request { id, asker, icons }));
    }
    id
}

fn withdraw(id: u64) {
    change_requests(|requests| requests.retain(|request| request.id != id));
}

#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
fn RequestIcons(asker: Asker, icons: SystemBarIcons) {
    DisposableEffect((asker, icons), move |scope| {
        let id = request(asker, icons);
        scope.on_dispose(move || withdraw(id))
    });
}

/// Shows `icons` in the status and navigation bars while this call stays in
/// composition, for an app that paints its own background under the bars:
/// Android's light and dark system bar appearance, and the iOS status bar
/// style. The most recent active call wins; when it leaves composition the one
/// before it applies again, and with none left the bars show what the theme
/// asks for with [`ThemeSystemBarAppearance`], or follow the system theme.
/// Platforms without system bars over the app ignore it.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn SystemBarAppearance(icons: SystemBarIcons) {
    RequestIcons(Asker::App, icons);
}

/// Shows the `icons` that fit a theme in the status and navigation bars while
/// this call stays in composition. A design system calls it for the light or
/// dark colors it provides. Any active [`SystemBarAppearance`] of the app wins
/// over it, [`SystemBarIcons::FollowSystem`] included. Of several themes the
/// most recent wins, and [`SystemBarIcons::FollowSystem`] asks for nothing.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn ThemeSystemBarAppearance(icons: SystemBarIcons) {
    RequestIcons(Asker::Theme, icons);
}

#[cfg(test)]
#[path = "tests/system_bars_tests.rs"]
mod tests;
