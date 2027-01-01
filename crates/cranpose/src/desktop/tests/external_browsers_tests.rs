use std::path::PathBuf;

use super::{expand_linux_exec_tokens, parse_linux_desktop_browser};

#[test]
fn linux_desktop_entry_parses_https_browser_and_ignores_hidden_or_non_browser() {
    let valid = "\
[Desktop Entry]
Type=Application
Name=Firefox Web Browser
Exec=/usr/bin/firefox --new-tab %u
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
";
    let parsed = parse_linux_desktop_browser(
        "firefox.desktop",
        PathBuf::from("/usr/share/applications/firefox.desktop"),
        valid,
    )
    .expect("valid https browser");
    assert_eq!(parsed.id, "firefox.desktop");
    assert_eq!(parsed.display_name, "Firefox Web Browser");
    assert_eq!(
        expand_linux_exec_tokens(&parsed.exec_line, "https://cranpose.dev"),
        vec![
            "/usr/bin/firefox".to_owned(),
            "--new-tab".to_owned(),
            "https://cranpose.dev".to_owned(),
        ]
    );

    let hidden = "\
[Desktop Entry]
Name=Hidden Browser
Exec=/usr/bin/hidden %u
NoDisplay=true
MimeType=x-scheme-handler/https;
";
    assert!(
        parse_linux_desktop_browser(
            "hidden.desktop",
            PathBuf::from("/usr/share/applications/hidden.desktop"),
            hidden,
        )
        .is_none()
    );

    let non_browser = "\
[Desktop Entry]
Name=Text Editor
Exec=/usr/bin/editor %F
MimeType=text/plain;
";
    assert!(
        parse_linux_desktop_browser(
            "editor.desktop",
            PathBuf::from("/usr/share/applications/editor.desktop"),
            non_browser,
        )
        .is_none()
    );
}
