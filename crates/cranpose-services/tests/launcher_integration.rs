use std::{cell::RefCell, rc::Rc};

use cranpose_core::{Composition, MemoryApplier, location_key};
use cranpose_services::{
    BytesContent, ContentFolderRef, ContentHandle, FilePicker, FilePickerError, FilePickerOptions,
    LauncherResult, PickerFuture, RecoveredPick, clear_launcher_state, clear_platform_file_picker,
    set_platform_file_picker,
};

#[derive(Default)]
struct RecreatingPicker {
    destination: Option<std::path::PathBuf>,
    recovered: RefCell<Vec<RecoveredPick>>,
    launches: std::cell::Cell<usize>,
}

impl FilePicker for RecreatingPicker {
    fn pick_file(
        &self,
        _options: FilePickerOptions,
    ) -> PickerFuture<Result<Option<ContentHandle>, FilePickerError>> {
        self.launches.set(self.launches.get() + 1);
        Box::pin(std::future::pending())
    }

    fn pick_folder(
        &self,
        _options: FilePickerOptions,
    ) -> PickerFuture<Result<Option<ContentFolderRef>, FilePickerError>> {
        Box::pin(async { Ok(None) })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_document(
        &self,
        _request: cranpose_services::SaveDocumentRequest,
    ) -> PickerFuture<Result<Option<cranpose_services::ContentSinkRef>, FilePickerError>> {
        let path = self.destination.clone();
        Box::pin(async move {
            let Some(path) = path else { return Ok(None) };
            Ok(Some(cranpose_services::FileSink::create(path)?.handle()))
        })
    }

    fn take_recovered_pick(&self) -> Option<RecoveredPick> {
        self.recovered.borrow_mut().pop()
    }
}

struct InstantPicker {
    name: &'static str,
}

impl FilePicker for InstantPicker {
    fn pick_file(
        &self,
        _options: FilePickerOptions,
    ) -> PickerFuture<Result<Option<ContentHandle>, FilePickerError>> {
        let name = self.name;
        Box::pin(async move { Ok(Some(BytesContent::named(name, b"picked".to_vec()).handle())) })
    }

    fn pick_folder(
        &self,
        _options: FilePickerOptions,
    ) -> PickerFuture<Result<Option<ContentFolderRef>, FilePickerError>> {
        Box::pin(async { Ok(None) })
    }
}

fn render(build: impl FnMut()) -> Composition<MemoryApplier> {
    let mut composition = Composition::new(MemoryApplier::new());
    composition
        .render(location_key(file!(), line!(), column!()), build)
        .expect("the composition renders");
    composition
}

#[test]
fn a_recovered_pick_reaches_the_launcher_that_asked_for_it() {
    clear_platform_file_picker();
    clear_launcher_state();

    let picker = Rc::new(RecreatingPicker::default());
    set_platform_file_picker(Rc::<RecreatingPicker>::clone(&picker));

    {
        let launched = Rc::new(std::cell::Cell::new(false));
        let launched_in_build = Rc::clone(&launched);
        let composition = render(move || {
            let launcher = cranpose_services::rememberOpenFileLauncher(
                "test.open-file",
                |_: LauncherResult<Option<ContentHandle>>| {
                    panic!("the first composition never receives a result");
                },
            );
            if !launched_in_build.replace(true) {
                launcher.launch(FilePickerOptions::default());
            }
        });
        drop(composition);
    }
    assert_eq!(picker.launches.get(), 1);

    picker.recovered.borrow_mut().push(RecoveredPick::File(
        BytesContent::named("recovered.txt", b"recovered".to_vec()).handle(),
    ));

    let delivered: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&delivered);
    let _composition = render(move || {
        let seen = Rc::clone(&seen);
        cranpose_services::rememberOpenFileLauncher("test.open-file", move |picked| {
            if let Ok(Some(content)) = picked {
                *seen.borrow_mut() = Some(content.metadata().name);
            }
        });
    });

