# Cranpose Capabilities

`cranpose-capabilities` declares the platform services, hardware demands, and file types an app uses. One Rust declaration feeds Android permissions and intent filters, Apple usage descriptions, and a generated `AppCapabilities` value for the runtime.

## Declare app capabilities

Add `cranpose-capabilities` as a build dependency. In app code, call `cranpose::app_capabilities!()` to include the generated constant. Then call `emit` from `build.rs`:

```rust,no_run
use cranpose_capabilities::{Use, declare};

fn main() {
    declare(&[
        Use::camera("Reads a receipt with the camera."),
        Use::notifications(),
    ])
    .opening(&["image/*", "application/pdf"])
    .linking(&["myapp"])
    .emit();
}
```

`emit` writes `OUT_DIR/cranpose_capabilities.rs` with a `CAPABILITIES` constant. The Cranpose macro includes the file; pass the constant to `AppLauncher::with_capabilities`:

```rust,ignore
cranpose::app_capabilities!();

fn launcher() -> cranpose::AppLauncher {
    cranpose::AppLauncher::new().with_capabilities(&CAPABILITIES)
}
```

On Android, iOS, watchOS and macOS the constant also names the platform code of each declared service, so an app carries no code for the others. A call of an undeclared service does nothing there and logs once the line that the build script needs. Linux, Windows and the web take their services from the cargo features of `cranpose`. A watchOS host hands the constant to `cranpose::watchos::start_services` before it creates its `Application`.

The build also writes package permission XML and Apple usage plist data under `<workspace>/target/cranpose`. Set `CRANPOSE_CAPABILITIES_DIR` when a platform build reads declarations from a separate output directory. The `cranpose-plist` binary merges the usage plist into an app's `Info.plist`: each top-level key, with its string, array or dictionary, replaces the key the list holds or is added. When the crate keeps Fluent catalogs in `locales`, the reasons they translate go to `<package>-usage/<tag>.lproj/InfoPlist.strings` beside the usage plist; `cranpose-l10n extract` puts the reasons into the source catalog.

`opening` names the media types of the files the app opens: Android gets SEND and VIEW intent filters, and Apple gets `CFBundleDocumentTypes` with the matching content types (an unknown `application/` type has none). `linking` names the URL schemes of the links that open the app, such as `myapp://item/7`: Android gets a browsable VIEW intent filter and Apple gets `CFBundleURLTypes`. The links arrive through `cranpose_services::rememberOpenedLinks`.

`Use` lists services such as camera, location, microphone, notifications, media, billing, overlay, and network. On Android the `wearable`, `microphone-standby` and `billing` services also need their name in the Gradle plugin's `services`, which brings their Java. Apple camera, photo library, microphone, and location entries take a reason for the person. `Demand` marks hardware the app requires; other services stay optional for runtime checks.

## Links

- [API documentation](https://docs.rs/cranpose-capabilities/latest/cranpose_capabilities/)
- [Source](https://github.com/samoylenkodmitry/Cranpose/tree/main/crates/cranpose-capabilities)
