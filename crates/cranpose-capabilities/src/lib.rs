#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use fluent_syntax::ast::{Entry, Expression, InlineExpression, Message, Pattern, PatternElement};

mod capture;
mod demand;
mod network;
mod tracking;
mod uses;

pub use demand::Demand;

/// Something an application uses that the device has to allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Service {
    /// The camera.
    Camera,
    /// Reading the photo library.
    PhotoLibrary,
    /// Writing to the photo library.
    PhotoLibraryAdd,
    /// The microphone.
    Microphone,
    /// Where the device is.
    Location,
    /// Reading the device's address book.
    Contacts,
    /// Notifications the person sees.
    Notifications,
    /// Work that carries on with the application off screen.
    Background,
    /// Media playback that carries on with the application off screen.
    Media,
    /// Purchases through the platform store.
    Billing,
    /// A window drawn above other applications.
    Overlay,
    /// The vibrator.
    Haptics,
    /// Handing a downloaded package to the system installer.
    Update,
    /// The network, and whether the device is on one.
    Network,
    /// Networks that the application asks the system for by the link they
    /// run over, such as a USB cable's, and sockets bound to them.
    NetworkRequest,
    /// The wearer's heart rate, from the device's own sensor.
    HeartRate,
    /// Recording that can start from the background, kept possible by a
    /// standby the application starts from its screen.
    MicrophoneStandby,
    /// Messages and streams to the same application on the paired phone or
    /// watch.
    Wearable,
    /// Asking the owner of the device to unlock, with a face, a fingerprint
    /// or the screen lock.
    DeviceAuth,
    /// The rotation of the device, from its motion sensors, at the rate the
    /// sensors give it.
    DeviceMotion,
    /// The joints of the user's hands, which a headset's cameras track.
    HandTracking,
    /// The joints of the user's body, which a headset estimates from its
    /// cameras and its controllers.
    BodyTracking,
    /// The user's facial expression, which a headset estimates from its
    /// cameras or from the microphone.
    FaceTracking,
    /// Where the user's eyes look, which a headset's inward cameras track.
    EyeTracking,
    /// Places in the room that stay put, which a headset's tracking holds, and
    /// that an application can keep for its next start.
    Anchors,
    /// The planes of the room, such as its walls, floor and tables, which a
    /// headset has scanned.
    PlaneTracking,
    /// The headset's own 3D models of its controllers, which the runtime
    /// hands to an application.
    ControllerModels,
    /// Capturing screenshots or recordings of the device's display through
    /// the platform's screen-sharing consent flow.
    ScreenCapture,
    /// Reading the device's system screenshot and screen-recording library.
    MediaCaptures,
    /// Floating Picture-in-Picture window presentation.
    PictureInPicture,
}