    assert_eq!(delivered.borrow().as_deref(), Some("recovered.txt"));
    clear_platform_file_picker();
    clear_launcher_state();
}

#[test]
fn a_recovered_pick_is_delivered_once() {
    clear_platform_file_picker();
    clear_launcher_state();

    let picker = Rc::new(RecreatingPicker::default());
    set_platform_file_picker(Rc::<RecreatingPicker>::clone(&picker));

    {
        let launched = Rc::new(std::cell::Cell::new(false));
        let launched_in_build = Rc::clone(&launched);
        drop(render(move || {
            let launcher = cranpose_services::rememberOpenFileLauncher(
                "test.once",
                |_: LauncherResult<Option<ContentHandle>>| {},
            );
            if !launched_in_build.replace(true) {
                launcher.launch(FilePickerOptions::default());
            }
        }));
    }
    picker.recovered.borrow_mut().push(RecoveredPick::File(
        BytesContent::named("once.txt", b"once".to_vec()).handle(),
    ));

    let deliveries = Rc::new(std::cell::Cell::new(0usize));
    let counted = Rc::clone(&deliveries);
    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    let build = move || {
        let counted = Rc::clone(&counted);
        cranpose_services::rememberOpenFileLauncher("test.once", move |picked| {
            if matches!(picked, Ok(Some(_))) {
                counted.set(counted.get() + 1);
            }
        });
    };
    composition
        .render(key, build.clone())
        .expect("first render");
    composition
        .render(key, build)
        .expect("a recomposition does not replay the result");
    assert_eq!(deliveries.get(), 1);

    clear_platform_file_picker();
    clear_launcher_state();
}

#[test]
fn an_ordinary_pick_resolves_through_the_callback() {
    clear_platform_file_picker();
    clear_launcher_state();
    set_platform_file_picker(Rc::new(InstantPicker { name: "live.txt" }));

    let delivered: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&delivered);
    let launched = Rc::new(std::cell::Cell::new(false));
    let mut composition = Composition::new(MemoryApplier::new());
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            let seen = Rc::clone(&seen);
            let launcher =
                cranpose_services::rememberOpenFileLauncher("test.live", move |picked| {
                    if let Ok(Some(content)) = picked {
                        *seen.borrow_mut() = Some(content.metadata().name);
                    }
                });
            if !launched.replace(true) {
                launcher.launch(FilePickerOptions::default());
            }
        })
        .expect("the composition renders");
    composition.runtime_handle().drain_ui();

    assert_eq!(delivered.borrow().as_deref(), Some("live.txt"));
    clear_platform_file_picker();
    clear_launcher_state();
}

#[test]
fn a_launcher_reports_a_chooser_that_is_still_in_front() {
    clear_platform_file_picker();
    clear_launcher_state();
    let picker = Rc::new(RecreatingPicker::default());
    set_platform_file_picker(Rc::<RecreatingPicker>::clone(&picker));

    let state: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let launched = Rc::new(std::cell::Cell::new(false));
    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    let seen = Rc::clone(&state);
    let mut render = move || {
        let launcher = cranpose_services::rememberOpenFileLauncher("test.inflight", |_| {});
        seen.borrow_mut().push(launcher.is_in_flight());
        if !launched.replace(true) {
            launcher.launch(FilePickerOptions::default());
            launcher.launch(FilePickerOptions::default());
            seen.borrow_mut().push(launcher.is_in_flight());
        }
    };
    composition.render(key, &mut render).expect("first render");
    composition.runtime_handle().drain_ui();

    assert_eq!(
        *state.borrow(),
        vec![false, true],
        "a launcher is idle until it presents a chooser, and busy while one is up"
    );
    assert_eq!(
        picker.launches.get(),
        1,
        "a launcher with a chooser already in front must not present a second"
    );

    clear_platform_file_picker();
    clear_launcher_state();
}

