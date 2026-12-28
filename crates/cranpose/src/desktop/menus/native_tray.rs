//! The tray icon on macOS and Windows.

use std::sync::Arc;

use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use super::{
    NativeEvent,
    native_items::{build_items, item_refs},
    queue,
};
use crate::menu_host::TraySpec;

pub(super) fn queue_events() {
    muda::MenuEvent::set_event_handler(Some(Arc::new(|event: muda::MenuEvent| {
        queue(NativeEvent::Menu(event.id.0));
    })));
    TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            queue(NativeEvent::TrayAction);
        }
    }));
}

pub(super) struct TrayIcon(tray_icon::TrayIcon);

impl TrayIcon {
    pub(super) fn new(spec: &TraySpec) -> Option<Self> {
        let icon = icon(spec)?;
        with_icon(TrayIconBuilder::new(), icon, spec)
            .with_tooltip(&spec.tooltip)
            .with_menu(Box::new(menu(spec)))
            .with_menu_on_left_click(spec.on_action.is_none())
            .build()
            .map(Self)
            .map_err(|error| log::warn!("cranpose: the tray icon could not show: {error}"))
            .ok()
    }

    pub(super) fn show(&mut self, spec: &TraySpec) {
        let Some(icon) = icon(spec) else {
            return;
        };
        let Self(tray) = self;
        if let Err(error) = set_icon(tray, icon, spec) {
            log::warn!("cranpose: the tray icon could not change: {error}");
        }
        if let Err(error) = tray.set_tooltip(Some(&spec.tooltip)) {
            log::warn!("cranpose: the tray tooltip could not change: {error}");
        }
        tray.set_menu(Some(Box::new(menu(spec))));
        tray.set_show_menu_on_left_click(spec.on_action.is_none());
    }
}

fn icon(spec: &TraySpec) -> Option<Icon> {
    let icon = &spec.icon;
    Icon::from_rgba(
        icon.rgba8_pixels().into_owned(),
        icon.width(),
        icon.height(),
    )
    .map_err(|error| log::warn!("cranpose: the tray icon is unusable: {error}"))
    .ok()
}

fn menu(spec: &TraySpec) -> muda::Menu {
    let menu = muda::Menu::new();
    if let Err(error) = menu.append_items(&item_refs(&build_items(&spec.menu, "tray"))) {
        log::warn!("cranpose: the tray menu could not be built: {error}");
    }
    menu
}

#[cfg(target_os = "macos")]
fn with_icon(builder: TrayIconBuilder, icon: Icon, spec: &TraySpec) -> TrayIconBuilder {
    match spec.template {
        true => builder.with_icon_templated(icon),
        false => builder.with_icon(icon),
    }
}

#[cfg(not(target_os = "macos"))]
fn with_icon(builder: TrayIconBuilder, icon: Icon, _spec: &TraySpec) -> TrayIconBuilder {
    builder.with_icon(icon)
}

#[cfg(target_os = "macos")]
fn set_icon(tray: &tray_icon::TrayIcon, icon: Icon, spec: &TraySpec) -> tray_icon::Result<()> {
    match spec.template {
        true => tray.set_icon_templated(Some(icon)),
        false => tray.set_icon(Some(icon)),
    }
}

#[cfg(not(target_os = "macos"))]
fn set_icon(tray: &tray_icon::TrayIcon, icon: Icon, _spec: &TraySpec) -> tray_icon::Result<()> {
    tray.set_icon(Some(icon))
}
