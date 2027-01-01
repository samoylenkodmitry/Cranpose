use std::{
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::TreeRequest;

// Far past what an answer takes, so that a wait which ends within it ended
// for its answer.
const BOUND: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_millis(40);

// The loop of a paused app: it sleeps without an end until it is woken, and
// answers a reader that waits then.
fn paused_app(request: &Arc<TreeRequest>) -> (mpsc::Sender<()>, JoinHandle<u32>) {
    let (wake, sleeps) = mpsc::channel();
    let request = Arc::clone(request);
    let app = thread::spawn(move || {
        let mut answers = 0;
        while sleeps.recv().is_ok() {
            if request.is_pending() {
                answers += 1;
                request.answer();
            }
        }
        answers
    });
    (wake, app)
}

fn answering() -> Arc<TreeRequest> {
    let request = Arc::new(TreeRequest::new());
    request.set_answers(true);
    request
}

#[test]
fn a_read_wakes_a_paused_app_and_gets_its_answer() {
    let request = answering();
    let (wake, app) = paused_app(&request);
    for _ in 0..100 {
        let answered = request.wait(BOUND, || wake.send(()).expect("the app sleeps"));
        assert!(answered);
    }
    drop(wake);
    assert_eq!(app.join().expect("the app ends"), 100);
}

#[test]
fn a_read_that_waited_in_vain_lets_the_next_ones_pass_until_the_app_answers() {
    let request = answering();
    assert!(!request.wait(SHORT, || {}));
    let mut woken = false;
    let asked = Instant::now();
    assert!(!request.wait(BOUND, || woken = true));
    assert!(asked.elapsed() < BOUND, "the second read waits for nothing");
    assert!(woken, "the app still learns that a reader wants its tree");

    request.answer();
    let (wake, app) = paused_app(&request);
    assert!(request.wait(BOUND, || wake.send(()).expect("the app sleeps")));
    drop(wake);
    assert_eq!(app.join().expect("the app ends"), 1);
}

#[test]
fn an_app_without_a_running_loop_keeps_no_reader_waiting() {
    let request = TreeRequest::new();
    let asked = Instant::now();
    assert!(!request.wait(BOUND, || {}));
    assert!(asked.elapsed() < BOUND);
}

// The clipboard read of the app's thread waits for the UI thread. A reader
// that waits on the UI thread at that moment has to let it go.
#[test]
fn a_reader_and_an_app_that_waits_for_its_thread_do_not_hold_each_other() {
    let request = answering();
    let (ui_is_free, app_hears) = mpsc::channel();
    let (wake, sleeps) = mpsc::channel();
    let app = {
        let request = Arc::clone(&request);
        thread::spawn(move || {
            sleeps.recv().expect("the reader wakes the app");
            request.while_app_waits(|| app_hears.recv_timeout(BOUND).is_ok())
        })
    };
    let answered = request.wait(BOUND, || wake.send(()).expect("the app runs"));
    assert!(!answered, "the reader ends its wait without the tree");
    ui_is_free.send(()).expect("the app still waits");
    assert!(app.join().expect("the app ends"), "the app got its value");

    request.answer();
    let (wake, app) = paused_app(&request);
    assert!(request.wait(BOUND, || wake.send(()).expect("the app sleeps")));
    drop(wake);
    assert_eq!(app.join().expect("the app ends"), 1);
}
