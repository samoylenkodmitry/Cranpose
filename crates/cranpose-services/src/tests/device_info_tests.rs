use super::*;

#[test]
fn registered_device_info_takes_precedence() {
    clear_platform_device_info();
    struct Fake;
    impl DeviceInfo for Fake {
        fn total_memory_bytes(&self) -> Option<u64> {
            Some(8 * 1024 * 1024 * 1024)
        }
    }
    set_platform_device_info(Rc::new(Fake));
    assert_eq!(device_info().total_memory_bytes(), Some(8 << 30));
    clear_platform_device_info();
}

#[test]
fn a_platform_that_will_not_say_reports_nothing_rather_than_zero() {
    clear_platform_device_info();
    struct Silent;
    impl DeviceInfo for Silent {
        fn total_memory_bytes(&self) -> Option<u64> {
            None
        }
    }
    set_platform_device_info(Rc::new(Silent));

    let info = device_info();
    assert_eq!(info.total_memory_bytes(), None);
    assert_eq!(info.resident_memory_bytes(), None);
    assert_eq!(info.available_memory_bytes(), None);
    assert_eq!(info.process_cpu_time(), None);
    assert!(!info.release_free_memory());
    assert!(!release_free_memory());
    clear_platform_device_info();
}

#[test]
fn a_platform_that_can_answer_is_asked_through_the_free_function() {
    clear_platform_device_info();
    struct Rich;
    impl DeviceInfo for Rich {
        fn total_memory_bytes(&self) -> Option<u64> {
            Some(4 << 30)
        }
        fn resident_memory_bytes(&self) -> Option<u64> {
            Some(256 << 20)
        }
        fn available_memory_bytes(&self) -> Option<u64> {
            Some(512 << 20)
        }
        fn process_cpu_time(&self) -> Option<Duration> {
            Some(Duration::from_millis(1_250))
        }
        fn release_free_memory(&self) -> bool {
            true
        }
    }
    set_platform_device_info(Rc::new(Rich));

    let info = device_info();
    assert_eq!(info.resident_memory_bytes(), Some(256 << 20));
    assert_eq!(info.available_memory_bytes(), Some(512 << 20));
    assert_eq!(info.process_cpu_time(), Some(Duration::from_millis(1_250)));
    assert!(release_free_memory());
    clear_platform_device_info();
}

#[test]
fn the_resident_set_is_the_second_field_of_statm_in_pages() {
    let statm = "123456 2048 512 64 0 1024 0\n";
    assert_eq!(resident_bytes_from_statm(statm, 4096), Some(2048 * 4096));
    assert_eq!(resident_bytes_from_statm(statm, 16384), Some(2048 * 16384));
}

#[test]
fn an_unreadable_statm_line_is_unknown_rather_than_no_memory() {
    for broken in ["", "123456", "123456 notanumber 512", "   "] {
        assert_eq!(
            resident_bytes_from_statm(broken, page_size_bytes()),
            None,
            "{broken:?} should read as unknown"
        );
    }
}

