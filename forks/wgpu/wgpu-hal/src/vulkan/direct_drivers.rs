//! The drivers a Linux instance loads itself.
//!
//! The Vulkan loader loads every installed driver into each process that
//! makes an instance. Lavapipe, the CPU driver in the default driver packages
//! of common distributions, brings LLVM with it. Where a hardware driver is
//! installed beside a software one, the instance names the hardware drivers
//! itself through `VK_LUNARG_direct_driver_loading` in exclusive mode, so the
//! software drivers stay unloaded. A driver selection in the environment, a
//! loader without the extension, a driver with a device that the loader would
//! not take directly, a process that runs with privileges its user lacks, a
//! driver manifest in a directory that only some loaders read and a host where
//! no hardware driver finds a device leave the drivers to the loader.

use alloc::{borrow::ToOwned as _, vec, vec::Vec};
use core::{
    ffi::c_char,
    mem, ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

use ash::vk;

/// The loader's driver selection variables: a user who sets one chooses the
/// drivers.
const SELECTION_VARIABLES: [&str; 5] = [
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
    "VK_ADD_DRIVER_FILES",
    "VK_LOADER_DRIVERS_SELECT",
    "VK_LOADER_DRIVERS_DISABLE",
];

/// File name prefixes of the drivers that run on the CPU.
const SOFTWARE_DRIVERS: [&str; 2] = ["libvulkan_lvp", "libvk_swiftshader"];

/// The first loader that offers `VK_LUNARG_direct_driver_loading`.
const FIRST_LOADER: u32 = vk::make_api_version(0, 1, 3, 238);

/// The loader-driver interface version the loader requires of a driver it
/// loads directly.
const INTERFACE_VERSION: u32 = 7;

/// The driver manifests of a loader built with the default `SYSCONFDIR`; the
/// loaders of distributions, built with `/etc` there, do not read them.
const DEFAULT_SYSCONFDIR_MANIFESTS: &str = "/usr/local/etc/vulkan/icd.d";

// Whether an instance of this process loaded its drivers directly since the
// last call of `load_drivers_through_loader`, and whether that call came.
static LOADED_DIRECTLY: AtomicBool = AtomicBool::new(false);
static THROUGH_LOADER: AtomicBool = AtomicBool::new(false);

/// Makes the Vulkan instances that this process makes from now on load the
/// installed drivers through the Vulkan loader.
///
/// Returns whether an instance loaded its drivers directly since the last
/// call: a new instance then also finds the adapters of the drivers left
/// out, such as a software driver that presents to an X server without DRI3,
/// where the hardware drivers cannot.
pub fn load_drivers_through_loader() -> bool {
    THROUGH_LOADER.store(true, Ordering::Relaxed);
    LOADED_DIRECTLY.swap(false, Ordering::Relaxed)
}

/// Notes that an instance of this process loaded its drivers directly.
pub(super) fn note_loaded_directly() {
    LOADED_DIRECTLY.store(true, Ordering::Relaxed);
}

type GetInstanceProcAddr =
    unsafe extern "system" fn(vk::Instance, *const c_char) -> vk::PFN_vkVoidFunction;
type NegotiateInterfaceVersion = unsafe extern "system" fn(*mut u32) -> vk::Result;

pub(super) struct DirectDrivers {
    infos: Vec<vk::DirectDriverLoadingInfoLUNARG<'static>>,
    /// The instance extensions the drivers offer.
    pub(super) extensions: Vec<vk::ExtensionProperties>,
    // The code behind `infos`, loaded while an instance made with them lives.
    _libraries: Vec<libloading::Library>,
}

impl DirectDrivers {
    /// The installed hardware drivers that find a device, when a software
    /// driver is installed too and the loader of `loader_version` takes each
    /// of them directly.
    pub(super) fn find(loader_version: u32) -> Option<Self> {
        if loader_version < FIRST_LOADER
            || THROUGH_LOADER.load(Ordering::Relaxed)
            || elevated()
            || SELECTION_VARIABLES
                .iter()
                .any(|name| env::var_os(name).is_some())
            || !manifests(Path::new(DEFAULT_SYSCONFDIR_MANIFESTS)).is_empty()
        {
            return None;
        }
        let libraries = driver_libraries();
        if !libraries.iter().any(|library| is_software(library)) {
            return None;
        }
        let mut drivers = Self {
            infos: Vec::new(),
            extensions: Vec::new(),
            _libraries: Vec::new(),
        };
        for path in libraries.iter().filter(|library| !is_software(library)) {
            // The loader skips a library it cannot open, such as the 32-bit
            // driver of a multilib system.
            let Ok(library) = (unsafe { libloading::Library::new(path) }) else {
                continue;
            };
            drivers.add(library)?;
        }
        (!drivers.infos.is_empty()).then_some(drivers)
    }

    /// Adds the driver in `library` when it finds a device, or says `None`
    /// when it finds one but the loader would not take it directly.
    fn add(&mut self, library: libloading::Library) -> Option<()> {
        let gipa = *unsafe { library.get::<GetInstanceProcAddr>(b"vk_icdGetInstanceProcAddr\0") }
            .ok()?;
        // The loader takes a direct driver's negotiation from `gipa` alone;
        // a driver may export it only.
        let queried = unsafe { global(gipa, c"vk_icdNegotiateLoaderICDInterfaceVersion") };
        let negotiate: NegotiateInterfaceVersion = match queried {
            Some(negotiate) => unsafe { mem::transmute(negotiate) },
            None => *unsafe {
                library.get::<NegotiateInterfaceVersion>(b"vk_icdNegotiateLoaderICDInterfaceVersion\0")
            }
            .ok()?,
        };
        let mut version = INTERFACE_VERSION;
        // A driver that refuses every version, or finds no device here, such
        // as NVIDIA's on an Intel host, adds nothing, as with the loader.
        if unsafe { negotiate(&mut version) } != vk::Result::SUCCESS || !unsafe { finds_device(gipa) }? {
            return Some(());
        }
        if queried.is_none() || version < INTERFACE_VERSION {
            return None;
        }
        let enumerate: vk::PFN_vkEnumerateInstanceExtensionProperties =
            unsafe { mem::transmute(global(gipa, c"vkEnumerateInstanceExtensionProperties")?) };
        for extension in unsafe { driver_extensions(enumerate) }? {
            if !self
                .extensions
                .iter()
                .any(|known| known.extension_name == extension.extension_name)
            {
                self.extensions.push(extension);
            }
        }
        self.infos
            .push(vk::DirectDriverLoadingInfoLUNARG::default().pfn_get_instance_proc_addr(Some(gipa)));
        self._libraries.push(library);
        Some(())
    }

    /// The list an instance's create info carries to load only these
    /// drivers.
    pub(super) fn list(&self) -> vk::DirectDriverLoadingListLUNARG<'_> {
        vk::DirectDriverLoadingListLUNARG::default()
            .mode(vk::DirectDriverLoadingModeLUNARG::EXCLUSIVE)
            .drivers(&self.infos)
    }
}