impl Service {
    /// The name this service carries in the build's own files.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Camera
            | Self::PhotoLibrary
            | Self::PhotoLibraryAdd
            | Self::ScreenCapture
            | Self::MediaCaptures => capture::of(self).name,
            Self::Microphone => "microphone",
            Self::Location => "location",
            Self::Contacts => "contacts",
            Self::Notifications => "notifications",
            Self::Background => "background",
            Self::Media => "media",
            Self::PictureInPicture => "picture-in-picture",
            Self::Billing => "billing",
            Self::Overlay => "overlay",
            Self::Haptics => "haptics",
            Self::Update => "update",
            Self::Network | Self::NetworkRequest => network::of(self).name,
            Self::HeartRate => "heart-rate",
            Self::MicrophoneStandby => "microphone-standby",
            Self::Wearable => "wearable",
            Self::DeviceAuth => "device-auth",
            Self::DeviceMotion => "device-motion",
            Self::HandTracking
            | Self::BodyTracking
            | Self::FaceTracking
            | Self::EyeTracking
            | Self::Anchors
            | Self::PlaneTracking
            | Self::ControllerModels => tracking::of(self).name,
        }
    }

    /// The Android permissions this service needs.
    ///
    /// Both photo library services are empty here: Android reads and writes
    /// photos through the system picker, which asks the person for one file
    /// and needs no permission from the application.
    pub const fn android_permissions(self) -> &'static [&'static str] {
        match self {
            Self::Camera
            | Self::PhotoLibrary
            | Self::PhotoLibraryAdd
            | Self::ScreenCapture
            | Self::MediaCaptures => capture::of(self).permissions,
            Self::Microphone => &["android.permission.RECORD_AUDIO"],
            Self::Location => &[
                "android.permission.ACCESS_COARSE_LOCATION",
                "android.permission.ACCESS_FINE_LOCATION",
            ],
            Self::Contacts => &["android.permission.READ_CONTACTS"],
            Self::Notifications => &["android.permission.POST_NOTIFICATIONS"],
            Self::Background => &[
                "android.permission.FOREGROUND_SERVICE",
                "android.permission.FOREGROUND_SERVICE_DATA_SYNC",
            ],
            Self::Media => &[
                "android.permission.FOREGROUND_SERVICE",
                "android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK",
            ],
            Self::PictureInPicture => &[],
            Self::Billing => &["com.android.vending.BILLING"],
            Self::Overlay => &["android.permission.SYSTEM_ALERT_WINDOW"],
            Self::Haptics => &["android.permission.VIBRATE"],
            Self::Update => &["android.permission.REQUEST_INSTALL_PACKAGES"],
            Self::Network | Self::NetworkRequest => network::of(self).permissions,
            // Android 16 split the body sensors into the health
            // permissions; older releases read the same sensor under
            // BODY_SENSORS, which `android_permissions_up_to` carries.
            Self::HeartRate => &["android.permission.health.READ_HEART_RATE"],
            Self::MicrophoneStandby => &[
                "android.permission.FOREGROUND_SERVICE",
                "android.permission.FOREGROUND_SERVICE_MICROPHONE",
                "android.permission.RECORD_AUDIO",
            ],
            // The Data Layer runs through Google Play services and asks for
            // nothing.
            Self::Wearable => &[],
            // Android 9 and older ask with the screen lock alone, which
            // needs no permission.
            Self::DeviceAuth => &["android.permission.USE_BIOMETRIC"],
            // Android 12 caps a sensor at 200 Hz for an application without
            // it. The permission is a normal one: the system grants it at
            // install and asks nobody. Reading the rotation needs no other.
            Self::DeviceMotion => &["android.permission.HIGH_SAMPLING_RATE_SENSORS"],
            Self::HandTracking
            | Self::BodyTracking
            | Self::FaceTracking
            | Self::EyeTracking
            | Self::Anchors
            | Self::PlaneTracking
            | Self::ControllerModels => tracking::of(self).permissions,
        }
    }

    /// The permissions this service asks the person for at run time, as
    /// groups. A group holds one permission for each platform that has one,
    /// and any one of them satisfies it. The service works when every group
    /// is satisfied. A service that asks nothing at run time has no group.
    pub const fn android_permission_groups(self) -> &'static [&'static [&'static str]] {
        tracking::of(self).groups
    }

    /// The Android features this service names, each written as optional: a
    /// store that filters by them still offers the application to a device
    /// that lacks the sensor, and the application asks the framework at run
    /// time.
    pub const fn android_features(self) -> &'static [&'static str] {
        tracking::of(self).features
    }

    /// The Android permissions this service needs only up to an API level,
    /// with that level: what a platform release replaced, declared with
    /// `android:maxSdkVersion` so a newer device is never asked for it.
    pub const fn android_permissions_up_to(self) -> &'static [(&'static str, u32)] {
        match self {
            Self::HeartRate => &[("android.permission.BODY_SENSORS", 35)],
            Self::MediaCaptures => capture::of(self).permissions_up_to,
            _ => &[],
        }
    }

    /// The key an Apple platform reads the sentence from.
    pub const fn apple_key(self) -> Option<&'static str> {
        match self {
            Self::Camera => Some("NSCameraUsageDescription"),
            Self::PhotoLibrary | Self::MediaCaptures => Some("NSPhotoLibraryUsageDescription"),
            Self::PhotoLibraryAdd => Some("NSPhotoLibraryAddUsageDescription"),
            Self::Microphone => Some("NSMicrophoneUsageDescription"),
            Self::Location => Some("NSLocationWhenInUseUsageDescription"),
            Self::Contacts => Some("NSContactsUsageDescription"),
            Self::HeartRate => Some("NSHealthShareUsageDescription"),
            // Face ID shows it the first time; Touch ID and the passcode
            // need no sentence.
            Self::DeviceAuth => Some("NSFaceIDUsageDescription"),
            _ => None,
        }
    }

    /// The keys an Apple platform reads the same sentence from as well.
    ///
    /// A watch measures the pulse every few seconds only during a workout,
    /// and starting one asks to save workouts, under a key of its own.
    pub const fn apple_more_keys(self) -> &'static [&'static str] {
        match self {
            Self::HeartRate => &["NSHealthUpdateUsageDescription"],
            _ => &[],
        }
    }

    /// The background modes a watch app runs this service under: the
    /// workout that the heart rate is read through.
    pub const fn watch_background_modes(self) -> &'static [&'static str] {
        match self {
            Self::HeartRate => &["workout-processing"],
            _ => &[],
        }
    }

    /// Whether this service takes a sentence to show the person.
    pub const fn takes_reason(self) -> bool {
        self.apple_key().is_some()
    }
}

