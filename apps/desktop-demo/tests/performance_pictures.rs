// The Performance tab marks a subject whose picture of a screen is not the
// expected one, and shows the windows the run compared.

use std::{
    io::Cursor,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use cranpose_core::CompositionLocalProvider;
use cranpose_services::{
    local_http_client, BytesBody, HttpClient, HttpClientRef, HttpControl, HttpFuture, HttpRequest,
    HttpResponse,
};
use cranpose_testing::robot::{create_headless_robot_test, RobotTestRule, TestRenderer};
use desktop_app::app::performance_dashboard::{FrameSource, PerfIndex, PerformanceDashboard};

const PICTURES: &str = r#""pictures": {"reference": "Compose", "frame": 10, "limit_pct": 2.0,
  "changed_pct": {"cranpose": 1.4, "skjar": 35.6}, "missing": {"makepad": "the app shows no window"}},"#;

fn index(pictures: &str) -> String {
    format!(
        r#"{{"runs": [{{"file": "runs/x.json", "kind": "frameworks",
  "started_at": "2026-12-22T02:00:00+00:00", "device": "Intel Core i5-12400 · UHD Graphics 730 · Linux",
  "protocol": {{"run_s": 10, "starts": ["first", "second"], "mangohud": "v0.8.4", "display_hz": 200.0,
               "update_reader": 2, "first_frame_reader": 2}},
  "subjects": [{{"name": "compose", "label": "Compose 1.11.2"}}, {{"name": "cranpose", "label": "Cranpose"}},
               {{"name": "skjar", "label": "Skjár b90ff06e"}}, {{"name": "makepad", "label": "Makepad 1.0.0"}}],
  "scenarios": {{"gauntlet": {{"legs": 4, {pictures} "starts": {{
    "first": {{"summary": {{"compose": {{"fps": 90.0, "shown_fps": 90.0}}, "cranpose": {{"fps": 192.1, "shown_fps": 192.1}},
                          "skjar": {{"fps": 156.6, "shown_fps": 156.6}}, "makepad": {{"fps": 51.4, "shown_fps": 51.4}}}}}},
    "second": {{"summary": {{}}}}}}}}}}}}]}}"#
    )
}

fn texts_of(index: &str) -> Vec<String> {
    let index = Rc::new(PerfIndex::parse(index).expect("the fixture parses"));
    create_headless_robot_test(1100, 4000, move || {
        PerformanceDashboard(Rc::clone(&index), None, FrameSource::Files(Rc::default()));
    })
    .get_all_text()
}

#[test]
fn a_card_marks_the_subject_whose_picture_differs_and_the_one_not_compared() {
    let texts = texts_of(&index(PICTURES));
    let marks: Vec<(&str, &str)> = texts
        .windows(2)
        .filter(|pair| pair[1].starts_with("picture "))
        .map(|pair| (pair[0].as_str(), pair[1].as_str()))
        .collect();
    assert_eq!(
        marks,
        [
            ("Skjár b90ff06e", "picture differs 36%"),
            ("Makepad 1.0.0", "picture not compared"),
        ],
        "each mark stands under its subject's name; {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text.starts_with(
            "Pictures: each subject's window stopped on frame 10 is compared with Compose's"
        )),
        "the card says how it compared them: {texts:?}"
    );
}

#[test]
fn a_run_that_compared_no_pictures_says_nothing_of_them() {
    let texts = texts_of(&index(""));
    assert!(texts.iter().any(|text| text == "Skjár b90ff06e"));
    assert!(
        !texts
            .iter()
            .any(|text| text.starts_with("picture ") || text.contains("Pictures:")),
        "{texts:?}"
    );
}

// Answers every request with one small picture and keeps the addresses asked.
struct PictureServer {
    picture: Vec<u8>,
    asked: Mutex<Vec<String>>,
}

impl PictureServer {
    fn new() -> Self {
        let mut picture = Vec::new();
        image::RgbImage::from_pixel(64, 41, image::Rgb([40, 120, 200]))
            .write_to(&mut Cursor::new(&mut picture), image::ImageFormat::WebP)
            .expect("the picture encodes");
        Self {
            picture,
            asked: Mutex::default(),
        }
    }

