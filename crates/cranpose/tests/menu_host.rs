use std::{cell::RefCell, rc::Rc};

use cranpose::{
    CheckItem, GlobalShortcut, KeyShortcut, Menu, MenuBar, MenuEntry, MenuItem, Tray, TraySpec,
    WindowConfig, WindowModifierExt, menu_host, prelude::*, rememberWindowStateAt,
    window_host::WindowHost,
};
use cranpose_app_shell::{AppShell, default_root_key};
use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{ImageBitmap, Key, Modifiers};

fn tiny_icon(r: u8) -> ImageBitmap {
    ImageBitmap::from_rgba8(2, 2, [r, 200, 255, 255].repeat(4)).expect("valid icon")
}

fn compose_sample_menus(
    log: &Rc<RefCell<Vec<String>>>,
    show_second: &Rc<RefCell<Option<MutableState<bool>>>>,
) {
    let second = rememberMutableStateOf(|| true);
    *show_second.borrow_mut() = Some(second);

    let log_a = Rc::clone(log);
    let log_cut = Rc::clone(log);
    let log_check = Rc::clone(log);
    Tray(
        TraySpec::new(tiny_icon(10), "Cranshot")
            .templated()
            .on_action(move || log_a.borrow_mut().push("tray:a:click".into()))
            .menu(vec![
                MenuEntry::Item(MenuItem::new("Cut", move || {
                    log_cut.borrow_mut().push("tray:a:cut".into());
                })),
                MenuEntry::Submenu(Menu::new("Lang").check(CheckItem::new(
                    "English",
                    false,
                    move |next| log_check.borrow_mut().push(format!("tray:a:check:{next}")),
                ))),
            ]),
    );

    let log_hk = Rc::clone(log);
    GlobalShortcut(
        KeyShortcut::new(Key::PrintScreen, Modifiers::NONE),
        move || log_hk.borrow_mut().push("hk:print".into()),
    );

    if second.get() {
        let log_b = Rc::clone(log);
        Tray(
            TraySpec::new(tiny_icon(20), "SecondApp")
                .menu(vec![MenuEntry::Item(MenuItem::new("Ping", move || {
                    log_b.borrow_mut().push("tray:b:ping".into())
                }))]),
        );

        let win_state = rememberWindowStateAt(10.0, 20.0, 300.0, 200.0);
        let log_mb = Rc::clone(log);
        Box(
            Modifier::empty()
                .window(WindowConfig::borderless_for_state("Editor", win_state))
                .size_points(300.0, 200.0),
            BoxSpec::default(),
            move || {
                let log_mb = Rc::clone(&log_mb);
                MenuBar(vec![
                    Menu::new("File").item(MenuItem::new("Save", move || {
                        log_mb.borrow_mut().push("menu:save".into())
                    })),
                ]);
            },
        );
    }
}

#[test]
fn host_trays_menu_bars_and_shortcuts_dispatch_and_dispose_cleanly() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let show_second = Rc::new(RefCell::new(None));
    let show_second_capture = Rc::clone(&show_second);
    let log_root = Rc::clone(&log);

    let host = WindowHost::new();
    let mut shell = host.in_scope(|| {
        AppShell::new(PixelsRenderer::new(), default_root_key(), move || {
            compose_sample_menus(&log_root, &show_second_capture);
        })
    });

    host.in_scope(|| {
        shell.set_viewport(640.0, 480.0);
        shell.update();
    });

    let trays = menu_host::trays();
    assert_eq!(trays.len(), 2);
    assert_eq!(trays[0].spec.tooltip, "Cranshot");
    assert_eq!(trays[1].spec.tooltip, "SecondApp");
    assert!(menu_host::invoke_tray_action(trays[0].owner));
    assert!(menu_host::invoke_tray_entry(trays[0].owner, &[0]));
    assert!(menu_host::invoke_tray_entry(trays[0].owner, &[1, 0]));
    assert!(menu_host::invoke_tray_entry(trays[1].owner, &[0]));

    let bars = menu_host::menu_bars();
    assert_eq!(bars.len(), 1);
    assert!(bars[0].window.is_some());
    assert_eq!(bars[0].menus[0].title, "File");
    assert!(menu_host::invoke_menu_bar_entry(bars[0].owner, 0, &[0]));

    let shortcuts = menu_host::shortcuts();
    assert_eq!(shortcuts.len(), 1);
    assert!(menu_host::dispatch_shortcut(KeyShortcut::new(
        Key::PrintScreen,
        Modifiers::NONE,
    )));
    assert!(!menu_host::dispatch_shortcut(KeyShortcut::new(
        Key::A,
        Modifiers::CTRL,
    )));

    assert_eq!(
        *log.borrow(),
        vec![
            "tray:a:click",
            "tray:a:cut",
            "tray:a:check:true",
            "tray:b:ping",
            "menu:save",
            "hk:print",
        ]
    );

    let rev_before = menu_host::revision();
    show_second.borrow().expect("state").set(false);
    host.in_scope(|| shell.update());
    assert!(menu_host::revision() > rev_before);
    assert_eq!(menu_host::trays().len(), 1);
    assert!(menu_host::menu_bars().is_empty());
}
