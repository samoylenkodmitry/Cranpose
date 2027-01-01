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

    const LAVAPIPE_LIBRARY: &str = "libvulkan_lvp";
    // The auxiliary vector entry that says the process gained privileges at
    // its start, from a set-user ID or file capabilities.
    const AT_SECURE: u64 = 23;

    // What a child's instance found: its adapters' types, the libraries
    // mapped into the process and whether it started with gained privileges.
    struct Report {
        adapter_types: Vec<String>,
        libraries: Vec<String>,
        secure: bool,
    }

    impl Report {
        fn lavapipe_loaded(&self) -> bool {
            self.libraries
                .iter()
                .any(|library| library.contains(LAVAPIPE_LIBRARY))
        }

        fn loaded(&self, library: &Path) -> bool {
            self.libraries
                .iter()
                .any(|mapped| Path::new(mapped) == library)
        }
    }

    fn vulkan_instance() -> wgpu::Instance {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::VULKAN;
        wgpu::Instance::new(descriptor)
    }

    fn adapter_types(instance: &wgpu::Instance) -> Vec<String> {
        pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN))
            .iter()
            .map(|adapter| format!("{:?}", adapter.get_info().device_type))
            .collect()
    }

    // Opens a Vulkan instance, lists its adapters and prints what it found.
    #[test]
    #[ignore = "runs in a child process of each case below"]
    fn report_drivers() {
        #[expect(
            clippy::disallowed_methods,
            reason = "the parent test passes the child a private driver directory"
        )]
        if let Some(home) = std::env::var_os("CRANPOSE_TEST_CONCURRENT_VULKAN") {
            open_together(&Path::new(&home).join("vulkan"));
        }
        let instance = vulkan_instance();
        let types = adapter_types(&instance);
        let maps = fs::read_to_string("/proc/self/maps").expect("the process's maps");
        let mut libraries: Vec<&str> = maps
            .lines()
            .filter_map(|line| line.split_whitespace().nth(5))
            .filter(|path| path.contains(".so"))
            .collect();
        libraries.dedup();
        let auxv = fs::read("/proc/self/auxv").expect("the process's auxiliary vector");
        let secure = auxv.as_chunks::<16>().0.iter().any(|entry| {
            let (key, value) = entry.split_at(8);
            u64::from_ne_bytes(key.try_into().expect("8 bytes")) == AT_SECURE
                && u64::from_ne_bytes(value.try_into().expect("8 bytes")) != 0
        });
        println!(
            "REPORT types={} libraries={} secure={secure}",
            types.join(","),
            libraries.join(","),
        );
    }

    // The test binary's arguments that run `report_drivers` alone.
    const REPORT_ARGS: [&str; 5] = [
        "--ignored",
        "--exact",
        "linux::report_drivers",
        "--nocapture",
        "--test-threads=1",
    ];

    fn test_binary() -> PathBuf {
        std::env::current_exe().expect("the test binary")
    }

    fn child(env: &[(&str, &Path)]) -> Report {
        let mut command = Command::new(test_binary());
        command.args(REPORT_ARGS);
        run(command, env).expect("the child reports")
    }

    // What `command` with `env` reported, or why it reported nothing.
    fn run(mut command: Command, env: &[(&str, &Path)]) -> Result<Report, String> {
        for (name, value) in env {
            command.env(name, value);
        }
        let output = command.output().map_err(|error| error.to_string())?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout
            .lines()
            .find_map(|line| line.split_once("REPORT ").map(|(_, report)| report))
            .ok_or_else(|| {
                format!(
                    "the child reported nothing: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                )
            })?;
        let field = |name: &str| {
            line.split(' ')
                .find_map(|part| part.strip_prefix(name))
                .unwrap_or_default()
        };
        let list = |name: &str| {
            field(name)
                .split(',')
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect()
        };
        Ok(Report {
            adapter_types: list("types="),
            libraries: list("libraries="),
            secure: field("secure=") == "true",
        })
    }

    // The lavapipe manifest the system installed, if any.
    fn lavapipe_manifest() -> Option<PathBuf> {
        ["/usr/share", "/usr/local/share", "/etc"]
            .iter()
            .map(|dir| Path::new(dir).join("vulkan/icd.d/lvp_icd.json"))
            .find(|path| path.exists())
    }

    // A directory of the test's own in `parent`, removed with it; by
    // default under the workspace's target/test-output, off tmpfs.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            Self::in_dir(
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/test-output"),
                name,
            )
        }

        fn in_dir(parent: &Path, name: &str) -> Self {
            let dir = parent.join(format!("cranpose-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).expect("a scratch directory");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            // A directory left behind takes only a little disk space.
            drop(fs::remove_dir_all(&self.0));
        }
    }

    // Whether the instances of this host load the hardware drivers directly
    // and leave lavapipe out.
    fn loads_directly() -> bool {
        lavapipe_manifest().is_some() && !child(&[]).lavapipe_loaded()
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
        if fs::read_dir("/usr/local/etc/vulkan/icd.d")
            .is_ok_and(|mut entries| entries.next().is_some())
        {
            eprintln!("skipping: the manifests in /usr/local/etc leave the drivers to the loader");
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
            !report.lavapipe_loaded(),
            "lavapipe loaded beside the hardware adapters {:?}",
            report.adapter_types
        );
    }

    #[test]
    fn concurrent_instances_keep_their_drivers_until_explicit_fallback() {
        let Some(manifest) = lavapipe_manifest().filter(|_| loads_directly()) else {
            eprintln!("skipping: no direct drivers beside lavapipe");
            return;
        };
        let data = lavapipe_only("concurrent-drivers", &manifest);
        let hardware = Scratch::new("hardware-drivers");
        let report = child(&[
            ("XDG_DATA_DIRS", &data.0),
            ("XDG_DATA_HOME", &hardware.0),
            ("XDG_CONFIG_DIRS", &hardware.0),
            ("XDG_CONFIG_HOME", &hardware.0),
            ("CRANPOSE_TEST_CONCURRENT_VULKAN", &hardware.0),
        ]);
        assert_eq!(report.adapter_types, ["Cpu"], "the loader finds lavapipe");
        assert!(report.lavapipe_loaded(), "the loader mapped lavapipe");
    }

    fn open_together(link: &Path) {
        use std::{os::unix::fs::symlink, sync::Barrier, thread};

        // Only this child sees the hardware manifests disappear between opens.
        symlink("/usr/share/vulkan", link).expect("the system driver directory");
        let start = Barrier::new(2);
        let open = || {
            start.wait();
            vulkan_instance()
        };
        let (first, second) = thread::scope(|scope| {
            let other = scope.spawn(open);
            (open(), other.join().expect("the concurrent instance"))
        });
        let expected = adapter_types(&first);
        assert_eq!(adapter_types(&second), expected, "concurrent opens agree");
        drop((first, second));
        fs::remove_file(link).expect("unlink the private driver directory");
        assert_eq!(
            adapter_types(&vulkan_instance()),
            expected,
            "the third instance keeps the original drivers"
        );
        assert!(
            wgpu::hal::vulkan::load_drivers_through_loader(),
            "the process loaded its hardware drivers directly"
        );
    }

    fn lavapipe_only(name: &str, manifest: &Path) -> Scratch {
        let data = Scratch::new(name);
        let drivers = data.0.join("vulkan/icd.d");
        fs::create_dir_all(&drivers).expect("a driver directory");
        fs::copy(manifest, drivers.join("lvp_icd.json")).expect("lavapipe's manifest");
        data
    }

    // With lavapipe the only driver, the instance leaves the drivers to the
    // loader and still finds lavapipe's adapter.
    #[test]
    fn lavapipe_alone_still_opens_an_adapter() {
        let Some(manifest) = lavapipe_manifest() else {
            eprintln!("skipping: lavapipe is not installed");
            return;
        };
        let data = lavapipe_only("lavapipe-only", &manifest);
        let empty = Scratch::new("no-drivers");
        let report = child(&[
            ("XDG_DATA_DIRS", &data.0),
            ("XDG_DATA_HOME", &empty.0),
            ("XDG_CONFIG_DIRS", &empty.0),
            ("XDG_CONFIG_HOME", &empty.0),
        ]);
        assert_eq!(report.adapter_types, ["Cpu"], "lavapipe's adapter alone");
        assert!(report.lavapipe_loaded(), "lavapipe drew the adapter");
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
        assert!(report.lavapipe_loaded(), "the selected lavapipe loaded");
    }

    // A process that gains privileges at its start, here from file
    // capabilities, finds its drivers as the loader does then: without the
    // user's directories. A driver that a manifest there names stays
    // unloaded. The capabilities come from a user namespace, where the test
    // copies its binary beside itself, out of a `nosuid` temporary directory.
    #[test]
    fn a_privileged_process_loads_no_driver_from_the_user_directories() {
        let Some(manifest) = lavapipe_manifest().filter(|_| loads_directly()) else {
            eprintln!("skipping: the instances here leave the drivers to the loader");
            return;
        };
        let lavapipe = library_named_by(&manifest);
        let data = Scratch::new("user-drivers");
        let drivers = data.0.join("vulkan/icd.d");
        fs::create_dir_all(&drivers).expect("a driver directory");
        // A copy of lavapipe under a name that reads as a hardware driver,
        // which finds a device wherever it loads.
        let copy = data.0.join("libuser_driver.so");
        fs::copy(&lavapipe, &copy).expect("a copy of lavapipe");
        fs::write(
            drivers.join("user_driver.json"),
            format!(
                r#"{{"file_format_version": "1.0.0", "ICD": {{"library_path": "{}", "api_version": "1.3.0"}}}}"#,
                copy.display()
            ),
        )
        .expect("the user's manifest");
        let binary = test_binary();
        let beside = Scratch::in_dir(binary.parent().expect("the binary's directory"), "secure");
        let privileged = beside.0.join("vulkan_drivers");
        let mut command = Command::new("unshare");
        command
            .args(["--map-auto", "--map-root-user", "sh", "-c"])
            .arg(
                r#"cp "$0" "$1" && setcap cap_net_bind_service+ep "$1" && exec setpriv --reuid=1 --regid=1 --clear-groups "$@""#,
            )
            .arg(&binary)
            .arg(&privileged)
            .args(REPORT_ARGS);
        if !namespace_opens(&["--map-auto", "--map-root-user"]) {
            eprintln!("skipping: no user namespace with more than one user");
            return;
        }
        let report = run(command, &[("XDG_DATA_HOME", &data.0)]).expect("the child reports");
        if !report.secure {
            eprintln!("skipping: the file capabilities left the process unprivileged");
            return;
        }
        assert!(
            !report.loaded(&copy),
            "the driver in the user's directories loaded: {:?}",
            report.libraries
        );
    }

    // A loader built with the default `SYSCONFDIR` also reads the manifests
    // in /usr/local/etc, those of distributions do not. A manifest there
    // leaves the drivers to the loader, which knows which of them it reads.
    // A mount namespace puts the manifest there.
    #[test]
    fn a_manifest_in_the_default_sysconfdir_leaves_the_drivers_to_the_loader() {
        let sysconfdir = Path::new("/usr/local/etc");
        let Some(manifest) =
            lavapipe_manifest().filter(|_| loads_directly() && sysconfdir.is_dir())
        else {
            eprintln!("skipping: the instances here leave the drivers to the loader");
            return;
        };
        let etc = Scratch::new("sysconfdir");
        let drivers = etc.0.join("vulkan/icd.d");
        fs::create_dir_all(&drivers).expect("a driver directory");
        fs::copy(&manifest, drivers.join("lvp_icd.json")).expect("lavapipe's manifest");
        let mut command = Command::new("unshare");
        command
            .args(["--map-root-user", "--mount", "sh", "-c"])
            .arg(r#"mount --bind "$0" "$1" && shift && exec "$@""#)
            .arg(&etc.0)
            .arg(sysconfdir)
            .arg(test_binary())
            .args(REPORT_ARGS);
        if !namespace_opens(&["--map-root-user", "--mount"]) {
            eprintln!("skipping: no user and mount namespace");
            return;
        }
        let report = run(command, &[]).expect("the child reports");
        assert!(
            report.lavapipe_loaded(),
            "the instance loaded its drivers itself past a manifest in {}",
            sysconfdir.display()
        );
    }

    // Whether `unshare` with `options` runs a command here.
    fn namespace_opens(options: &[&str]) -> bool {
        Command::new("unshare")
            .args(options)
            .arg("true")
            .status()
            .is_ok_and(|status| status.success())
    }

    // The library a driver manifest names, which the dynamic linker finds
    // when the manifest gives a bare file name.
    fn library_named_by(manifest: &Path) -> PathBuf {
        let text = fs::read_to_string(manifest).expect("the manifest");
        let named = text
            .split("\"library_path\"")
            .nth(1)
            .and_then(|rest| rest.split('"').nth(1))
            .expect("the manifest names a library");
        let library = Path::new(named);
        if library.is_absolute() {
            return library.to_owned();
        }
        [
            "/usr/lib",
            "/usr/lib64",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib/aarch64-linux-gnu",
        ]
        .iter()
        .map(|dir| Path::new(dir).join(library))
        .find(|path| path.exists())
        .expect("the library the manifest names")
    }
}