/// Whether the process runs with privileges its user lacks, from a set-user
/// or set-group ID or from file capabilities: the loader then ignores the
/// user's directories.
fn elevated() -> bool {
    unsafe {
        libc::getauxval(libc::AT_SECURE) != 0
            || libc::geteuid() != libc::getuid()
            || libc::getegid() != libc::getgid()
    }
}

fn is_software(library: &Path) -> bool {
    library
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| SOFTWARE_DRIVERS.iter().any(|prefix| name.starts_with(prefix)))
}

/// The directories the loader reads driver manifests from, in its order.
fn manifest_dirs() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
    let user = |name: &str, below_home: &str| {
        set(name)
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(below_home)))
    };
    let system = |name: &str, fallback: &str| {
        env::split_paths(&set(name).unwrap_or_else(|| OsString::from(fallback))).collect::<Vec<_>>()
    };
    let mut dirs = Vec::new();
    dirs.extend(user("XDG_CONFIG_HOME", ".config"));
    dirs.extend(system("XDG_CONFIG_DIRS", "/etc/xdg"));
    dirs.push(PathBuf::from("/etc"));
    dirs.extend(user("XDG_DATA_HOME", ".local/share"));
    dirs.extend(system("XDG_DATA_DIRS", "/usr/local/share/:/usr/share/"));
    dirs.into_iter()
        .map(|dir| dir.join("vulkan/icd.d"))
        .collect()
}

