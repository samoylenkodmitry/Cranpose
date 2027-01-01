// Linux PRIMARY selection stays closed at shell creation and opens lazily on
// first use, keeping X11 selection ownership alive across middle-click pastes.

use cranpose_app_shell::AppShell;
use cranpose_core::{NodeId, location_key};
use cranpose_render_common::{Renderer, graph_scene::Scene};
use cranpose_ui_graphics::Size;

struct HitRenderer {
    scene: Scene,
}

impl Renderer for HitRenderer {
    type Scene = Scene;
    type Error = std::convert::Infallible;

    fn scene(&self) -> &Self::Scene {
        &self.scene
    }

    fn scene_mut(&mut self) -> &mut Self::Scene {
        &mut self.scene
    }

    fn rebuild_scene_from_applier(
        &mut self,
        applier: &mut cranpose_core::MemoryApplier,
        root: NodeId,
        _viewport: Size,
    ) -> Result<(), Self::Error> {
        self.scene.rebuild_from_applier(applier, root);
        Ok(())
    }
}

fn renderer() -> HitRenderer {
    HitRenderer {
        scene: Scene::new(),
    }
}

#[cfg(all(
    feature = "clipboard-native",
    target_os = "linux",
    not(target_arch = "wasm32")
))]
mod linux_primary {
    use std::{cell::RefCell, fs, process::Command, rc::Rc};

    use cranpose_core::remember;
    use cranpose_ui::{BasicTextField, Modifier, Size, TextFieldState, TextStyle};

    use super::*;

    const CHILD_ENV: &str = "TEST_PRIMARY_SELECTION_CHILD";
    const SAMPLE: &str = "cranpose-lazy-primary-selection";

    fn thread_count() -> usize {
        fs::read_dir("/proc/self/task")
            .expect("read /proc/self/task")
            .count()
    }

    fn run_child() {
        let before = thread_count();
        let mut owner = AppShell::new(renderer(), location_key(file!(), line!(), column!()), || {});
        owner.update();
        owner.sync_selection_to_primary();
        let after_create = thread_count();
        assert_eq!(
            after_create, before,
            "AppShell creation must not eagerly open the Linux PRIMARY clipboard"
        );

        #[expect(
            clippy::disallowed_methods,
            reason = "test checks whether an X11 display is available before testing X11 selection ownership"
        )]
        let has_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        if !has_display {
            return;
        }

        owner.set_primary_selection(SAMPLE);
        let after_first_use = thread_count();
        assert!(
            after_first_use > before,
            "first PRIMARY selection write must lazily start the X11 selection owner"
        );

        let captured: Rc<RefCell<Option<TextFieldState>>> = Rc::new(RefCell::new(None));
        let sink = Rc::clone(&captured);
        let mut target = AppShell::new(
            renderer(),
            location_key(file!(), line!(), column!()),
            move || {
                let state = remember(|| TextFieldState::new("")).with(|state| *state);
                *sink.borrow_mut() = Some(state);
                BasicTextField(
                    state,
                    Modifier::empty().size(Size::new(200.0, 40.0)),
                    TextStyle::default(),
                );
            },
        );
        target.update();
        target.set_cursor(20.0, 20.0);
        target.pointer_pressed();
        target.pointer_released();
        target.update();

        // While `owner` stays alive, another shell reads the persisted X11
        // PRIMARY selection and pastes it (the exact middle-click paste path).
        let pasted = target
            .get_primary_selection()
            .expect("first shell keeps owning X11 PRIMARY selection");
        assert_eq!(
            pasted, SAMPLE,
            "second shell should paste the PRIMARY selection owned by the first shell"
        );
        assert!(target.on_paste(&pasted), "focused text field takes paste");
        target.update();

        let text = captured.borrow().expect("text field composed").text();
        assert_eq!(
            text, SAMPLE,
            "focused text field should contain the pasted PRIMARY selection"
        );
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "subprocess test harness dispatches child process via test-private env marker"
    )]
    fn primary_selection_is_lazy_and_persists_x11_ownership_for_middle_click_paste() {
        if std::env::var_os(CHILD_ENV).is_some() {
            run_child();
            return;
        }
        let output = Command::new(std::env::current_exe().expect("test binary"))
            .arg("--exact")
            .arg("linux_primary::primary_selection_is_lazy_and_persists_x11_ownership_for_middle_click_paste")
            .arg("--nocapture")
            .env(CHILD_ENV, "1")
            .output()
            .expect("spawn isolated primary selection child");
        assert!(
            output.status.success(),
            "primary selection child failed ({}):\nstdout:\n{}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

#[cfg(not(all(
    feature = "clipboard-native",
    target_os = "linux",
    not(target_arch = "wasm32")
)))]
#[test]
fn primary_selection_is_a_no_op_without_linux_native_clipboard() {
    let mut shell = AppShell::new(renderer(), location_key(file!(), line!(), column!()), || {});
    shell.set_primary_selection("ignored");
    assert_eq!(shell.get_primary_selection(), None);
}
