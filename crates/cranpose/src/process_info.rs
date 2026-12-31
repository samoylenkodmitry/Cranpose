#![expect(
    unsafe_code,
    reason = "process memory and CPU counters through libc and mach"
)]

use std::{rc::Rc, time::Duration};

use cranpose_services::{DeviceInfo, DeviceInfoRef, device_info, set_platform_device_info};

#[allow(
    dead_code,
    reason = "embed queries process_memory_limit_bytes without calling install"
)]
pub(crate) fn install() {
    let inner = device_info();
    set_platform_device_info(Rc::new(ProcessDeviceInfo { inner }));
    #[cfg(feature = "renderer-wgpu")]
    cranpose_render_wgpu::set_heap_release(|| {
        release_free_memory();
    });
}

struct ProcessDeviceInfo {
    inner: DeviceInfoRef,
}

impl DeviceInfo for ProcessDeviceInfo {
    fn total_memory_bytes(&self) -> Option<u64> {
        self.inner.total_memory_bytes().or_else(total_memory_bytes)
    }

    fn resident_memory_bytes(&self) -> Option<u64> {
        resident_memory_bytes().or_else(|| self.inner.resident_memory_bytes())
    }

    fn available_memory_bytes(&self) -> Option<u64> {
        available_memory_bytes().or_else(|| self.inner.available_memory_bytes())
    }

    fn process_memory_limit_bytes(&self) -> Option<u64> {
        tighter_limit(
            process_memory_limit_bytes(),
            self.inner.process_memory_limit_bytes(),
        )
    }

    fn process_cpu_time(&self) -> Option<Duration> {
        process_cpu_time()
    }

    fn release_free_memory(&self) -> bool {
        release_free_memory()
    }
}

fn resident_memory_bytes() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let text = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
        pages.checked_mul(page_size_bytes())
    }
    #[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
    {
        darwin_resident_memory_bytes()
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "ios",
        target_os = "macos",
        target_os = "watchos"
    )))]
    {
        None
    }
}

fn total_memory_bytes() -> Option<u64> {
    #[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
    {
        darwin_total_memory_bytes()
    }
    #[cfg(all(
        target_os = "windows",
        any(feature = "desktop-shell", feature = "embed")
    ))]
    {
        windows_memory_status()
            .map(|status| status.ullTotalPhys)
            .filter(|&bytes| bytes > 0)
    }
    #[cfg(not(any(
        target_os = "ios",
        target_os = "macos",
        target_os = "watchos",
        all(
            target_os = "windows",
            any(feature = "desktop-shell", feature = "embed")
        )
    )))]
    {
        None
    }
}

pub(crate) fn process_memory_limit_bytes() -> Option<u64> {
    #[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
    {
        tighter_limit(
            darwin_process_memory_limit_bytes(),
            darwin_total_memory_bytes(),
        )
    }
    #[cfg(all(
        target_os = "windows",
        any(feature = "desktop-shell", feature = "embed")
    ))]
    {
        windows_process_memory_limit_bytes()
    }
    #[cfg(not(any(
        target_os = "ios",
        target_os = "macos",
        target_os = "watchos",
        all(
            target_os = "windows",
            any(feature = "desktop-shell", feature = "embed")
        )
    )))]
    {
        None
    }
}

#[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
fn darwin_total_memory_bytes() -> Option<u64> {
    let mut mib = [libc::CTL_HW, libc::HW_MEMSIZE];
    let mut bytes: u64 = 0;
    let mut len = size_of::<u64>();
    // SAFETY: `mib` holds two valid sysctl selectors. `bytes` is a live local
    // `u64` whose byte capacity is passed in `len` and checked after return.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&mut bytes as *mut u64).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len == size_of::<u64>() && bytes > 0).then_some(bytes)
}

#[cfg(all(
    target_os = "windows",
    any(feature = "desktop-shell", feature = "embed")
))]
fn windows_memory_status() -> Option<windows::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).ok()?,
        ..Default::default()
    };
    // SAFETY: `status` is a live writable struct with `dwLength` set to its size.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status)
}

