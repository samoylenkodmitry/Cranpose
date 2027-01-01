# Platform capabilities

This page describes current service backends and their public limits. Backend
presence records source support; [release readiness](release_readiness.md)
records device checks. A default value describes framework behavior, while a
platform backend reports an observed value.

## Current support

| Capability | Current support |
|---|---|
| File selection | iOS, Android, desktop, and web provide file selection. Save requests use `UIDocumentPickerViewController` on iOS, `ACTION_CREATE_DOCUMENT` on Android, `rfd` on desktop, and browser downloads on web. Writable folders work on iOS, Android, and desktop. |
| Keyboard | iOS and Android provide soft-keyboard services. Desktop exposes IME requests and platform control through `DesktopTextInput`; web text input uses browser controls. |
| URI launch | iOS, Android, desktop, and web provide URI handlers through facade platform features. |
| Haptics | iOS, Android, and web provide haptics. Desktop uses the service default. |
| Share | iOS and web provide native share sheets. Android uses `ACTION_SEND` with `CranposeShareProvider`; desktop applications can use file-save services. |
| Notifications | iOS, Android, desktop, and web provide notification services. Desktop dispatches through `notify-send`, `osascript`, or PowerShell. |
| GPU device loss | Desktop opens another device on the adapter (or a new adapter), reconfigures every window's surface, hands the device to every renderer and gives the composition the new `GpuContext`; state and input stay. After three recoveries in a row, the next loss ends the app with `LaunchError::GpuDeviceLost`. A device that drew and lasted five seconds starts the count again. The robot `robot_gpu_device_loss` loses four devices in a row with frames between and expects that error; the macOS runtime matrix runs it. Android and iOS open a new device on the window the old one drew to and hand it to the renderer (Android also gives the composition the new `GpuContext`); after three recoveries in a row, Android finishes the activity and iOS ends the app. A debuggable build launched with `cranpose_lose_gpu_device` reports one loss two seconds after its first frame to try it, so an idle screen tries it too. On Android the loss comes within the next frame and keeps the present thread 200 ms, as a driver does, so the new device opens while the old surface still holds the window. The web opens a new device on the canvas after WebGPU reports its device lost, or after WebGL gets back a context it lost (`webglcontextrestored`); the page draws nothing in between and keeps its composition. A page opened with `cranpose_lose_gpu_device` in its query loses its device after two seconds (WebGPU destroys it, WebGL loses its context through `WEBGL_lose_context`), and the browser GPU checks on every push try both. |
| Tray icon and menu bar | `Tray` and `MenuBar` with the `desktop-menus` feature: a tray icon on macOS, Windows and Linux (a StatusNotifierItem over D-Bus), the macOS menu bar, and on Windows a native menu bar in the window, whose shortcuts go through `TranslateAcceleratorW`. On Linux, where muda draws a menu bar only in a GTK window, the shell draws `MenuBar`'s menus at the top of the window (`WindowMenuBar`), as Compose Desktop does. Other integrations attach through `AppLauncher::with_desktop_integration`, which runs on the shell's main thread with each window's raw handles. |
| Network status | Android observes connectivity and metering through `ConnectivityManager`. Web observes connectivity through `navigator.onLine` and online/offline events; metering stays `Unknown` because browsers do not report it. iOS and macOS observe both through `NWPathMonitor`: a satisfied path is online, and an expensive path (cellular, a personal hotspot) or a constrained one (Low Data Mode) is metered. Linux reads NetworkManager's `State` and `Metered` over the system D-Bus and follows its `PropertiesChanged` signals; without NetworkManager both stay `Unknown`. Windows reads the internet connection profile's connectivity level and cost, again on each `NetworkStatusChanged` event. A stopped monitor reports `Unknown` until it reconnects. |
| Network requests | Android asks `ConnectivityManager.requestNetwork` for a network of one transport, with or without the internet, when the build script declares `Use::network_request()`. It reports `onAvailable` with the link's interface, addresses and speed, then `onLost` and `onUnavailable`, and binds sockets to the network with `android_setsocknetwork`. iOS, macOS, watchOS, Linux, Windows and the web hand no network to one application: a request is `Unavailable` at once, and sockets reach every interface that the system routes to. |
| Device information | iOS, Android, and desktop report process memory and CPU readings where available. Web reads `navigator.deviceMemory` when the browser exposes the value. Optional readings use `Option` to represent platform availability. |
| Clipboard | iOS, Android, desktop, and web provide clipboard services. Web paste uses `request_paste` because browser reads complete asynchronously. |
| Back requests | iOS and Android publish back requests. While a back gesture moves, Android's predictive back (API 34+) and the iOS edge swipe also publish its progress, which `PredictiveBackHandler` and `NavHost` follow. Desktop apps map keys through their own input policy. On the web, `BindBrowserHistory` maps the browser's Back and Forward, the address bar and reloads to a `NavHost` back stack. |
| Safe area | iOS and Android report window insets. Desktop and web report zero insets. |
| System theme | iOS, Android, desktop, and web observe system theme changes. The service drives `LiquidTheme` Auto. |
| Image selection | iOS provides the native image and camera picker. Other platforms use the file-picker service. |
| Camera | iOS and macOS use AVFoundation; Android uses Camera2. The Apple backend publishes frames, lens lists, camera state, and still captures. macOS supports signed, bundled applications with `NSCameraUsageDescription`. |
| Background activity | iOS uses `beginBackgroundTask`; Android uses a foreground service. Other platforms use foreground execution. |
| Launch arguments | iOS and desktop read process arguments; Android reads launch intent extras and the class name of the component that the intent named (`LaunchArgs::component_class_name`). Web starts with an empty `launch_args()` snapshot. |
| Media playback | iOS uses AVFoundation and MediaPlayer; Android uses `cranpose-media` with Android audio focus and media sessions; desktop uses `cranpose-media` and shows the open item, its cover and its commands in the system media controls: Now Playing and the media keys on macOS, the media overlay on Windows and MPRIS on Linux; web uses `<audio>`, Media Session, and Web Audio. Native and desktop `cranpose-media` decoders read HTTP(S) sources through byte-range requests. The iOS player accepts HTTP(S) URLs through AVPlayer. The web player passes URIs to the browser audio element. Android document URIs use the media source opener. |
| Video playback | `Player` plays files and HTTP(S) streams with the `video` feature. It decodes through VideoToolbox on macOS and iOS, `MediaCodec` on Android, Media Foundation on Windows and WebCodecs in a browser. On Linux it loads the system's FFmpeg libraries at run time and decodes through VA-API where the driver offers it. `PlayerSurface` draws the pictures on the GPU. Android needs Vulkan for them. `video_surface_supported()` is `false` on watchOS and CranOS and in builds without `renderer-wgpu`. `player_capabilities()` reports the containers and codecs of the device. |
| Media capabilities | The active player reports seek, speed, loop, analysis, session, equalizer, and probe support through `MediaCapabilities`. Native iOS reports playback analysis and equalizer as unavailable; Android and software playback provide both. |
| Power | iOS reports thermal state and battery status; Android reports thermal state, battery, and background restrictions. macOS reports thermal state and battery status, from IOKit's power sources; Linux reports battery status and thermal state, from the highest trip point its thermal zones reached; Windows reports battery status from `PowerManager`. Web reads battery status when `navigator.getBattery` exists. |
| Bundled assets | iOS streams assets from `NSBundle`; Android streams assets through `AssetManager`; desktop reads beside the executable, from app resources, or from the working directory. Web assets use HTTP. |
| Incoming content | Android accepts declared media shares and open-with intents at launch and through `onNewIntent`. Desktop and web accept file drops; desktop also reads file paths from `argv`; macOS takes the documents Finder opens with the app, and iOS the ones Files or another app opens with it. |
| Opened links | Android publishes VIEW intents in the declared schemes at launch and through `onNewIntent`; iOS publishes the scene's open-URL contexts and the web pages of universal links; desktop publishes a URL in a scheme from `argv`, which Windows and Linux pass to a protocol handler. macOS publishes what the application delegate's `application:openURLs:` receives: links, and Finder documents as incoming content. Android, iOS and web publish the deep link of a tapped notification. |
| App updates | iOS and desktop check for updates. Android checks and installs verified packages through `PackageInstaller`. Update checks require the application's `http-native` feature. |
| Host surface | iOS, Android, and web report window or canvas size. Desktop reports observable size and accepts resize requests. |
| In-app purchases | iOS uses StoreKit 2; Android uses Play Billing. Builds with either store backend expose purchase state; other builds report `StorePhase::Unavailable`. |

## Current API gaps

- The camera service covers native Apple and Android backends. Web applications
  can call browser camera APIs through application code.
- iOS media playback reports `analysis: false` and `equalizer: false` through
  `MediaCapabilities`; AVAudioEngine integration can provide both capabilities.
- Web `launch_args()` starts with an empty snapshot. Query-string interpretation remains
  application policy.
- Camera, device information, network status, and background activity expose
  service functions. The service modules reserve corresponding `local_*`
  CompositionLocal accessors for future API work.
- Web applications save files through browser downloads. Writable-folder
  selection covers iOS, Android, and desktop.
- Desktop power support covers macOS thermal state and battery status, Linux
  battery status and thermal state, and Windows battery status. Windows has no
  thermal state: it offers applications no thermal signal short of
  administrator-only WMI zones.
- Incoming-content adapters cover Android launch intents, desktop/web file
  drops and macOS Finder document opens.

## Service contract

Each service lives in `cranpose-services` and exposes a platform registration
function plus a public accessor. Services with a meaningful cross-platform
fallback return a documented default; optional services use `Option` or a
capability field. `cranpose` facade features select platform backends. The
Android platform guide lists required manifest declarations.