/// One service an application uses, with the sentence it shows if it needs one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Use {
    service: Service,
    reason: Option<&'static str>,
}

/// Everything one application asks of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities<'a> {
    /// The services the application uses.
    pub uses: &'a [Use],
    /// The hardware the application cannot run without.
    pub demands: &'a [Demand],
    /// The media types of the files the application opens, such as
    /// `"audio/*"` or `"application/pdf"`: the platform then offers it for
    /// those files, in a share sheet, in "Open with" and in Finder or Files,
    /// and hands what the person picks to `cranpose_services::incoming_share`.
    pub opens: &'a [&'a str],
    /// The URL schemes of the links that open the application, such as
    /// `"myapp"` for `myapp://item/7`: the platform opens the application for
    /// them and hands each link to `cranpose_services::rememberOpenedLinks`.
    pub links: &'a [&'a str],
}

impl Capabilities<'_> {
    /// An application that asks for nothing.
    pub const NONE: Capabilities<'static> = Capabilities {
        uses: &[],
        demands: &[],
        opens: &[],
        links: &[],
    };

    /// Whether the application declared this service.
    pub fn has(&self, service: Service) -> bool {
        self.uses.iter().any(|entry| entry.service == service)
    }

    /// The sentence declared for a service, if it has one.
    pub fn reason_for(&self, service: Service) -> Option<&'static str> {
        self.uses
            .iter()
            .find(|entry| entry.service == service)
            .and_then(|entry| entry.reason())
    }
}

/// What a build script declares, before [`Declaration::emit`] writes it out.
#[must_use = "a declaration reaches the platform builds only through emit()"]
#[derive(Clone, Copy, Debug)]
pub struct Declaration<'a> {
    capabilities: Capabilities<'a>,
}

/// Starts a declaration with the services an application uses.
pub const fn declare(uses: &[Use]) -> Declaration<'_> {
    Declaration {
        capabilities: Capabilities {
            uses,
            demands: &[],
            opens: &[],
            links: &[],
        },
    }
}

impl<'a> Declaration<'a> {
    /// Adds the hardware the application cannot run without.
    pub const fn demanding(self, demands: &'a [Demand]) -> Self {
        Declaration {
            capabilities: Capabilities {
                demands,
                ..self.capabilities
            },
        }
    }

