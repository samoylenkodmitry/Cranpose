use std::{
    net::TcpListener,
    path::Path,
    pin::pin,
    process::Command,
    task::{Context, Waker},
};

use cranpose_services::{HttpControl, HttpRequest, default_http_client, windowless_command};

const SERVER: &str = "CRANPOSE_TEST_EXIT_SERVER";
const PROGRAMS: usize = 4;
const TEST: &str =
    "http_exit_during_request::a_program_that_ends_while_a_request_connects_ends_without_an_abort";

// The system unloads this library after the program cleaned up. The pause keeps
// the program's other threads running past that cleanup, where a busy machine
// leaves them now and then.
const PAUSE_AFTER_CLEANUP: &str = "#include <unistd.h>
__attribute__((destructor)) static void pause_after_cleanup(void) { usleep(500000); }
";

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test starts itself again and tells the child its server through the environment"
)]
fn a_program_that_ends_while_a_request_connects_ends_without_an_abort() {
    if let Ok(server) = std::env::var(SERVER) {
        request_then_exit(&server);
    }

    let directory = tempfile::tempdir().expect("directory for the library");
    let library = directory.path().join("pause.so");
    build_library(PAUSE_AFTER_CLEANUP, &library);
    let listener = TcpListener::bind("127.0.0.1:0").expect("local server");
    let server = format!("https://{}/", listener.local_addr().expect("address"));
    std::thread::spawn(move || {
        let _held: Vec<_> = listener.incoming().collect();
    });

    let programs: Vec<_> = (0..PROGRAMS)
        .map(|_| {
            Command::new(std::env::current_exe().expect("this test program"))
                .args(["--exact", TEST])
                .env(SERVER, &server)
                .env("LD_PRELOAD", &library)
                .spawn()
                .expect("the program starts")
        })
        .collect();
    for mut program in programs {
        let status = program.wait().expect("the program ends");
        assert!(status.success(), "the program ended with {status}");
    }
}

fn build_library(source: &str, library: &Path) {
    let file = library.with_extension("c");
    std::fs::write(&file, source).expect("source of the library");
    let status = windowless_command("cc")
        .args(["-shared", "-fPIC", "-o"])
        .args([library, &file])
        .status()
        .expect("a C compiler, which links Rust programs too");
    assert!(status.success(), "cc ended with {status}");
}

fn request_then_exit(server: &str) -> ! {
    let client = default_http_client();
    let request = HttpRequest::get(server);
    let mut response = pin!(client.send(&request, HttpControl::new()));
    assert!(
        response
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending(),
        "the server never answers"
    );
    std::process::exit(0);
}
