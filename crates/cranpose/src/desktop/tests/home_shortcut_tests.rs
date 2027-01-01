use std::path::Path;

use super::{format_linux_desktop_entry, format_macos_webloc, format_windows_url, sanitize_stem};

#[test]
fn sanitizes_unsafe_shortcut_filenames() {
    assert_eq!(sanitize_stem("Mini App / Demo"), "Mini App _ Demo");
    assert_eq!(sanitize_stem("../../etc/passwd"), "etc_passwd");
    assert_eq!(sanitize_stem("..."), "shortcut");
}

#[test]
fn formats_platform_shortcut_payloads() {
    let webloc = format_macos_webloc("https://t.me/bot?start=a&b=1");
    assert!(webloc.contains("<string>https://t.me/bot?start=a&amp;b=1</string>"));

    let desktop = format_linux_desktop_entry(
        "Wallet Bot",
        "tg://resolve?domain=wallet",
        Some(Path::new("/opt/icons/wallet.png")),
    );
    assert!(desktop.contains("Name=Wallet Bot\n"));
    assert!(desktop.contains("Exec=xdg-open 'tg://resolve?domain=wallet'\n"));
    assert!(desktop.contains("Icon=/opt/icons/wallet.png\n"));

    let url = format_windows_url("https://t.me/wallet");
    assert_eq!(url, "[InternetShortcut]\r\nURL=https://t.me/wallet\r\n");
}
