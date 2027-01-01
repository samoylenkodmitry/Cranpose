use parking_lot::Mutex;

use super::*;

#[test]
fn an_ongoing_request_is_the_one_a_user_cannot_swipe_away() {
    let plain = NotifyRequest::new("scan", "Recognising", "3 of 12 pages");
    assert!(!plain.ongoing, "a plain notification is dismissable");
    assert_eq!(plain.id, "scan");
    assert_eq!(plain.title, "Recognising");
    assert_eq!(plain.body, "3 of 12 pages");
    assert_eq!(plain.deeplink, None);

    let ongoing = plain.ongoing(true);
    assert!(ongoing.ongoing);
    assert!(!ongoing.ongoing(false).ongoing);
}

#[derive(Default)]
struct Recorder {
    posted: Mutex<Vec<String>>,
}
impl Notifier for Recorder {
    fn request_permission(&self) {}
    fn allowed(&self) -> bool {
        true
    }
    fn notify(&self, request: NotifyRequest) {
        self.posted.lock().push(request.id);
    }
    fn cancel(&self, _id: &str) {}
}

#[test]
fn default_is_noop_then_registered_takes_over() {
    let _guard = crate::registry::test_service_guard();
    clear_platform_notifier();
    default_notifier().notify(NotifyRequest::new("a", "t", "b"));
    let rec = Arc::new(Recorder::default());
    set_platform_notifier(Arc::<Recorder>::clone(&rec));
    default_notifier().notify(NotifyRequest::new("done", "t", "b").with_deeplink("doc/1"));
    assert_eq!(rec.posted.lock().as_slice(), &["done".to_string()]);
    clear_platform_notifier();
}

#[cfg(all(
    feature = "notifier-native",
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
#[test]
fn desktop_command_isolates_untrusted_title_and_body() {
    let payload_title = "-evil ‘quote’ \"double\" \\ \r\n";
    let payload_body = "--flag ’; calc.exe; ‘";
    let request = NotifyRequest::new("id", payload_title, payload_body);
    let command = desktop::notify_command(&request);
    let args: Vec<&std::ffi::OsStr> = command.get_args().collect();

    #[cfg(target_os = "linux")]
    {
        let sep = args
            .iter()
            .position(|arg| *arg == std::ffi::OsStr::new("--"))
            .expect("notify-send must pass -- before title/body");
        assert_eq!(args[sep + 1], std::ffi::OsStr::new(payload_title));
        assert_eq!(args[sep + 2], std::ffi::OsStr::new(payload_body));
    }

    #[cfg(target_os = "macos")]
    {
        let sep = args
            .iter()
            .position(|arg| *arg == std::ffi::OsStr::new("--"))
            .expect("osascript must pass -- before argv");
        for arg in &args[..sep] {
            let text = arg.to_string_lossy();
            assert!(!text.contains(payload_title));
            assert!(!text.contains(payload_body));
        }
        assert_eq!(args[sep + 1], std::ffi::OsStr::new(payload_title));
        assert_eq!(args[sep + 2], std::ffi::OsStr::new(payload_body));
    }

    #[cfg(target_os = "windows")]
    {
        for arg in &args {
            let text = arg.to_string_lossy();
            assert!(!text.contains(payload_title));
            assert!(!text.contains(payload_body));
        }
        let envs: Vec<(&std::ffi::OsStr, Option<&std::ffi::OsStr>)> = command.get_envs().collect();
        assert!(envs.contains(&(
            std::ffi::OsStr::new("TOAST_TITLE"),
            Some(std::ffi::OsStr::new(payload_title)),
        )));
        assert!(envs.contains(&(
            std::ffi::OsStr::new("TOAST_BODY"),
            Some(std::ffi::OsStr::new(payload_body)),
        )));
    }
}