/// The driver libraries the manifests name, each once.
fn driver_libraries() -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    for dir in manifest_dirs() {
        for manifest in manifests(&dir) {
            if let Some(library) = library_path(&manifest) {
                if !libraries.contains(&library) {
                    libraries.push(library);
                }
            }
        }
    }
    libraries
}

/// The driver manifests in `dir`, sorted.
fn manifests(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut manifests: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .collect();
    manifests.sort();
    manifests
}

/// The library `manifest` names: a path with a directory is relative to the
/// manifest's, and a bare file name is left to the dynamic linker's search.
fn library_path(manifest: &Path) -> Option<PathBuf> {
    let text = fs::read(manifest).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&text).ok()?;
    let library = Path::new(value.get("ICD")?.get("library_path")?.as_str()?);
    if library.is_relative() && library.components().count() > 1 {
        Some(manifest.parent()?.join(library))
    } else {
        Some(library.to_owned())
    }
}

/// The driver function `name` that needs no instance.
unsafe fn global(gipa: GetInstanceProcAddr, name: &core::ffi::CStr) -> Option<unsafe extern "system" fn()> {
    unsafe { gipa(vk::Instance::null(), name.as_ptr()) }
}

/// Whether the driver behind `gipa` finds a physical device, from an
/// instance of its own; `None` when it made an instance it cannot destroy.
unsafe fn finds_device(gipa: GetInstanceProcAddr) -> Option<bool> {
    let Some(create) = (unsafe { global(gipa, c"vkCreateInstance") }) else {
        return Some(false);
    };
    let create: vk::PFN_vkCreateInstance = unsafe { mem::transmute(create) };
    let mut instance = vk::Instance::null();
    let info = vk::InstanceCreateInfo::default();
    if unsafe { create(&info, ptr::null(), &mut instance) } != vk::Result::SUCCESS {
        return Some(false);
    }
    let function = |name: &core::ffi::CStr| unsafe { gipa(instance, name.as_ptr()) };
    let destroy: vk::PFN_vkDestroyInstance = unsafe { mem::transmute(function(c"vkDestroyInstance")?) };
    let mut count = 0;
    if let Some(enumerate) = function(c"vkEnumeratePhysicalDevices") {
        let enumerate: vk::PFN_vkEnumeratePhysicalDevices = unsafe { mem::transmute(enumerate) };
        if unsafe { enumerate(instance, &mut count, ptr::null_mut()) } != vk::Result::SUCCESS {
            count = 0;
        }
    }
    unsafe { destroy(instance, ptr::null()) };
    Some(count > 0)
}

/// The instance extensions a driver offers through `enumerate`.
unsafe fn driver_extensions(
    enumerate: vk::PFN_vkEnumerateInstanceExtensionProperties,
) -> Option<Vec<vk::ExtensionProperties>> {
    let mut count = 0;
    if unsafe { enumerate(ptr::null(), &mut count, ptr::null_mut()) } != vk::Result::SUCCESS {
        return None;
    }
    let mut extensions = vec![vk::ExtensionProperties::default(); count as usize];
    if unsafe { enumerate(ptr::null(), &mut count, extensions.as_mut_ptr()) } != vk::Result::SUCCESS {
        return None;
    }
    extensions.truncate(count as usize);
    Some(extensions)
}