#[cfg(all(
    target_os = "windows",
    any(feature = "desktop-shell", feature = "embed")
))]
fn windows_process_memory_limit_bytes() -> Option<u64> {
    use windows::Win32::System::JobObjects::{
        JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        QueryInformationJobObject,
    };

    let mut limit = windows_memory_status().and_then(|status| {
        let phys = (status.ullTotalPhys > 0).then_some(status.ullTotalPhys);
        let virt = (status.ullTotalVirtual > 0).then_some(status.ullTotalVirtual);
        tighter_limit(phys, virt)
    });
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).ok()?;
    // SAFETY: `None` selects the current process's job; `info` matches `size`.
    let queried = unsafe {
        QueryInformationJobObject(
            None,
            JobObjectExtendedLimitInformation,
            (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size,
            None,
        )
    };
    if queried.is_ok() {
        let flags = info.BasicLimitInformation.LimitFlags;
        if (flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY).0 != 0 && info.ProcessMemoryLimit > 0 {
            limit = tighter_limit(limit, Some(info.ProcessMemoryLimit as u64));
        }
        if (flags & JOB_OBJECT_LIMIT_JOB_MEMORY).0 != 0 && info.JobMemoryLimit > 0 {
            limit = tighter_limit(limit, Some(info.JobMemoryLimit as u64));
        }
    }
    limit
}