#[test]
fn a_launcher_is_idle_again_once_the_chooser_resolves() {
    clear_platform_file_picker();
    clear_launcher_state();
    set_platform_file_picker(Rc::new(InstantPicker { name: "done.txt" }));

    let after: Rc<std::cell::Cell<bool>> = Rc::new(std::cell::Cell::new(true));
    let launched = Rc::new(std::cell::Cell::new(false));
    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    let seen = Rc::clone(&after);
    let mut render = move || {
        let launcher = cranpose_services::rememberOpenFileLauncher("test.settled", |_| {});
        if !launched.replace(true) {
            launcher.launch(FilePickerOptions::default());
        }
        seen.set(launcher.is_in_flight());
    };
    composition.render(key, &mut render).expect("first render");
    composition.runtime_handle().drain_ui();
    composition.render(key, &mut render).expect("second render");

    assert!(
        !after.get(),
        "a launcher whose chooser has resolved must report itself idle"
    );
    clear_platform_file_picker();
    clear_launcher_state();
}

thread_local! {
    static HELD: RefCell<Option<Composition<MemoryApplier>>> = const { RefCell::new(None) };
}

#[test]
fn a_launcher_held_in_a_thread_local_touched_first_drops_at_thread_exit() {
    std::thread::spawn(|| {
        HELD.with(|held| assert!(held.borrow().is_none()));
        let composition = render(|| {
            cranpose_services::rememberOpenFileLauncher(
                "test.thread-exit",
                |_: LauncherResult<Option<ContentHandle>>| {},
            );
            cranpose_core::DisposableEffect((), |scope| {
                scope.on_dispose(|| {
                    clear_platform_file_picker();
                    clear_launcher_state();
                })
            });
        });
        HELD.with(|held| *held.borrow_mut() = Some(composition));
    })
    .join()
    .expect("thread exit drops the held launcher without a panic");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn file_export_checks_access_after_destination_selection() {
    use cranpose_services::SaveDocumentRequest;
    let dir = tempfile::tempdir().expect("export directory");
    let source = dir.path().join("source");
    let target = dir.path().join("target");
    std::fs::write(&source, b"attachment").expect("source file");
    std::fs::write(&target, b"existing").expect("destination file");
    let picker = RecreatingPicker {
        destination: Some(target.clone()),
        ..Default::default()
    };
    let request = || SaveDocumentRequest::new("target", "application/octet-stream");
    let allowed = Rc::new(std::cell::Cell::new(true));
    let check = || {
        let current = Rc::clone(&allowed);
        cranpose_services::ExportCheck::new(move || current.get())
    };
    let saving = picker.export_file_if(source.clone(), request(), check());
    allowed.set(false);
    assert_eq!(pollster::block_on(saving), Ok(false));
    assert_eq!(std::fs::read(&target).expect("untouched file"), b"existing");

    let saving = picker.export_file_if(source, request(), check());
    allowed.set(true);
    assert_eq!(pollster::block_on(saving), Ok(true));
    assert_eq!(std::fs::read(target).expect("saved file"), b"attachment");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cancelling_the_export_chooser_does_not_consume_permission() {
    use cranpose_services::{SaveDocumentRequest, rememberExportFileLauncher};

    clear_platform_file_picker();
    clear_launcher_state();
    set_platform_file_picker(Rc::new(RecreatingPicker::default()));
    let delivered = Rc::new(std::cell::Cell::new(None));
    let seen = Rc::clone(&delivered);
    let composition = render(move || {
        let result = Rc::clone(&seen);
        let launcher = rememberExportFileLauncher("test.cancel_export", move |response| {
            result.set(Some(response.expect("cancelled export")));
        });
        launcher.launch_if(
            "unopened".into(),
            SaveDocumentRequest::new("attachment", "application/octet-stream"),
            || panic!("cancelling the chooser must not ask for permission"),
        );
    });
    composition.runtime_handle().drain_ui();
    assert_eq!(delivered.get(), Some(false));
    clear_platform_file_picker();
    clear_launcher_state();
}
