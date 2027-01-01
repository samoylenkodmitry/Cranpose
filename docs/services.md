# Services and patterns

This page lists what a Cranpose app can do beyond its UI, by task. Look a task up here before you add a dependency or write platform code.

Each task names the calls to start with. It also names the feature of the `cranpose` crate and the line for the app's build script, if the task needs one. `cranpose::prelude::*` holds the calls, unless a name shows its crate.

1. Check the version of `cranpose` in the app's `Cargo.toml`. The repository keeps this page for each release: the address names the release's tag in place of `main`, as in `blob/v<version>/docs/services.md`. [docs.rs](https://docs.rs/cranpose-services/latest/cranpose_services/) keeps the API of each release.
2. Turn the feature on: `cargo add cranpose --features video`.
3. Add the build script's line to `declare(&[...])`, as [Cranpose Capabilities](../crates/cranpose-capabilities/README.md) describes. It writes the permission for Android and the usage description for Apple. On Android, iOS, watchOS and macOS the first call of an undeclared service logs the missing line.
4. Read [target support](capability_parity.md) for the platforms of the app.

## Files and content

### Choose a file

Search terms: file picker, open dialog, document, import, upload.

- Start with: `rememberOpenFileLauncher`, `rememberOpenFilesLauncher`, `ContentHandle`.
- Example: [Choose a file](guide.md#choose-a-file) in the Guide.
- Give each launcher a key of its own: Android restores the result by it after the activity was recreated.
- Read a large file with `open()` and `read_chunk()`.

### Choose a photo

Search terms: image picker, gallery, photo library.

- Start with: `local_image_picker`.
- Build script: `Use::photo_library("...")` on iOS.

### Save a file

Search terms: save dialog, export, download.

- Start with: `rememberSaveDocumentLauncher`, `rememberExportFileLauncher`.

### Work in a folder of the person

Search terms: directory picker, sync folder, WebDAV.

- Start with: `rememberOpenFolderLauncher`, `rememberWritableFolderLauncher`, `WebDavFolder`.

### Keep settings

Search terms: key-value store, preferences, SharedPreferences, UserDefaults.

- Start with: `preferences`, `rememberSaveable`.

### Keep larger data

Search terms: blobs, cache, IndexedDB, app directory.

- Start with: `blob_store`, `application_directories`.

### Read files shipped with the app

Search terms: assets, resources, bundle.

- Start with: `bundled_assets`.

### Take what another app shares

Search terms: share target, open with, intent filter.

- Start with: `rememberIncomingContent`.
- Build script: `.opening(&["image/*"])`.

### Drop files on the window, or drag them out

Search terms: drag and drop.

- Start with: `rememberDragAndDropEvents`, `start_drag_and_drop`.

### Copy and paste

Search terms: clipboard, rich text, pictures.

- Start with: `read_clipboard`, `write_clipboard`, `rememberClipboardPastes`.

### Share with another app

Search terms: share sheet, send.

- Start with: `local_share_sheet`, `ShareContent`.

## Pictures, sound and video

### Preview a video or scrub a timeline

Search terms: video player, thumbnail, seek, trim, frame.

- Start with: `rememberPlayerWith`, `PlayerSurface`, `rememberProgressStateWithTickInterval`.
- Feature: `video`.
- Build script: `Use::network()` for a remote video.

The preview owns a silent player and opens the clip once. The line under the picture asks for a position with each move of the finger:

```rust
use std::time::Duration;

use cranpose::prelude::*;

/// A silent clip above a line of its length. A finger on the line moves the picture.
#[composable]
pub fn ClipPreview(uri: String) {
    let player = rememberPlayerWith(|builder| builder.with_audio_role(AudioRole::Muted));
    let progress = rememberProgressStateWithTickInterval(&player, Duration::from_millis(100));
    let clip = player.clone();
    LaunchedEffect(uri.clone(), async move |_| {
        clip.set_media_item(MediaItem::new(uri));
        clip.prepare();
    });

    Column(
        Modifier::empty().fill_max_size(),
        ColumnSpec::default(),
        move || {
            PlayerSurface(
                player.clone(),
                Modifier::empty().fill_max_width().weight(1.0),
                ContentScale::Fit,
            );
            let held = progress.clone();
            Slider(
                Modifier::empty()
                    .fill_max_width()
                    .height(44.0)
                    .content_description("Position"),
                progress.fraction().unwrap_or(0.0),
                move |fraction| held.seek_to_fraction(fraction),
                || {},
                SliderSpec::new().enabled(progress.is_seekable()),
                |line| {
                    Box(
                        Modifier::empty()
                            .offset(line.thumb_offset(), 0.0)
                            .size_points(4.0, 44.0)
                            .background(Color::from_rgb_u8(0x38, 0xBD, 0xF8)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        },
    );
}
```

- `uri` takes a `file:`, `content:` or `https:` address. `uri_for_path` makes one from a path.
- One player serves the whole drag. It drops the positions that a newer one replaced. A new player or a new decoder for each position shows no picture while the finger moves.
- The last move of the finger is the position at which the clip stays. `Player::play` continues from there.
- `VideoPlayer` holds a time line, buttons and keys. `VideoPlayerSpec::with_scrub_preview(true)` shows the frame under the finger in a small picture and leaves the film in its place until the finger lets go. A remote film suits it.
- `ProgressSlider` with `rememberPlaybackTimeline` seeks once, when the finger lets go.
- `video_surface_supported()` tells whether the build can draw a video.
- `VideoDecoder` is for an app that receives encoded pictures itself, such as a remote desktop. [Show a video stream](guide.md#show-a-video-stream) describes it.

The [clip preview example](../crates/cranpose/examples/clip_preview/main.rs) runs this code:

```sh
cargo run -p cranpose --example clip_preview --features desktop,renderer-wgpu,video -- clip.mp4
```

### Play a video with its controls

Search terms: movie, stream, HLS, DASH, subtitles, fullscreen.

- Start with: `VideoPlayer`, `VideoPlayerSpec`.
- Feature: `video`.
- Build script: `Use::network()`, `Use::picture_in_picture()`.

### Play music and podcasts

Search terms: audio player, playlist, media keys, lock screen controls.

- Start with: `open_media`, `play_media`, `set_media_metadata`.
- Feature: `media`, or `media-wav` for WAV files alone.
- Build script: `Use::media()`.
- Example: [Play music and podcasts](guide.md#play-media) in the Guide.

### Play short sounds or make samples

Search terms: sound effects, game audio, synthesizer.

- Start with: `local_audio`, `rememberSoundBank`, `cranpose_audio::backend::open`.
- Feature: `audio`, on desktop `audio-desktop`.

### Record sound

Search terms: microphone, voice message.

- Start with: `rememberMicrophonePermission`, `cranpose_audio::backend::open_microphone`.
- Feature: `audio`.
- Build script: `Use::microphone("...")`.

### Show an image from the network

Search terms: async image, avatar, thumbnail, image cache.

- Start with: `AsyncImage`, `ImageRequest`.
- Feature: `image-loading`.
- Build script: `Use::network()`.
- Example: [Show an image from the network](guide.md#show-an-image-from-the-network) in the Guide.

### Use the camera

Search terms: take a photo, viewfinder.

- Start with: `start_camera`, `rememberCameraFrames`, `capture_camera_still`.
- Feature: on macOS `camera-desktop`.
- Build script: `Use::camera("...")`.
- Example: [Use the camera](guide.md#use-the-camera) in the Guide.

### Read or draw a QR code

Search terms: barcode, scanner.

- Start with: `rememberCameraQrCodes`, `QrCode`.
- Feature: `qr`.
- Build script: `Use::camera("...")` to scan.

### Decode frames that the app receives

Search terms: H.264, HEVC, remote desktop, video call.

- Start with: `VideoDecoder`, `DecodedFrames`, `PlayerSurface`.
- Feature: `video`.
- Example: [Decode frames that the app receives](guide.md#show-a-video-stream) in the Guide.

### Encode frames

Search terms: video call, screen stream.

- Start with: `VideoEncoder`.

### Send the sound or the picture elsewhere

Search terms: AirPlay, cast, output device.

- Start with: `rememberMediaRouteState`, `show_media_route_picker`.

## Device and system

### Open a link

Search terms: browser, URL, mail, phone.

- Start with: `local_uri_handler`.
- Example: [Open a link](guide.md#open-a-link) in the Guide.

### Open the app from a link

Search terms: deep link, universal link, URL scheme.

- Start with: `rememberOpenedLinks`, `BindDeepLinks` of `cranpose-navigation`.
- Build script: `.linking(&["myapp"])`.

### Vibrate

Search terms: haptics.

- Start with: `default_haptics`, `HapticPattern`.
- Build script: `Use::haptics()`.
- Example: [Vibrate](guide.md#add-haptic-feedback) in the Guide.

### Notify the person

Search terms: local notification, alert.

- Start with: `local_notifier`, `rememberNotificationsAllowed`.
- Build script: `Use::notifications()`.

### Receive a push message

Search terms: FCM, APNs, device token.

- Start with: `observe_push_token_changes`, `push_token`, `request_push_registration`, `observe_push_payloads`.
- Build script: `Use::notifications()`.

The host installs a `PushProvider` for its transport. The app subscribes before it
reads the initial token. The host updates `current_token` and calls
`publish_push_token_change()` after registration, replacement or revocation.
The subscriber reads `push_token()` again. A registration change does not deliver
a message or trigger a permission prompt.

### Keep working in the background

Search terms: foreground service, background task.

- Start with: `acquire_background_work`.
- Build script: `Use::background()`.

### Read the location

Search terms: GPS, geolocation.

- Start with: `rememberLocation`, `request_location_permission`.
- Feature: `location` on Apple.
- Build script: `Use::location("...")`.

### Read the contacts

Search terms: address book.

- Start with: `rememberDeviceContacts`.
- Feature: `contacts` on Apple.
- Build script: `Use::contacts("...")`.

### Read the rotation of the device

Search terms: gyroscope, motion sensor.

- Start with: `rememberDeviceMotion`.
- Feature: `device-motion` on iOS.
- Build script: `Use::device_motion()`.

### Read the heart rate

Search terms: pulse, watch sensor.

- Start with: `rememberHeartRate`.
- Feature: `heart-rate` on watchOS.
- Build script: `Use::heart_rate("...")`.

### Unlock with a face or a finger

Search terms: biometrics, Face ID, passcode.

- Start with: `authenticate_device_owner`.
- Feature: `device-auth` on iOS.
- Build script: `Use::device_auth("...")`.

### Sign in with a passkey

Search terms: WebAuthn, FIDO2.

- Start with: `authenticate_passkey`.
- Feature: `passkeys` on Apple.
- Build script: `Use::passkeys()`.

### Turn speech into text

Search terms: dictation, voice input.

- Start with: `start_speech_recognition`, `rememberSpeechEvents`.
- Feature: `speech` on Apple and Windows.
- Build script: `Use::speech_recognition("...")`.

### Show an incoming call

Search terms: CallKit, VoIP.

- Start with: `report_incoming_call`, `rememberCallUiEvents`.
- Feature: `call-ui` on Apple.
- Build script: `Use::call_ui()`.

### Capture the screen

Search terms: screenshot, screen recording.

- Start with: `take_screen_capture_screenshot`, `start_screen_capture_recording`.
- Feature: `screen-capture-desktop` on desktop.
- Build script: `Use::screen_capture()`.

### Hide the screen from captures

Search terms: secure window.

- Start with: `ProtectScreenCapture`.

### Read the battery and the heat

Search terms: power, thermal state.

- Start with: `rememberPowerState`.

### Keep the screen on

Search terms: wake lock.

- Start with: `cranpose::KeepScreenOn`.

### Follow the app's lifecycle

Search terms: resume, pause, foreground.

- Start with: `rememberLifecycleState`, `cranpose::LifecycleEffect`.

### Color the system bar icons

Search terms: status bar.

- Start with: `SystemBarAppearance`.

### Show a count on the app's icon

Search terms: badge.

- Start with: `set_app_badge_count`.

### Talk to the paired watch

Search terms: Wear OS, WatchConnectivity.

- Start with: `send_wearable_message`, `open_wearable_stream`.
- Feature: `wearable` on Apple.
- Build script: `Use::wearable()`.

## Network and accounts

### Send an HTTP request

Search terms: REST, fetch, download, API client.

- Start with: `local_http_client`, `HttpRequest`.
- Feature: `http-native` or `web-http` of `cranpose-services`.
- Build script: `Use::network()`.

### Open a TCP or UDP socket

Search terms: DNS, protocol client.

- Start with: `sockets`.
- Build script: `Use::network()`.

### Serve a file to a device nearby

Search terms: local network, peer.

- Start with: `PeerServer`, `fetch_range`.
- Build script: `Use::network()`.

### Ask for one kind of network

Search terms: USB cable, Wi-Fi only.

- Start with: `request_network`.
- Build script: `Use::network_request()`.

### Know whether the device is online

Search terms: connectivity, metered.

- Start with: `network_status`.

### Sell something in the app

Search terms: in-app purchase, subscription.

- Start with: `rememberStoreState`, `purchases`.
- Feature: `storekit` on Apple, `playbilling` on Android.
- Build script: `Use::billing()`.

### Update the app

Search terms: new version, installer.

- Start with: `check_for_app_update`, `install_app_update`.
- Feature: `http-native` of `cranpose-services`.
- Build script: `Use::update()`.

## Desktop

### Add a tray icon or a menu bar

Search terms: status icon, menus.

- Start with: `Tray`, `MenuBar`.
- Feature: `desktop-menus`.

### React to a key anywhere in the system

Search terms: hotkey.

- Start with: `GlobalShortcut`.
- Feature: `global-shortcuts`.

### Show a web page in the app

Search terms: web view, browser, sign-in page.

- Start with: `WebView`.
- Feature: `webview`.

### Open another window

Search terms: dialog, tool window.

- Start with: `rememberWindowState`.
- Example: [Open another window](guide.md#app-windows) in the Guide.

## Patterns

A service follows the composable that uses it:

- `remember...` calls observe a service while the composable is on the screen. They stop with it.
- A value such as a player or a lease belongs to the composable that remembered it. `rememberPlayerWith` releases its player when the composable leaves.
- Start and stop a device in `DisposableEffect`. [Use the camera](guide.md#use-the-camera) shows this.
- Load data in `LaunchedEffect`, or in a [view model](guide.md#view-models) when it outlives the screen.
- A permission is asked for when the person chooses the feature. A `request_...` call opens the question.

## Write a custom integration

Some tasks have no service. Then:

- Name the missing capability or the platform that has none.
- Put the platform code behind a trait in the app's `data` layer. [App architecture](app_architecture.md) describes the layers.
- Add a view of the platform through [native views](guide.md#native-views), and a scene of a game engine through [game engines](guide.md#game-engines).

## Keep this page current

A change that adds a service, renames a feature or changes the platforms of a service updates, in the same pull request:

1. the task on this page, with the words by which a person would search for it;
2. [target support](capability_parity.md);
3. the worked example in the [Guide](guide.md#platform-services), if the task has one.