fn tighter_limit(first: Option<u64>, second: Option<u64>) -> Option<u64> {
    match (first, second) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

#[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos", test))]
fn darwin_limit_from_remaining(phys_footprint: u64, remaining: i64) -> Option<u64> {
    // XNU reports zero remaining bytes when no memory limit is set.
    u64::try_from(remaining)
        .ok()
        .filter(|&rem| rem > 0)
        .map(|rem| phys_footprint.saturating_add(rem))
}

#[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
fn darwin_process_memory_limit_bytes() -> Option<u64> {
    use std::mem::{offset_of, size_of};

    use mach2::{
        kern_return::KERN_SUCCESS,
        task::task_info,
        task_info::{TASK_VM_INFO, task_vm_info},
        traps::mach_task_self,
        vm_types::natural_t,
    };

    let mut info = task_vm_info::default();
    let capacity = u32::try_from(size_of::<task_vm_info>() / size_of::<natural_t>()).ok()?;
    let mut count = capacity;
    // SAFETY: `mach_task_self` names this process's task port. `info` is a live
    // local sized to `count` `natural_t` words. `count` is checked below to
    // cover `limit_bytes_remaining` before reading unaligned packed fields.
    let result = unsafe {
        task_info(
            mach_task_self(),
            TASK_VM_INFO,
            (&mut info as *mut task_vm_info).cast(),
            &mut count,
        )
    };
    let written_bytes = usize::try_from(count)
        .ok()?
        .checked_mul(size_of::<natural_t>())?;
    let required_bytes = offset_of!(task_vm_info, limit_bytes_remaining) + size_of::<u64>();
    if result != KERN_SUCCESS || written_bytes < required_bytes {
        return None;
    }
    // SAFETY: `task_vm_info` is `packed(4)` and `written_bytes` covers both fields.
    let phys_footprint = unsafe { std::ptr::addr_of!(info.phys_footprint).read_unaligned() };
    // SAFETY: same bounds check and alignment handling as `phys_footprint`.
    let raw_remaining = unsafe { std::ptr::addr_of!(info.limit_bytes_remaining).read_unaligned() };
    let remaining = i64::from_ne_bytes(raw_remaining.to_ne_bytes());
    let vm_limit = darwin_limit_from_remaining(phys_footprint, remaining);
    let available_limit = available_memory_bytes()
        .map(|rem| phys_footprint.saturating_add(rem))
        .filter(|&bytes| bytes > 0);
    tighter_limit(vm_limit, available_limit)
}

#[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
fn darwin_resident_memory_bytes() -> Option<u64> {
    use mach2::{
        kern_return::KERN_SUCCESS,
        task::task_info,
        task_info::{MACH_TASK_BASIC_INFO, MACH_TASK_BASIC_INFO_COUNT, mach_task_basic_info},
        traps::mach_task_self,
    };

    let mut info = mach_task_basic_info::default();
    let mut count = MACH_TASK_BASIC_INFO_COUNT;
    // SAFETY: `mach_task_self` returns this process's own task port, a plain
    // integer with no ownership to release. `task_info` writes into `info`
    // through the pointer and length this call gives it; the pointer is a
    // live, correctly sized local (`count` names its capacity in the same
    // `natural_t` words the call measures in) and `count` is read back
    // afterwards to confirm it wrote the whole struct before any field of
    // `info` is used.
    let result = unsafe {
        task_info(
            mach_task_self(),
            MACH_TASK_BASIC_INFO,
            (&mut info as *mut mach_task_basic_info).cast(),
            &mut count,
        )
    };
    if result != KERN_SUCCESS || count != MACH_TASK_BASIC_INFO_COUNT {
        return None;
    }
    Some(info.resident_size)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn page_size_bytes() -> u64 {
    // SAFETY: `sysconf` takes an integer name and returns a long. It reads
    // process-wide configuration, touches no memory the caller owns, and is
    // safe to call from any thread at any time. A non-positive return means
    // the name is unsupported, which is checked rather than cast.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if size > 0 { size as u64 } else { 4096 }
}

fn process_cpu_time() -> Option<Duration> {
    #[cfg(unix)]
    {
        // SAFETY: `getrusage` fills `usage`. Zeroed bytes are valid for its
        // integer and `timeval` fields. The call initializes it on success.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `RUSAGE_SELF` is a valid `who`. The pointer targets a live local
        // written at most once.
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
            return None;
        }
        let spent = |time: libc::timeval| {
            Duration::from_secs(time.tv_sec.max(0) as u64)
                + Duration::from_micros(time.tv_usec.max(0) as u64)
        };
        Some(spent(usage.ru_utime) + spent(usage.ru_stime))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn available_memory_bytes() -> Option<u64> {
    #[cfg(any(target_os = "ios", target_os = "watchos"))]
    {
        unsafe extern "C" {
            fn os_proc_available_memory() -> usize;
        }
        // SAFETY: a nullary call into libSystem returning a byte count. It
        // reads this process's memory accounting and touches nothing the
        // caller owns. Zero means the call is unavailable — it is not, in an
        // app extension — which is reported as unknown rather than as "no
        // memory left".
        let available = unsafe { os_proc_available_memory() };
        (available > 0).then_some(available as u64)
    }
    #[cfg(not(any(target_os = "ios", target_os = "watchos")))]
    {
        None
    }
}

fn release_free_memory() -> bool {
    #[cfg(target_os = "android")]
    {
        crate::android_symbols::purge_free_memory()
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: gives the free pages of every arena back under the arena's
        // own lock. No block that a caller holds moves or ends.
        unsafe { libc::malloc_trim(0) };
        true
    }
    #[cfg(any(target_os = "ios", target_os = "macos", target_os = "watchos"))]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone stands for all zones and a goal of zero for as
        // much as they have. The call gives back free pages alone.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
        true
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};

        // `HEAP_OPTIMIZE_RESOURCES_INFORMATION`: its version and no flags.
        let request: [u32; 2] = [1, 0];
        // SAFETY: the size is that of the live `request`, which the call reads.
        // No heap given stands for all heaps of the process, which give back
        // the pages of their caches alone.
        unsafe {
            HeapSetInformation(
                None,
                HeapOptimizeResources,
                Some(std::ptr::from_ref(&request).cast()),
                size_of_val(&request),
            )
        }
        .is_ok()
    }
    #[cfg(not(any(
        target_os = "android",
        all(target_os = "linux", target_env = "gnu"),
        target_os = "ios",
        target_os = "macos",
        target_os = "watchos",
        target_os = "windows"
    )))]
    {
        false
    }
}

#[cfg(test)]
#[path = "tests/process_info_tests.rs"]
mod tests;
