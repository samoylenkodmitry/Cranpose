use cranpose_services::clear_platform_device_info;

use super::*;

struct Inner {
    total: Option<u64>,
}

impl DeviceInfo for Inner {
    fn total_memory_bytes(&self) -> Option<u64> {
        self.total
    }
}

fn wrapping(total: Option<u64>) -> ProcessDeviceInfo {
    ProcessDeviceInfo {
        inner: Rc::new(Inner { total }),
    }
}

#[test]
fn the_wrapped_device_info_still_answers_what_it_knew() {
    assert_eq!(wrapping(Some(6 << 30)).total_memory_bytes(), Some(6 << 30));
    assert_eq!(wrapping(None).total_memory_bytes(), total_memory_bytes());
    #[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
    assert!(
        wrapping(None)
            .total_memory_bytes()
            .is_some_and(|bytes| bytes > 0),
        "darwin reports physical memory when the inner provider omits it"
    );
}

#[test]
fn installing_wraps_whatever_was_registered_rather_than_replacing_it() {
    clear_platform_device_info();
    set_platform_device_info(Rc::new(Inner {
        total: Some(3 << 30),
    }));

    install();

    let info = device_info();
    assert_eq!(
        info.total_memory_bytes(),
        Some(3 << 30),
        "the platform's own answer must survive the wrap"
    );
    assert!(
        info.process_cpu_time().is_some(),
        "unix reports processor time"
    );
    clear_platform_device_info();
}

#[test]
fn processor_time_only_goes_forwards() {
    let info = wrapping(None);
    let first = info
        .process_cpu_time()
        .expect("unix reports processor time");

    let mut sum = 0u64;
    for value in 0..2_000_000u64 {
        sum = sum.wrapping_add(value * value);
    }
    assert_ne!(sum, u64::MAX);

    let second = info
        .process_cpu_time()
        .expect("unix reports processor time");
    assert!(
        second >= first,
        "processor time went backwards: {first:?} then {second:?}"
    );
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn the_resident_set_is_a_whole_number_of_pages() {
    let resident = wrapping(None)
        .resident_memory_bytes()
        .expect("linux reports a resident set");
    assert!(
        resident > 0 && resident.is_multiple_of(page_size_bytes()),
        "a resident set of {resident} bytes is not a whole number of pages"
    );
}

#[test]
fn releasing_free_memory_reports_whether_the_platform_has_the_call() {
    let info = wrapping(None);
    let has_the_call = !cfg!(target_os = "linux") || cfg!(target_env = "gnu");
    assert_eq!(info.release_free_memory(), has_the_call);
    assert_eq!(info.release_free_memory(), has_the_call);
}

// The last block stands behind the free ones, so the allocator keeps them.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn releasing_free_memory_lowers_what_the_process_holds() {
    const FREED: usize = 32 << 20;
    let info = wrapping(None);
    let mut blocks: Vec<Box<[u8; 1024]>> = (0..FREED / 1024).map(|_| Box::new([1; 1024])).collect();
    let last = blocks.pop();
    drop(blocks);
    let resident = || info.resident_memory_bytes().expect("a resident set");
    let before = resident();
    assert!(info.release_free_memory());
    let after = resident();
    assert!(
        after + FREED as u64 / 2 < before,
        "the process held {before} bytes and holds {after}"
    );
    drop(last);
}

#[test]
fn process_memory_limit_respects_tighter_wrapped_limit() {
    let cap = 128 << 20;
    let limit = wrapping(Some(cap))
        .process_memory_limit_bytes()
        .expect("wrapped memory cap produces a process limit");
    assert!(
        limit > 0 && limit <= cap,
        "process memory limit {limit} must stay within wrapped cap {cap}"
    );
}

#[test]
fn darwin_unset_remaining_bytes_yields_no_cap() {
    let footprint = 64 << 20;
    assert_eq!(
        darwin_limit_from_remaining(footprint, 0),
        None,
        "zero remaining bytes signals an unset XNU memory limit"
    );
    assert_eq!(
        darwin_limit_from_remaining(footprint, -4096),
        None,
        "negative remaining bytes must not clamp the limit to footprint"
    );
    assert_eq!(
        darwin_limit_from_remaining(footprint, 113 << 20),
        Some(177 << 20),
        "positive remaining bytes adds cleanly to footprint"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_unset_process_limit_matches_physical_memory() {
    clear_platform_device_info();
    install();
    let info = device_info();
    let total = info
        .total_memory_bytes()
        .expect("macos reports total physical memory");
    let limit = info
        .process_memory_limit_bytes()
        .expect("macos reports a process memory limit");
    clear_platform_device_info();
    assert_eq!(
        limit, total,
        "an uncapped macOS process must fall back to physical memory instead of footprint"
    );
    assert!(
        limit >= 256 << 20,
        "macOS fallback limit {limit} must not clamp desktop caches below 256 MiB"
    );
}