    /// Adds the media types of the files the application opens, such as
    /// `"audio/*"`, so the platform offers it for them.
    pub const fn opening(self, opens: &'a [&'a str]) -> Self {
        Declaration {
            capabilities: Capabilities {
                opens,
                ..self.capabilities
            },
        }
    }

    /// Adds the URL schemes of the links that open the application, such as
    /// `"myapp"`, so the platform opens it for them.
    pub const fn linking(self, links: &'a [&'a str]) -> Self {
        Declaration {
            capabilities: Capabilities {
                links,
                ..self.capabilities
            },
        }
    }

    /// Writes the declaration where the application and every platform build
    /// reads it.
    ///
    /// When the crate keeps Fluent catalogs in `locales`, the usage
    /// descriptions they translate go to `<package>-usage/<tag>.lproj`
    /// beside the usage plist, for the Apple builds to copy into the bundle.
    ///
    /// Call this from a build script. It panics when the files cannot be
    /// written, which is what a build script does with a failure.
    #[expect(clippy::print_stdout, reason = "build scripts talk to cargo on stdout")]
    pub fn emit(self) {
        let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set for a build script"));
        let package = env::var("CARGO_PKG_NAME").expect("CARGO_PKG_NAME is set for a build script");
        write_file(
            &out.join("cranpose_capabilities.rs"),
            &rust_source(&self.capabilities),
        );

        let crate_dir = PathBuf::from(
            env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set for a build script"),
        );
        let shared = shared_dir(&crate_dir, env::var_os(CAPABILITIES_DIR));
        fs::create_dir_all(&shared).expect("the shared capabilities directory");
        let outputs = shared_outputs(&shared, &package);
        let contents = [
            json(&self.capabilities),
            android_manifest(&self.capabilities),
            apple_usage(&self.capabilities),
        ];
        for (path, text) in outputs.iter().zip(contents.iter()) {
            write_file(path, text);
        }
        let catalogs = crate_dir.join("locales");
        let strings = write_usage_strings(
            &shared.join(format!("{package}-usage")),
            apple_usage_strings(&self.capabilities, &catalogs),
        );
        println!("cargo::rerun-if-changed=build.rs");
        println!("cargo::rerun-if-env-changed={CAPABILITIES_DIR}");
        if catalogs.is_dir() {
            println!("cargo::rerun-if-changed={}", catalogs.display());
        }
        for directive in rerun_directives(&outputs)
            .into_iter()
            .chain(rerun_directives(&strings))
        {
            println!("{directive}");
        }
    }
}

/// The files [`Declaration::emit`] writes outside `OUT_DIR`.
///
/// They go where every platform build reads them, which is also where anything
/// that reclaims build artifacts can remove them.
fn shared_outputs(shared: &Path, package: &str) -> [PathBuf; 3] {
    [
        shared.join(format!("{package}-capabilities.json")),
        shared.join(format!("{package}-permissions.xml")),
        shared.join(format!("{package}-usage.plist")),
    ]
}

/// Tells cargo that these files are this build script's outputs.
///
/// Cargo does not know what a build script writes outside `OUT_DIR`, and a
/// path named to `rerun-if-changed` counts as changed when it is missing. So
/// naming them is what makes a deleted declaration come back: without it,
/// cargo reads an unchanged `build.rs`, skips the script, and the tree keeps
/// building without the permissions XML that carries SYSTEM_ALERT_WINDOW and
/// VIBRATE into the merged Android manifest. The Android release APK then
/// fails `cranposeReleaseManifestCheck` on every run in that workspace,
/// because nothing will ever write the file again.
fn rerun_directives(outputs: &[PathBuf]) -> Vec<String> {
    outputs
        .iter()
        .map(|path| format!("cargo::rerun-if-changed={}", path.display()))
        .collect()
}

fn write_file(path: &Path, text: &str) {
    if fs::read(path).is_ok_and(|contents| contents == text.as_bytes()) {
        return;
    }
    fs::write(path, text).unwrap_or_else(|error| panic!("writing {}: {error}", path.display()));
}

/// Names the directory the declaration is written into.
///
/// A platform build sets it, because the build knows the tree it drives. A
/// plain `cargo build` does not, and the declaration then goes to
/// `<workspace>/target/cranpose`.
const CAPABILITIES_DIR: &str = "CRANPOSE_CAPABILITIES_DIR";

/// Where the declaration goes: the directory the build named, or the one under
/// the workspace this crate belongs to.
fn shared_dir(crate_dir: &Path, named: Option<OsString>) -> PathBuf {
    match named.filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => workspace_root(crate_dir).join("target").join("cranpose"),
    }
}

/// The workspace this crate belongs to, found from its own directory.
///
/// The platform builds read the declaration from `<workspace>/target/cranpose`,
/// and they know the workspace because they already resolved this crate's
/// source there. The directory Cargo happens to build into is not that place:
/// it moves with `CARGO_TARGET_DIR`, and continuous integration sets it.
fn workspace_root(crate_dir: &Path) -> PathBuf {
    found_workspace(crate_dir, &|path| {
        fs::read_to_string(path.join("Cargo.toml"))
            .is_ok_and(|manifest| manifest.contains("[workspace]"))
    })
}

fn found_workspace(crate_dir: &Path, holds_workspace: &dyn Fn(&Path) -> bool) -> PathBuf {
    // The outermost workspace, so a crate inside a workspace that is itself
    // vendored into another one still answers with the tree the build drives.
    crate_dir
        .ancestors()
        .filter(|path| holds_workspace(path))
        .last()
        .map_or_else(|| crate_dir.to_path_buf(), Path::to_path_buf)
}