#[test]
fn process_memory_limit_tracks_reported_device_bounds() {
    clear_platform_device_info();
    struct Silent;
    impl DeviceInfo for Silent {
        fn total_memory_bytes(&self) -> Option<u64> {
            None
        }
    }
    set_platform_device_info(Rc::new(Silent));
    assert_eq!(
        device_info().process_memory_limit_bytes(),
        None,
        "unknown device memory yields no process limit"
    );

    struct Bounded;
    impl DeviceInfo for Bounded {
        fn total_memory_bytes(&self) -> Option<u64> {
            Some(4 << 30)
        }
        fn resident_memory_bytes(&self) -> Option<u64> {
            Some(64 << 20)
        }
        fn available_memory_bytes(&self) -> Option<u64> {
            Some(113 << 20)
        }
    }
    set_platform_device_info(Rc::new(Bounded));
    assert_eq!(
        device_info().process_memory_limit_bytes(),
        Some(177 << 20),
        "resident plus available bounds the process below physical RAM"
    );
    clear_platform_device_info();

    #[cfg(any(target_os = "linux", target_os = "android"))]
    assert!(
        device_info().process_memory_limit_bytes().unwrap_or(0) > 0,
        "default linux/android device info reports a positive process memory limit"
    );
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
#[test]
fn cgroup_memory_limit_parser_ignores_unlimited_sentinels() {
    assert_eq!(
        parse_cgroup_memory_limit("max\n"),
        None,
        "cgroup v2 max means unlimited"
    );
    assert_eq!(
        parse_cgroup_memory_limit("0\n"),
        None,
        "zero cgroup limit is treated as unknown"
    );
    assert_eq!(
        parse_cgroup_memory_limit("9223372036854771712\n"),
        None,
        "cgroup v1 sentinel near i64::MAX means unlimited"
    );
    assert_eq!(
        parse_cgroup_memory_limit("134217728\n"),
        Some(134_217_728),
        "finite cgroup byte limit parses verbatim"
    );
}

#[test]
fn nested_cgroup_v2_and_v1_resolve_tightest_ancestor() {
    struct TempDir(std::path::PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    let unique = format!(
        "cranpose-cgroup-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    );
    let root = TempDir(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-output")
            .join(unique),
    );
    let v2 = root.0.join("v2 root");
    let v2_parent = v2.join("user.slice");
    let v2_child = v2_parent.join("app.scope");
    let v1 = root.0.join("v1mem");
    let v1_child = v1.join("batch").join("job");
    std::fs::create_dir_all(&v2_child).expect("create fake cgroup v2 hierarchy");
    std::fs::create_dir_all(&v1_child).expect("create fake cgroup v1 hierarchy");

    std::fs::write(v2.join("memory.max"), "536870912\n").expect("write v2 root limit");
    std::fs::write(v2_parent.join("memory.max"), "134217728\n").expect("write v2 parent limit");
    std::fs::write(v2_child.join("memory.max"), "max\n").expect("write v2 child max");
    std::fs::write(v1.join("memory.limit_in_bytes"), "536870912\n").expect("write v1 root limit");
    std::fs::write(v1_child.join("memory.limit_in_bytes"), "94371840\n")
        .expect("write v1 child limit");

    let escaped_v2 = v2.to_string_lossy().replace(' ', "\\040");
    let escaped_v1 = v1.to_string_lossy().replace(' ', "\\040");
    let mountinfo = format!(
        "29 24 0:26 /container {escaped_v2} rw,nosuid - cgroup2 cgroup2 rw\n\
         30 24 0:27 / {escaped_v1} rw,nosuid - cgroup cgroup rw,memory\n"
    );
    let mounts = cgroup_mounts_from_mountinfo(&mountinfo);

    assert_eq!(
        cgroup_memory_limit_in("0::/container/user.slice/app.scope\n", &mounts),
        Some(134_217_728),
        "unlimited child cgroup must inherit the tighter parent ancestor limit"
    );

    std::fs::write(v2_child.join("memory.max"), "67108864\n").expect("write v2 child limit");
    assert_eq!(
        cgroup_memory_limit_in("0::/container/user.slice/app.scope\n", &mounts),
        Some(67_108_864),
        "tighter child cgroup v2 limit overrides ancestor limit"
    );

    assert_eq!(
        cgroup_memory_limit_in("4:cpu,memory:/batch/job\n", &mounts),
        Some(94_371_840),
        "cgroup v1 memory hierarchy resolves the process child limit"
    );

    std::fs::write(v2_child.join("memory.max"), "max\n").expect("reset v2 child to max");
    assert_eq!(
        cgroup_memory_limit_in(
            "4:memory:/batch/job\n0::/container/user.slice/app.scope\n",
            &mounts
        ),
        Some(94_371_840),
        "hybrid hierarchy selects the tightest limit across v1 and v2"
    );

    assert_eq!(
        cgroup_memory_limit_in("0::/../../outside\n", &mounts),
        None,
        "parent-directory traversal segments must be rejected"
    );
}
