// The Vulkan drivers a process loads on Linux: each case runs in a child
// process of its own, as only a fresh process shows which drivers an
// instance loaded.

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Command,
    };

    const CHILD: &str = "CRANPOSE_VULKAN_DRIVERS_CHILD";
    const LAVAPIPE_LIBRARY: &str = "libvulkan_lvp";

    // What a child's instance found: its adapters' types and whether
    // lavapipe's library is mapped into the process.
    struct Report {
        adapter_types: Vec<String>,
        lavapipe_loaded: bool,
    }

    // Opens a Vulkan instance, lists its adapters and prints what it found.
    // Runs only in a child process started by the cases below.
    #[test]
    fn report_drivers() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(descriptor);
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        let types: Vec<String> = adapters
            .iter()
            .map(|adapter| format!("{:?}", adapter.get_info().device_type))
            .collect();
        let maps = fs::read_to_string("/proc/self/maps").expect("the process's maps");
        println!(
            "REPORT types={} lavapipe={}",
            types.join(","),
            maps.contains(LAVAPIPE_LIBRARY)
        );
    }

    fn child(env: &[(&str, &Path)]) -> Report {
        let mut command = Command::new(std::env::current_exe().expect("the test binary"));
        command
            .args([
                "--exact",
                "linux::report_drivers",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1");
        for (name, value) in env {
            command.env(name, value);
        }
        let output = command.output().expect("the child runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout
            .lines()
            .find_map(|line| line.split_once("REPORT ").map(|(_, report)| report))
            .unwrap_or_else(|| panic!("the child reported nothing: {stdout}"));
        let field = |name: &str| {
            line.split(' ')
                .find_map(|part| part.strip_prefix(name))
                .unwrap_or_default()
        };
        Report {
            adapter_types: field("types=")
                .split(',')
                .filter(|kind| !kind.is_empty())
                .map(str::to_owned)
                .collect(),
            lavapipe_loaded: field("lavapipe=") == "true",
        }
    }

    // The lavapipe manifest the system installed, if any.
    fn lavapipe_manifest() -> Option<PathBuf> {
        ["/usr/share", "/usr/local/share", "/etc"]
            .iter()
            .map(|dir| Path::new(dir).join("vulkan/icd.d/lvp_icd.json"))
            .find(|path| path.exists())
    }

    // A directory of the test's own, removed with it.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("cranpose-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).expect("a scratch directory");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("left {}: {error}", self.0.display());
            }
        }
    }

    // Lavapipe brings LLVM into the process. Where a hardware driver is
    // installed beside it, the instance loads the hardware drivers itself and
    // lavapipe stays out.
    #[test]
    fn a_hardware_driver_keeps_lavapipe_unloaded() {
        if lavapipe_manifest().is_none() {
            eprintln!("skipping: lavapipe is not installed");
            return;
        }
        let report = child(&[]);
        if !report
            .adapter_types
            .iter()
            .any(|kind| kind == "IntegratedGpu" || kind == "DiscreteGpu")
        {
            eprintln!("skipping: no hardware adapter ({:?})", report.adapter_types);
            return;
        }
        assert!(
            !report.lavapipe_loaded,
            "lavapipe loaded beside the hardware adapters {:?}",
            report.adapter_types
        );
    }

    // With lavapipe the only driver, the instance leaves the drivers to the
    // loader and still finds lavapipe's adapter.
    #[test]
    fn lavapipe_alone_still_opens_an_adapter() {
        let Some(manifest) = lavapipe_manifest() else {
            eprintln!("skipping: lavapipe is not installed");
            return;
        };
        let data = Scratch::new("lavapipe-only");
        let drivers = data.0.join("vulkan/icd.d");
        fs::create_dir_all(&drivers).expect("a driver directory");
        fs::copy(&manifest, drivers.join("lvp_icd.json")).expect("lavapipe's manifest");
        let empty = Scratch::new("no-drivers");
        let report = child(&[
            ("XDG_DATA_DIRS", &data.0),
            ("XDG_DATA_HOME", &empty.0),
            ("XDG_CONFIG_DIRS", &empty.0),
            ("XDG_CONFIG_HOME", &empty.0),
        ]);
        assert_eq!(report.adapter_types, ["Cpu"], "lavapipe's adapter alone");
        assert!(report.lavapipe_loaded, "lavapipe drew the adapter");
    }

    // A driver selection in the environment is the user's: the instance
    // leaves it to the loader.
    #[test]
    fn a_driver_selection_in_the_environment_is_kept() {
        let Some(manifest) = lavapipe_manifest() else {
            eprintln!("skipping: lavapipe is not installed");
            return;
        };
        let report = child(&[("VK_DRIVER_FILES", &manifest)]);
        assert_eq!(report.adapter_types, ["Cpu"], "the selected driver alone");
        assert!(report.lavapipe_loaded, "the selected lavapipe loaded");
    }
}