/// The Rust the application includes, so it reads the same declaration the
/// platform builds do.
fn rust_source(capabilities: &Capabilities<'_>) -> String {
    let mut text = String::from(
        "pub const CAPABILITIES: cranpose_capabilities::AppCapabilities =\n    \
         cranpose_capabilities::AppCapabilities::new(cranpose_capabilities::Capabilities {\n        \
         uses: &[\n",
    );
    for entry in capabilities.uses {
        let call = constructor(entry);
        let _ = writeln!(text, "            cranpose_capabilities::Use::{call},");
    }
    text.push_str("        ],\n        demands: &[\n");
    for demand in capabilities.demands {
        let _ = writeln!(
            text,
            "            cranpose_capabilities::Demand::{demand:?},"
        );
    }
    for (field, items) in [("opens", capabilities.opens), ("links", capabilities.links)] {
        let _ = writeln!(text, "        ],\n        {field}: &[");
        for item in items {
            let _ = writeln!(text, "            \"{}\",", escape(item));
        }
    }
    text.push_str("        ],\n    }, &[\n");
    text.extend(capabilities.uses.iter().map(|entry| {
        let backend = entry.service.name().replace('-', "_").to_uppercase();
        format!("        cranpose_capabilities::backend::{backend},\n")
    }));
    text.push_str("    ]);\n");
    text
}

