//! What the device has, and what this process is using of it.
//!
//! Applications ask two different questions here. *How much memory does this
//! device have* sizes a decision made once — whether a large model fits at all.
//! *How much is this process holding, and how much may it still have* is asked
//! while work is running, because the answer moves and because the platform
//! kills a process that gets it wrong.
//!
//! Every reading is optional. A platform that will not say reports `None`
//! rather than a zero an application would divide by, and
//! [`release_free_memory`] reports whether the platform has such a call at all
//! instead of quietly doing nothing.
//!
//! The default reads what can be read without leaving safe Rust:
//! `/proc/meminfo` and `/proc/self/statm` on Linux and Android. The platform
//! backends install richer implementations through
//! [`set_platform_device_info`].

use std::{rc::Rc, time::Duration};

/// Provides device and process information.
pub trait DeviceInfo {
    /// Total physical memory in bytes, or `None` if unknown.
    fn total_memory_bytes(&self) -> Option<u64>;

    /// Memory this process currently holds resident, or `None` where the
    /// platform will not say.
    fn resident_memory_bytes(&self) -> Option<u64> {
        None
    }

    /// Memory this process may still allocate before the platform stops it.
    ///
    /// Not the same as free system memory: a device with gigabytes free may
    /// still refuse this process another hundred megabytes, and it is the
    /// second number that decides whether the next allocation is the one that
    /// gets the application killed.
    fn available_memory_bytes(&self) -> Option<u64> {
        None
    }

    /// Hard memory limit of this process in bytes, or `None` if unknown.
    ///
    /// Differs from [`Self::total_memory_bytes`] whenever the platform caps
    /// this process below physical RAM (such as an iOS app extension or a
    /// cgroup container or a Windows job object).
    fn process_memory_limit_bytes(&self) -> Option<u64> {
        match (self.resident_memory_bytes(), self.available_memory_bytes()) {
            (Some(resident), Some(available)) => Some(resident.saturating_add(available)),
            (None, Some(available)) => Some(available),
            (_, None) => self.total_memory_bytes(),
        }
    }

    /// Processor time this process has used, user and system together.
    ///
    /// Wall-clock time says how long something took; this says how much of a
    /// core it took, which is what a background lane that must not heat the
    /// device up is actually rationing.
    fn process_cpu_time(&self) -> Option<Duration> {
        None
    }

    /// Asks the allocator to return free pages to the system.
    ///
    /// Returns whether the platform has such a call. Freeing a large buffer
    /// does not necessarily shrink the process — an allocator keeps the pages
    /// for the next allocation — and on a platform that kills by resident size
    /// that is the difference between finishing and being killed.
    fn release_free_memory(&self) -> bool {
        false
    }
}

/// Shared handle to a [`DeviceInfo`].
pub type DeviceInfoRef = Rc<dyn DeviceInfo>;

struct DefaultDeviceInfo;