    fn asked(&self) -> Vec<String> {
        let mut asked = self.asked.lock().expect("no request panicked").clone();
        asked.sort();
        asked.dedup();
        asked
    }
}

impl HttpClient for PictureServer {
    fn send<'a>(
        &'a self,
        request: &'a HttpRequest,
        _control: HttpControl,
    ) -> HttpFuture<'a, HttpResponse> {
        Box::pin(async move {
            self.asked
                .lock()
                .expect("no request panicked")
                .push(request.url.clone());
            Ok(HttpResponse::new(
                request.url.clone(),
                200,
                Arc::new(BytesBody::new(self.picture.clone())),
            ))
        })
    }
}

fn served(index: &str, server: &Arc<PictureServer>) -> RobotTestRule<TestRenderer> {
    let index = Rc::new(PerfIndex::parse(index).expect("the fixture parses"));
    let client: HttpClientRef = Arc::clone(server) as HttpClientRef;
    create_headless_robot_test(1100, 4000, move || {
        let index = Rc::clone(&index);
        CompositionLocalProvider(
            [local_http_client().provides(Arc::clone(&client))],
            move || {
                PerformanceDashboard(Rc::clone(&index), None, FrameSource::Files(Rc::default()));
            },
        );
    })
}

#[test]
fn a_card_shows_each_window_closest_first_and_a_click_puts_one_beside_the_reference() {
    // An address no earlier run of the test left in the disk cache.
    let folder = format!("pictures/test-{}/gauntlet", std::process::id());
    let pictures = PICTURES.replace(
        "\"frame\": 10,",
        &format!("\"frame\": 10, \"folder\": \"{folder}\","),
    );
    assert_ne!(pictures, PICTURES);
    let server = Arc::new(PictureServer::new());
    let mut robot = served(&index(&pictures), &server);
    let expected: Vec<String> = ["cranpose", "reference", "skjar"]
        .map(|name| {
            format!(
                "https://raw.githubusercontent.com/samoylenkodmitry/Cranpose/perf-data/{folder}/{name}.webp"
            )
        })
        .to_vec();
    robot.wait_until(Duration::from_secs(5), |_| {
        server.asked().len() == expected.len()
    });
    assert_eq!(server.asked(), expected);

    let texts = robot.get_all_text();
    let title = texts
        .iter()
        .position(|text| text == "Pictures against Compose's")
        .unwrap_or_else(|| panic!("the card has the section: {texts:?}"));
    assert_eq!(
        texts[title + 2..title + 9],
        [
            "Compose",
            "the expected picture",
            "Cranpose",
            "1.4% of the tiles differ",
            "Skjár b90ff06e",
            "35.6% of the tiles differ",
            "No picture of Makepad 1.0.0: the app shows no window.",
        ]
    );

    robot.find_by_text("35.6% of the tiles differ").click();
    robot.wait_for_idle();
    let texts = robot.get_all_text();
    assert_eq!(
        texts[title + 4..title + 11],
        [
            "Cranpose",
            "1.4% of the tiles differ",
            "Skjár b90ff06e",
            "35.6% of the tiles differ",
            "Compose",
            "the expected picture",
            "No picture of Makepad 1.0.0: the app shows no window.",
        ],
        "the window opens where it stood, beside the reference: {texts:?}"
    );

    robot.find_by_text("35.6% of the tiles differ").click();
    robot.wait_for_idle();
    let expected = robot
        .get_all_text()
        .iter()
        .filter(|text| *text == "the expected picture")
        .count();
    assert_eq!(expected, 1, "a second click closes it");
}

#[test]
fn a_run_that_published_no_picture_file_asks_for_none() {
    let server = Arc::new(PictureServer::new());
    let mut robot = served(&index(PICTURES), &server);
    robot.wait_for_idle();
    assert!(!robot
        .get_all_text()
        .iter()
        .any(|text| text.starts_with("Pictures against")));
    assert_eq!(server.asked(), Vec::<String>::new());
}