/// The call that rebuilds one entry, which is the service's own name with the
/// dashes a Rust function cannot carry turned back into underscores.
fn constructor(entry: &Use) -> String {
    let name = entry.service.name().replace('-', "_");
    match entry.reason {
        Some(reason) => format!("{name}(\"{}\")", escape(reason)),
        None => format!("{name}()"),
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The declaration as the platform builds read it.
pub fn json(capabilities: &Capabilities<'_>) -> String {
    let mut text = String::from("{\n  \"services\": [\n");
    for (at, entry) in capabilities.uses.iter().enumerate() {
        let comma = if at + 1 == capabilities.uses.len() {
            ""
        } else {
            ","
        };
        let reason = match entry.reason {
            Some(reason) => format!("\"{}\"", escape_json(reason)),
            None => String::from("null"),
        };
        let _ = writeln!(
            text,
            "    {{ \"name\": \"{}\", \"reason\": {reason} }}{comma}",
            entry.service.name()
        );
    }
    text.push_str("  ],\n  \"permissions\": [\n");
    let permissions = android_permissions(capabilities);
    for (at, permission) in permissions.iter().enumerate() {
        let comma = if at + 1 == permissions.len() { "" } else { "," };
        let _ = writeln!(text, "    \"{permission}\"{comma}");
    }
    text.push_str("  ],\n  \"permissionsUpTo\": [\n");
    let capped = android_permissions_up_to(capabilities);
    for (at, (permission, level)) in capped.iter().enumerate() {
        let comma = if at + 1 == capped.len() { "" } else { "," };
        let _ = writeln!(
            text,
            "    {{ \"name\": \"{permission}\", \"maxSdk\": {level} }}{comma}"
        );
    }
    let features = android_features(capabilities);
    let demands: Vec<&str> = capabilities
        .demands
        .iter()
        .map(|demand| demand.android_feature())
        .collect();
    for (field, items) in [
        ("features", &features[..]),
        ("demands", &demands[..]),
        ("opens", capabilities.opens),
        ("links", capabilities.links),
    ] {
        let _ = writeln!(text, "  ],\n  \"{field}\": [");
        for (at, item) in items.iter().enumerate() {
            let comma = if at + 1 == items.len() { "" } else { "," };
            let _ = writeln!(text, "    \"{}\"{comma}", escape_json(item));
        }
    }
    text.push_str("  ]\n}\n");
    text
}

fn escape_json(text: &str) -> String {
    escape(text).replace('\n', "\\n")
}

/// Every Android permission the declared services need, in order and without
/// repeats.
pub fn android_permissions(capabilities: &Capabilities<'_>) -> Vec<&'static str> {
    let mut named = BTreeSet::new();
    for entry in capabilities.uses {
        for permission in entry.service.android_permissions() {
            named.insert(*permission);
        }
    }
    named.into_iter().collect()
}

/// Every optional Android feature the declared services name, in order and
/// without repeats.
pub fn android_features(capabilities: &Capabilities<'_>) -> Vec<&'static str> {
    let mut named = BTreeSet::new();
    for entry in capabilities.uses {
        for feature in entry.service.android_features() {
            named.insert(*feature);
        }
    }
    named.into_iter().collect()
}

/// The permissions the declaration needs only up to an API level, each with
/// that level, without repeats and leaving out any the newer list already
/// names.
pub fn android_permissions_up_to(capabilities: &Capabilities<'_>) -> Vec<(&'static str, u32)> {
    let plain = android_permissions(capabilities);
    let mut named = BTreeMap::new();
    for entry in capabilities.uses {
        for (permission, level) in entry.service.android_permissions_up_to() {
            if !plain.contains(permission) {
                named.insert(*permission, *level);
            }
        }
    }
    named.into_iter().collect()
}

/// The Android manifest fragment the declaration becomes.
pub fn android_manifest(capabilities: &Capabilities<'_>) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <manifest xmlns:android=\"http://schemas.android.com/apk/res/android\">\n",
    );
    for permission in android_permissions(capabilities) {
        let _ = writeln!(
            text,
            "    <uses-permission android:name=\"{permission}\" />"
        );
    }
    for (permission, level) in android_permissions_up_to(capabilities) {
        let _ = writeln!(
            text,
            "    <uses-permission android:name=\"{permission}\" android:maxSdkVersion=\"{level}\" />"
        );
    }
    for feature in android_features(capabilities) {
        text.push_str(&format!(
            "    <uses-feature android:name=\"{feature}\" android:required=\"false\" />\n"
        ));
    }
    for demand in capabilities.demands {
        let _ = writeln!(
            text,
            "    <uses-feature android:name=\"{}\" android:required=\"true\" />",
            demand.android_feature()
        );
    }
    if !capabilities.opens.is_empty() || !capabilities.links.is_empty() {
        text.push_str(
            "    <application>\n        \
             <activity android:name=\"dev.cranpose.android.CranposeActivity\">\n",
        );
        if !capabilities.opens.is_empty() {
            text.push_str(&android_opening_filters(capabilities.opens));
        }
        if !capabilities.links.is_empty() {
            text.push_str(&android_link_filter(capabilities.links));
        }
        text.push_str("        </activity>\n    </application>\n");
    }
    text.push_str("</manifest>\n");
    text
}

/// The intent filters that offer the application for `opens`: sending a file
/// to it and opening one with it.
fn android_opening_filters(opens: &[&str]) -> String {
    let mut text = String::new();
    for actions in [
        &[
            "android.intent.action.SEND",
            "android.intent.action.SEND_MULTIPLE",
        ][..],
        &["android.intent.action.VIEW"][..],
    ] {
        text.push_str("            <intent-filter>\n");
        for action in actions {
            let _ = writeln!(text, "                <action android:name=\"{action}\" />");
        }
        text.push_str(
            "                <category android:name=\"android.intent.category.DEFAULT\" />\n",
        );
        for media_type in opens {
            let _ = writeln!(
                text,
                "                <data android:mimeType=\"{}\" />",
                escape_xml(media_type)
            );
        }
        text.push_str("            </intent-filter>\n");
    }
    text
}

/// The intent filter that opens the application for links in its `schemes`,
/// from a browser too.
fn android_link_filter(schemes: &[&str]) -> String {
    let mut text = String::from(
        "            <intent-filter>\n                \
         <action android:name=\"android.intent.action.VIEW\" />\n                \
         <category android:name=\"android.intent.category.DEFAULT\" />\n                \
         <category android:name=\"android.intent.category.BROWSABLE\" />\n",
    );
    for scheme in schemes {
        let _ = writeln!(
            text,
            "                <data android:scheme=\"{}\" />",
            escape_xml(scheme)
        );
    }
    text.push_str("            </intent-filter>\n");
    text
}

/// The Apple usage descriptions the declaration becomes, with the watch
/// background modes its services run under, the document types it opens and
/// the URL schemes of its links, as a property list to merge into an
/// `Info.plist`.
///
/// It is a property list of its own, so an Apple build merges it with one
/// line and no tool beyond the ones macOS ships:
///
/// ```text
/// /usr/libexec/PlistBuddy -c "Merge target/cranpose/my-app-usage.plist" MyApp.app/Info.plist
/// ```
pub fn apple_usage(capabilities: &Capabilities<'_>) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    let mut modes: BTreeSet<&str> = BTreeSet::new();
    for entry in capabilities.uses {
        modes.extend(entry.service.watch_background_modes());
        let (Some(key), Some(reason)) = (entry.service.apple_key(), entry.reason) else {
            continue;
        };
        for key in std::iter::once(key).chain(entry.service.apple_more_keys().iter().copied()) {
            let _ = writeln!(text, "\t<key>{key}</key>");
            let _ = writeln!(text, "\t<string>{}</string>", escape_xml(reason));
        }
    }
    if !modes.is_empty() {
        text.push_str("\t<key>WKBackgroundModes</key>\n\t<array>\n");
        for mode in modes {
            let _ = writeln!(text, "\t\t<string>{mode}</string>");
        }
        text.push_str("\t</array>\n");
    }
    let content_types = apple_content_types(capabilities.opens);
    if !content_types.is_empty() {
        text.push_str(
            "\t<key>CFBundleDocumentTypes</key>\n\t<array>\n\t\t<dict>\n\
             \t\t\t<key>CFBundleTypeName</key>\n\t\t\t<string>Documents</string>\n\
             \t\t\t<key>CFBundleTypeRole</key>\n\t\t\t<string>Viewer</string>\n\
             \t\t\t<key>LSHandlerRank</key>\n\t\t\t<string>Alternate</string>\n\
             \t\t\t<key>LSItemContentTypes</key>\n\t\t\t<array>\n",
        );
        for content_type in content_types {
            let _ = writeln!(text, "\t\t\t\t<string>{content_type}</string>");
        }
        text.push_str("\t\t\t</array>\n\t\t</dict>\n\t</array>\n");
    }
    if !capabilities.links.is_empty() {
        text.push_str(
            "\t<key>CFBundleURLTypes</key>\n\t<array>\n\t\t<dict>\n\
             \t\t\t<key>CFBundleURLSchemes</key>\n\t\t\t<array>\n",
        );
        for scheme in capabilities.links {
            let _ = writeln!(text, "\t\t\t\t<string>{}</string>", escape_xml(scheme));
        }
        text.push_str("\t\t\t</array>\n\t\t</dict>\n\t</array>\n");
    }
    text.push_str("</dict>\n</plist>\n");
    text
}

/// The Apple content types of the media types an application opens, in
/// order and without repeats. A type Apple names no content type for counts
/// as its whole class, `image/x-icon` as every image; an unknown
/// `application/` type is left out rather than offering the application for
/// every file.
fn apple_content_types(opens: &[&str]) -> Vec<&'static str> {
    const NAMED: [(&str, &str); 14] = [
        ("*/*", "public.data"),
        ("application/json", "public.json"),
        ("application/pdf", "com.adobe.pdf"),
        ("application/zip", "public.zip-archive"),
        ("audio/mpeg", "public.mp3"),
        ("audio/wav", "com.microsoft.waveform-audio"),
        ("image/gif", "com.compuserve.gif"),
        ("image/jpeg", "public.jpeg"),
        ("image/png", "public.png"),
        ("text/csv", "public.comma-separated-values-text"),
        ("text/html", "public.html"),
        ("text/plain", "public.plain-text"),
        ("video/mp4", "public.mpeg-4"),
        ("video/quicktime", "com.apple.quicktime-movie"),
    ];
    const CLASSES: [(&str, &str); 4] = [
        ("audio/", "public.audio"),
        ("image/", "public.image"),
        ("text/", "public.text"),
        ("video/", "public.movie"),
    ];
    let mut found: Vec<&'static str> = Vec::new();
    for media_type in opens {
        let named = NAMED
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(media_type))
            .or_else(|| {
                CLASSES
                    .iter()
                    .find(|(class, _)| media_type.starts_with(class))
            })
            .map(|(_, content_type)| *content_type);
        if let Some(content_type) = named
            && !found.contains(&content_type)
        {
            found.push(content_type);
        }
    }
    found
}

/// The usage descriptions in each language the application's Fluent
/// catalogs translate them into: pairs of a language tag and the text of the
/// `InfoPlist.strings` an Apple bundle reads from `<tag>.lproj`.
///
/// `catalogs` holds `<tag>/<name>.ftl`, as `cranpose-l10n` lays them out. The
/// message of a reason is the one whose text is the reason itself, which
/// `cranpose-l10n extract` writes into the source catalog from the build
/// script. A language with no reason translated is left out, and the system
/// shows the `Info.plist` reasons in it.
pub fn apple_usage_strings(
    capabilities: &Capabilities<'_>,
    catalogs: &Path,
) -> Vec<(String, String)> {
    let (tags, languages) = read_catalogs(catalogs);
    let keyed: Vec<(&str, &str)> = capabilities
        .uses
        .iter()
        .filter_map(|entry| {
            let key = entry.service.apple_key()?;
            let reason = entry.reason?;
            let id = languages.iter().find_map(|messages| {
                messages
                    .iter()
                    .find(|(_, text)| text.as_str() == reason)
                    .map(|(id, _)| id.as_str())
            })?;
            let keys = std::iter::once(key).chain(entry.service.apple_more_keys().iter().copied());
            Some(keys.map(move |key| (key, id)))
        })
        .flatten()
        .collect();
    tags.into_iter()
        .zip(&languages)
        .filter_map(|(tag, messages)| {
            let mut text = String::new();
            for (key, id) in &keyed {
                if let Some(translation) = messages.get(*id) {
                    let _ = writeln!(text, "\"{key}\" = \"{}\";", escape_strings(translation));
                }
            }
            (!text.is_empty()).then_some((tag, text))
        })
        .collect()
}

/// The language tags of a folder of Fluent catalogs, `<tag>/<name>.ftl`, in
/// order, and the plain-text messages of each by id.
fn read_catalogs(folder: &Path) -> (Vec<String>, Vec<BTreeMap<String, String>>) {
    let mut languages: Vec<(String, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .collect();
    languages.sort();
    languages
        .into_iter()
        .map(|(tag, folder)| (tag, plain_messages(&folder)))
        .unzip()
}

/// The messages of the Fluent catalogs in a folder whose values are plain
/// text, by id.
fn plain_messages(folder: &Path) -> BTreeMap<String, String> {
    let mut messages = BTreeMap::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "ftl") {
            continue;
        }
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        // A catalog with errors still gives the messages it parsed;
        // `cranpose-l10n check` reports the errors.
        let resource =
            fluent_syntax::parser::parse(source.as_str()).unwrap_or_else(|(resource, _)| resource);
        for entry in resource.body {
            if let Entry::Message(Message {
                id,
                value: Some(pattern),
                ..
            }) = entry
                && let Some(text) = plain_text(&pattern)
            {
                messages.insert(id.name.to_owned(), text);
            }
        }
    }
    messages
}