impl DeviceInfo for DefaultDeviceInfo {
    fn total_memory_bytes(&self) -> Option<u64> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let text = std::fs::read_to_string("/proc/meminfo").ok()?;
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
                    return Some(kb * 1024);
                }
            }
            None
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            None
        }
    }

    fn resident_memory_bytes(&self) -> Option<u64> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let text = std::fs::read_to_string("/proc/self/statm").ok()?;
            resident_bytes_from_statm(&text, page_size_bytes())
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            None
        }
    }

    fn process_memory_limit_bytes(&self) -> Option<u64> {
        let total = self.total_memory_bytes();
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            tighter_limit(total, cgroup_memory_limit_bytes())
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            total
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn tighter_limit(first: Option<u64>, second: Option<u64>) -> Option<u64> {
    match (first, second) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

// Kernel cgroup v1 reports near-i64::MAX sentinels when no limit is set.
#[cfg(any(target_os = "linux", target_os = "android", test))]
const UNLIMITED_CGROUP_SENTINEL: u64 = 1 << 60;

#[cfg(any(target_os = "linux", target_os = "android", test))]
struct CgroupMount {
    root: String,
    point: std::path::PathBuf,
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
struct CgroupMounts {
    v2: CgroupMount,
    v1_memory: CgroupMount,
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
impl Default for CgroupMounts {
    fn default() -> Self {
        Self {
            v2: CgroupMount {
                root: "/".to_owned(),
                point: std::path::PathBuf::from("/sys/fs/cgroup"),
            },
            v1_memory: CgroupMount {
                root: "/".to_owned(),
                point: std::path::PathBuf::from("/sys/fs/cgroup/memory"),
            },
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn cgroup_memory_limit_bytes() -> Option<u64> {
    let mounts = std::fs::read_to_string("/proc/self/mountinfo")
        .map(|text| cgroup_mounts_from_mountinfo(&text))
        .unwrap_or_default();
    match std::fs::read_to_string("/proc/self/cgroup") {
        Ok(text) => cgroup_memory_limit_in(&text, &mounts),
        Err(_) => cgroup_memory_limit_in("", &mounts),
    }
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn cgroup_mounts_from_mountinfo(mountinfo: &str) -> CgroupMounts {
    let mut mounts = CgroupMounts::default();
    let mut found_v2 = false;
    let mut found_v1 = false;
    for line in mountinfo.lines() {
        let Some((head, tail)) = line.split_once(" - ") else {
            continue;
        };
        let mut head_fields = head.split(' ');
        let Some(root) = head_fields.nth(3) else {
            continue;
        };
        let Some(point) = head_fields.next() else {
            continue;
        };
        let mut tail_fields = tail.split(' ');
        let Some(fs_type) = tail_fields.next() else {
            continue;
        };
        let Some(super_options) = tail_fields.nth(1) else {
            continue;
        };
        if fs_type == "cgroup2" && !found_v2 {
            mounts.v2 = CgroupMount {
                root: unescape_mount_field(root),
                point: std::path::PathBuf::from(unescape_mount_field(point)),
            };
            found_v2 = true;
        } else if fs_type == "cgroup"
            && !found_v1
            && super_options.split(',').any(|opt| opt == "memory")
        {
            mounts.v1_memory = CgroupMount {
                root: unescape_mount_field(root),
                point: std::path::PathBuf::from(unescape_mount_field(point)),
            };
            found_v1 = true;
        }
    }
    mounts
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn unescape_mount_field(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn cgroup_memory_limit_in(proc_cgroup: &str, mounts: &CgroupMounts) -> Option<u64> {
    let mut tightest = None;
    let mut matched = false;
    for line in proc_cgroup.lines() {
        let mut parts = line.splitn(3, ':');
        let (Some(hierarchy), Some(controllers), Some(cgroup_path)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let target = if hierarchy == "0" && controllers.is_empty() {
            Some((&mounts.v2, "memory.max"))
        } else if controllers.split(',').any(|name| name == "memory") {
            Some((&mounts.v1_memory, "memory.limit_in_bytes"))
        } else {
            None
        };
        if let Some((mount, limit_file)) = target {
            matched = true;
            tightest = tighter_limit(
                tightest,
                cgroup_hierarchy_limit(mount, cgroup_path, limit_file),
            );
        }
    }
    if matched {
        return tightest;
    }
    tighter_limit(
        cgroup_hierarchy_limit(&mounts.v2, "/", "memory.max"),
        cgroup_hierarchy_limit(&mounts.v1_memory, "/", "memory.limit_in_bytes"),
    )
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn cgroup_hierarchy_limit(mount: &CgroupMount, cgroup_path: &str, limit_file: &str) -> Option<u64> {
    use std::path::{Component, Path};

    let relative = strip_mount_root(cgroup_path, &mount.root);
    let mut segments = Vec::new();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(segment) => segments.push(segment),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    let mut dir = mount.point.clone();
    dir.extend(segments.iter().copied());
    let mut tightest = None;
    for _ in 0..=segments.len() {
        dir.push(limit_file);
        if let Ok(text) = std::fs::read_to_string(&dir) {
            tightest = tighter_limit(tightest, parse_cgroup_memory_limit(&text));
        }
        dir.pop();
        dir.pop();
    }
    tightest
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn strip_mount_root<'a>(cgroup_path: &'a str, mount_root: &str) -> &'a str {
    let trimmed = mount_root.trim_end_matches('/');
    if trimmed.is_empty() {
        return cgroup_path;
    }
    if cgroup_path == trimmed {
        return "/";
    }
    cgroup_path
        .strip_prefix(trimmed)
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(cgroup_path)
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn parse_cgroup_memory_limit(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed == "max" {
        return None;
    }
    let bytes: u64 = trimmed.parse().ok()?;
    (bytes > 0 && bytes < UNLIMITED_CGROUP_SENTINEL).then_some(bytes)
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn resident_bytes_from_statm(text: &str, page_size: u64) -> Option<u64> {
    text.split_whitespace()
        .nth(1)?
        .parse::<u64>()
        .ok()?
        .checked_mul(page_size)
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
const fn page_size_bytes() -> u64 {
    4096
}

/// Installs a platform device-info implementation, replacing any previous one.
pub fn set_platform_device_info(info: DeviceInfoRef) {
    crate::thread_state::with(|state| *state.device_info.borrow_mut() = Some(info));
}

/// Removes any registered platform device info (tests and teardown).
pub fn clear_platform_device_info() {
    crate::thread_state::with(|state| *state.device_info.borrow_mut() = None);
}

/// The active device info: the platform implementation if installed, otherwise
/// the built-in default.
pub fn device_info() -> DeviceInfoRef {
    crate::thread_state::with(|state| state.device_info.borrow().clone())
        .unwrap_or_else(|| Rc::new(DefaultDeviceInfo))
}

/// Asks the allocator to return free pages to the system.
///
/// Returns whether the platform has such a call — see
/// [`DeviceInfo::release_free_memory`]. Worth doing after finishing with a
/// large buffer on a platform that kills by resident size, and worth doing
/// nowhere else: it walks the allocator's arenas.
pub fn release_free_memory() -> bool {
    device_info().release_free_memory()
}

#[cfg(test)]
#[path = "tests/device_info_tests.rs"]
mod tests;