/// The text of a Fluent pattern with no variables, functions or references.
fn plain_text(pattern: &Pattern<&str>) -> Option<String> {
    pattern
        .elements
        .iter()
        .map(|element| match element {
            PatternElement::TextElement { value } => Some(*value),
            PatternElement::Placeable {
                expression: Expression::Inline(InlineExpression::StringLiteral { value }),
            } => Some(*value),
            PatternElement::Placeable { .. } => None,
        })
        .collect()
}

/// Writes each language's usage descriptions to
/// `<folder>/<tag>.lproj/InfoPlist.strings`, removes the languages the
/// catalogs no longer translate, and returns the files.
fn write_usage_strings(folder: &Path, languages: Vec<(String, String)>) -> Vec<PathBuf> {
    let written: Vec<PathBuf> = languages
        .into_iter()
        .map(|(tag, text)| {
            let language = folder.join(format!("{tag}.lproj"));
            fs::create_dir_all(&language)
                .unwrap_or_else(|error| panic!("creating {}: {error}", language.display()));
            let path = language.join("InfoPlist.strings");
            write_file(&path, &text);
            path
        })
        .collect();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let stale = entry.path();
        if !written
            .iter()
            .any(|file| file.parent() == Some(stale.as_path()))
        {
            fs::remove_dir_all(&stale)
                .unwrap_or_else(|error| panic!("removing {}: {error}", stale.display()));
        }
    }
    written
}

/// Escapes text for a quoted value of an `InfoPlist.strings` file.
fn escape_strings(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
#[path = "tests/capabilities_tests.rs"]
mod tests;
