#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

#[cfg(test)]
use cranpose_core::{Composition, MemoryApplier, location_key};

pub mod accessibility_options;
pub mod accessibility_state;
pub mod app_badge;
pub mod app_icon;
pub mod app_info;
pub mod app_update;
pub mod async_io;
pub mod audio;
pub mod background;
pub mod blob_store;
pub mod browser_history;
pub mod bundled_assets;
pub mod call_ui;
pub mod camera;
pub mod clipboard;
pub mod clock;
mod composition_locals;
pub mod contacts;
pub mod content;
mod webdav;
pub use webdav::WebDavFolder;
pub mod device_auth;
pub mod device_info;
pub mod device_motion;
pub mod drag_and_drop;
mod durable_save;
pub mod entropy;
pub mod external_surface;
pub mod file_picker;
#[cfg(not(target_arch = "wasm32"))]
pub mod github_release_updater;
pub mod haptics;
pub mod heart_rate;
#[cfg(not(target_arch = "wasm32"))]
mod helper_process;
pub mod home_shortcut;
pub mod host;
pub mod host_messages;
mod host_source;
pub mod host_surface;
/// HTTP requests, downloads and the client that sends them.
pub mod http;
mod http_registry;
#[cfg(feature = "image-loading")]
pub mod image_loading;
pub mod image_picker;
mod inbox;
pub mod incoming_share;
pub mod launch_args;
pub mod launcher;
pub mod location;
pub mod media;
pub mod media_captures;
pub mod media_route;
mod media_source;
mod media_uri;
pub mod memory_pressure;
mod microphone_action;
pub mod microphone_permission;
pub mod microphone_standby;
#[cfg(all(not(target_arch = "wasm32"), feature = "http-native"))]
mod native_http_client;
pub mod navigation;
pub mod network_request;
pub mod network_status;
pub mod notification_actions;
mod notification_clip;
pub mod notifier;
pub mod opened_links;
pub mod passkeys;
mod passkeys_wire;
#[cfg(not(target_arch = "wasm32"))]
pub mod peer;
pub mod player;
pub mod power;
pub mod preferences;
pub mod purchases;
pub mod push;
#[cfg(feature = "qr")]
pub mod qr;
mod registry;
mod retain;
pub mod screen_capture;
pub mod screen_privacy;
pub mod screens;
pub mod share_sheet;
pub mod sockets;
pub mod speech;
#[cfg(feature = "storage-space")]
pub mod storage;
pub mod system_bars;
/// The light or dark appearance of the operating system.
pub mod theme;
mod thread_state;
/// Opening a URI, such as a web link, in the application the platform picks for it.
pub mod uri_handler;
pub mod video_decoder;
pub mod video_encoder;
pub mod wearable;
pub mod wearable_framed;
#[cfg(all(target_arch = "wasm32", feature = "web-services"))]
mod web;
pub mod week;
pub mod writable_folder;

pub use accessibility_options::{
    AccessibilityOptions, ProvideAccessibilityOptions, local_accessibility_options,
    platform_accessibility_options, set_platform_accessibility_options,
};
pub use accessibility_state::{
    AccessibilityState, ProvideAccessibilityState, local_accessibility_state,
    platform_accessibility_state, set_platform_accessibility_state,
};
pub use app_badge::{
    AppBadgeBackend, AppBadgeBackendRef, AppBadgeCount, app_badge_count, app_badge_supported,
    clear_app_badge, clear_platform_app_badge, set_app_badge_count, set_platform_app_badge,
};
pub use app_icon::{
    AppIconBackend, AppIconBackendRef, AppIconError, AppIconObserver, AppIconOutcome, AppIconState,
    active_app_icon, app_icon_state, app_icon_supported, available_app_icons,
    clear_platform_app_icon, observe_app_icon, publish_app_icon_state, rememberAppIconState,
    reset_app_icon, set_app_icon, set_platform_app_icon,
};
pub use app_info::{
    AppInfo, AppInfoRef, app_info, build_version, clear_platform_app_info, set_platform_app_info,
    version_name,
};
#[cfg(not(target_arch = "wasm32"))]
pub use app_update::enable_default_github_app_updater;
pub use app_update::{
    AppUpdateCapabilities, AppUpdateError, AppUpdateObserver, AppUpdateStatus, AppUpdater,
    AppUpdaterRef, DigestAlgorithm, DigestVerifier, GitHubReleaseUpdate, PackageDigest,
    UpdatePackage, app_update_capabilities, app_update_checks_supported, app_update_status,
    app_updates_supported, check_for_app_update, clear_platform_app_updater, install_app_update,
    observe_app_update_status, set_app_update_status, set_platform_app_updater, sha256_hex,
    verify_package,
};
pub use async_io::{ChunkChannel, ChunkNext, ChunkStream, MAX_PENDING_CHUNKS, Signal, SignalWait};
pub use audio::{
    AudioBus, AudioClip, AudioError, AudioListener, AudioPlayer, AudioPlayerRef,
    DistanceAttenuation, Emitter, EmitterId, EmitterReading, MAX_EMITTERS, NoopAudioPlayer,
    OutputLevels, OutputTap, PlaybackParams, ProvideAudio, SoundBank, SoundBankEntry,
    SoundBankFailure, SoundId, SoundSpec, SpatialScene, VoiceId, clear_platform_audio,
    default_audio, local_audio, rememberSoundBank, set_platform_audio,
};
pub use background::{
    BackgroundActivity, BackgroundActivityRef, BackgroundWork, BackgroundWorkLease,
    acquire_background_work, background_active, background_activity,
    clear_platform_background_activity, set_platform_background_activity,
};
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "hermit"),
    not(target_os = "zkvm")
))]
pub use blob_store::FileBlobStore;
pub use blob_store::{
    BlobStore, BlobStoreError, BlobStoreRef, blob_store, clear_platform_blob_store,
    set_platform_blob_store,
};
pub use browser_history::{
    BrowserHistory, BrowserHistoryObserver, BrowserHistoryRef, browser_history,
    clear_platform_browser_history, set_platform_browser_history,
};
#[cfg(not(target_arch = "wasm32"))]
pub use bundled_assets::{
    BundledAssetEntry, BundledAssetInstallOutcome, BundledAssetInstallSpec,
    install_bundled_asset_set,
};
pub use bundled_assets::{
    BundledAssetError, BundledAssetReader, BundledAssets, BundledAssetsRef, StreamingAssetReader,
    bundled_assets, clear_platform_bundled_assets, set_platform_bundled_assets,
};
pub use call_ui::{
    CallMuteState, CallUiBackend, CallUiBackendRef, CallUiDescriptor, CallUiEndReason, CallUiError,
    CallUiEvent, CallUiMedia, CallUiObserver, call_ui_supported, drain_call_ui_events,
    observe_call_ui_events, publish_call_ui_event, rememberCallUiEvents, report_call_connected,
    report_call_ended, report_incoming_call, report_outgoing_call, set_call_ui_muted,
    set_platform_call_ui,
};
pub use camera::{
    Camera, CameraError, CameraFrame, CameraLens, CameraLenses, CameraObserver, CameraRef,
    CameraSession, CameraState, CameraStill, FlashMode, FrameFormat, LensFacing, UprightRgba,
    camera, camera_lenses, camera_state, camera_supported, capture_camera_still,
    clear_platform_camera, dropped_camera_frames, latest_camera_frame, observe_camera_frames,
    observe_camera_lenses, observe_camera_state, observe_camera_stills, publish_camera_frame,
    publish_camera_lenses, publish_camera_state, publish_camera_still, record_dropped_camera_frame,
    rememberCameraFrames, rememberCameraLenses, rememberCameraState, rememberCameraStills,
    request_camera_still, set_platform_camera, start_camera, stop_camera,
};
pub use clipboard::{
    ClipboardBackend, ClipboardBackendRef, ClipboardCapabilities, ClipboardData, ClipboardError,
    ClipboardImage, ClipboardObserver, ClipboardWriteData, clear_platform_clipboard_service,
    clipboard_capabilities, has_clipboard_paste_observers, observe_clipboard_pastes,
    publish_clipboard_paste, read_clipboard, rememberClipboardPastes, request_clipboard_paste,
    rich_clipboard_supported, set_platform_clipboard_service, write_clipboard,
};
pub use clock::{
    ClockProvider, ClockProviderRef, LocalTimeResolution, clear_platform_clock, format_utc_offset,
    local_utc_offset_secs, local_utc_offset_secs_now, monotonic_nanos, resolve_local_time,
    set_platform_clock, unix_time_ms, unix_time_secs, utc_to_local_secs,
};
pub use contacts::{
    ContactsError, ContactsPermission, ContactsProvider, ContactsProviderRef, ContactsReader,
    ContactsSnapshot, ContactsStatus, ContactsWatch, DeviceContact, clear_platform_contacts,
    contacts_available, contacts_permission, contacts_snapshot, observe_contacts, publish_contacts,
    publish_contacts_permission, refresh_contacts, rememberDeviceContacts,
    request_contacts_permission, set_platform_contacts,
};
#[cfg(not(target_arch = "wasm32"))]
pub use content::{
    BlockingSink, FileContent, FileFolder, FileSink, copy_content, file_content, file_folder,
    open_threaded, read_full, run_threaded, threaded_sink,
};
pub use content::{
    BytesContent, Content, ContentChannel, ContentEntry, ContentError, ContentFolder,
    ContentFolderRef, ContentFuture, ContentHandle, ContentMetadata, ContentReader,
    ContentReaderRef, ContentResolver, ContentResolverRef, ContentSink, ContentSinkRef,
    ContentStream, ContentStreamRef, DEFAULT_CHUNK_LEN, ReadyFolder,
    clear_platform_content_resolver, collect_stream, drain_reader, folder_files, percent_decode,
    percent_decode_lossy, resolve_content, set_platform_content_resolver, write_all,
};
pub use device_auth::{
    DeviceAuthAvailability, DeviceAuthFuture, DeviceAuthOutcome, DeviceAuthRequest,
    DeviceAuthenticator, authenticate_device_owner, device_auth_availability, finish_device_auth,
    rememberDeviceAuthAvailability, set_platform_device_authenticator,
};
pub use device_info::{
    DeviceInfo, DeviceInfoRef, clear_platform_device_info, device_info, release_free_memory,
    set_platform_device_info,
};
pub use device_motion::{
    DeviceMotion, DeviceMotionError, DeviceMotionLease, DeviceMotionPermission, DeviceMotionSensor,
    DeviceMotionSensorRef, DeviceMotionStatus, DeviceMotionStatusObserver, DisplayRotation,
    MotionClock, MotionConfig, MotionRate, MotionReference, MotionSample, Quaternion,
    clear_platform_device_motion, device_motion_available, device_motion_display_rotation,
    device_motion_interrupted, device_motion_now_ns, device_motion_permission,
    device_motion_status, latest_device_motion, observe_device_motion_status,
    publish_device_motion, publish_device_motion_permission, rememberDeviceMotion,
    rememberDeviceMotionSample, request_device_motion_permission, set_platform_device_motion,
    start_device_motion,
};
pub use drag_and_drop::{
    DragAndDropBackend, DragAndDropBackendRef, DragAndDropCapabilities, DragAndDropError,
    DragAndDropObserver, DragAndDropServiceEvent, DragDataKind, DragHover, DragOperation,
    DragPosition, DroppedData, OutgoingDragData, OutgoingDragItem, clear_drag_and_drop_events,
    clear_platform_drag_and_drop, drag_and_drop_capabilities, drag_and_drop_hover,
    drag_and_drop_supported, observe_drag_and_drop_drops, observe_drag_and_drop_events,
    observe_drag_and_drop_hover, publish_drag_and_drop_event, rememberDragAndDropDrops,
    rememberDragAndDropEvents, rememberDragAndDropHover, set_platform_drag_and_drop,
    start_drag_and_drop,
};
pub use durable_save::SaveableRegistration;
pub use entropy::{
    EntropyError, EntropyProvider, EntropyProviderRef, clear_platform_entropy, fill_random,
    set_platform_entropy,
};
pub use external_surface::ExternalSurface;
pub use file_picker::{
    ExportCheck, FileFilter, FilePicker, FilePickerError, FilePickerOptions, FilePickerRef,
    PickerFuture, ProvideFilePicker, RecoveredPick, SaveDocumentRequest,
    clear_platform_file_picker, default_file_picker, local_file_picker, set_platform_file_picker,
};
#[cfg(not(target_arch = "wasm32"))]
pub use github_release_updater::GitHubAppUpdater;
pub use haptics::{
    HapticEffect, HapticError, HapticFeedback, HapticPattern, Haptics, HapticsRef, ProvideHaptics,
    clear_platform_haptics, default_haptics, local_haptics, set_platform_haptics,
};
pub use heart_rate::{
    HeartRate, HeartRateError, HeartRateMonitor, HeartRateMonitorRef, HeartRatePermission,
    HeartRateReader, HeartRateStatus, clear_platform_heart_rate, heart_rate, heart_rate_available,
    heart_rate_permission, observe_heart_rate, publish_heart_rate, publish_heart_rate_permission,
    rememberHeartRate, request_heart_rate_permission, set_platform_heart_rate,
};
#[cfg(not(target_arch = "wasm32"))]
pub use helper_process::windowless_command;
pub use home_shortcut::{
    HomeShortcutBackend, HomeShortcutBackendRef, HomeShortcutError, HomeShortcutOutcome,
    HomeShortcutRequest, clear_platform_home_shortcut, home_shortcut_supported, pin_home_shortcut,
    set_platform_home_shortcut,
};
pub use host::{
    DEFAULT_DURABLE_SAVE_DEADLINE, DurableSaveEffect, DurableSaveError, DurableSaveOutcome,
    DurableSaveRegistration, HostController, HostControllerRef, LifecycleEvent, LifecycleObserver,
    LifecycleState, PlatformDirectories, PlatformDirectoryError, ProvideLifecycle,
    advance_lifecycle, application_directories, application_id, background_app,
    clear_application_id, clear_host_controller, current_lifecycle_state, dispatch_lifecycle,
    dispatch_lifecycle_state, durable_save_deadline, exit_app, host_controller,
    local_lifecycle_state, observe_lifecycle, register_durable_save, register_preference_save,
    rememberLifecycleEvents, rememberLifecycleState, run_durable_saves, set_application_id,
    set_host_controller, set_keep_screen_on, window_lifecycle_state,
};
pub use host_messages::{
    HostMessage, HostMessageObserver, clear_host_messages, clear_host_outbox, install_host_outbox,
    observe_host_messages, publish_host_message, rememberHostMessages, send_to_host,
};
pub use host_surface::{
    HostSurface, HostSurfaceObserver, HostSurfaceRef, HostSurfaceSize, ResizeRefused,
    clear_platform_host_surface, host_surface, host_surface_size, observe_host_surface_size,
    publish_host_surface_size, rememberHostSurfaceSize, request_host_surface_size,
    set_platform_host_surface,
};
pub use http::{
    BytesBody, CancelTransfer, HttpBody, HttpBodyRef, HttpClient, HttpClientRef, HttpControl,
    HttpError, HttpFuture, HttpMethod, HttpProgress, HttpRequest, HttpResponse, ProgressHandler,
    StubAnswer, StubHttpClient, default_http_client, http_body_ref, local_http_client,
    map_ordered_concurrent,
};
#[cfg(not(target_arch = "wasm32"))]
pub use http::{PlatformDownloader, downloaded_length, set_platform_downloader};
pub use http_registry::{clear_platform_http_client, set_platform_http_client};
#[cfg(feature = "image-loading")]
pub use image_loading::{
    GifPlayback, ImageCacheLimits, ImageLoadError, ImageLoadState, ImageLoader, ImageRequest,
    image_loader, rememberAsyncImage, rememberGifImage,
};
pub use image_picker::{
    IMAGE_EXTENSIONS, ImagePicker, ImagePickerError, ImagePickerRef, ImageSource,
    ProvideImagePicker, clear_platform_image_picker, default_image_picker, local_image_picker,
    set_platform_image_picker,
};
pub use inbox::InboxObserver;
pub use incoming_share::{
    IncomingContent, IncomingSource, clear_incoming_content, observe_incoming_content,
    publish_incoming_content, rememberIncomingContent, rememberIncomingShares,
};
pub use launch_args::{
    LaunchArgValue, LaunchArgs, LaunchArgsRef, ProvideLaunchArgs, clear_platform_launch_args,
    is_debuggable, isDebuggable, launch_args, launch_args_from_command_line, local_launch_args,
    set_platform_launch_args,
};
pub use launcher::{
    ExportFileLauncher, LauncherResult, OpenFileLauncher, OpenFilesLauncher, OpenFolderLauncher,
    SaveDocumentLauncher, WritableFolderLauncher, clear_launcher_state, rememberExportFileLauncher,
    rememberOpenFileLauncher, rememberOpenFilesLauncher, rememberOpenFolderLauncher,
    rememberSaveDocumentLauncher, rememberWritableFolderLauncher,
};
pub use location::{
    LocationAccuracy, LocationError, LocationFix, LocationPermission, LocationProvider,
    LocationProviderRef, LocationReader, LocationReading, LocationStatus, clear_platform_location,
    location, location_available, location_permission, observe_location, publish_location,
    publish_location_permission, rememberLocation, request_location_permission,
    set_platform_location,
};
pub use media::{
    AudioFocus, ClippingConfiguration, DUCKED_GAIN, EqualizerBand, EqualizerSettings, MediaArtwork,
    MediaByteSource, MediaByteSourceRef, MediaCapabilities, MediaCommand, MediaError, MediaItem,
    MediaMetadata, MediaObserver, MediaPlayer, MediaPlayerRef, MediaSamples, MediaSourceHandle,
    MediaSourceOpener, MediaSourceOpenerRef, OCTAVE_BAND_CENTERS_HZ, PlaybackProgress,
    PlaybackState, SubtitleConfiguration, audio_focus, clear_platform_media_player,
    clear_platform_media_source_opener, current_media_item, dropped_media_samples,
    latest_media_samples, media_capabilities, media_equalizer, media_equalizer_bands,
    media_playback_supported, media_player, media_volume, observe_audio_focus,
    observe_media_commands, observe_media_metadata, observe_media_samples,
    observe_playback_progress, observe_playback_state, octave_equalizer_bands, open_media,
    open_media_source, path_from_uri, pause_media, play_media, playback_progress, playback_state,
    probe_media_duration, publish_audio_focus, publish_media_command, publish_media_samples,
    publish_playback_progress, publish_playback_state, record_dropped_media_samples,
    rememberAudioFocus, rememberMediaCommands, rememberMediaSamples, rememberPlaybackProgress,
    rememberPlaybackState, seek_media, seek_media_fraction, set_media_analysis_enabled,
    set_media_balance, set_media_equalizer, set_media_looping, set_media_metadata, set_media_speed,
    set_media_volume, set_platform_media_player, set_platform_media_source_opener, stop_media,
    toggle_media, uri_for_path,
};
pub use media_captures::{
    MediaCaptureEntry, MediaCaptureError, MediaCaptureKind, MediaCapturePermission, MediaCaptures,
    MediaCapturesRef, clear_platform_media_captures, list_media_captures,
    media_captures_permission, media_captures_permission_changes, open_media_captures_settings,
    publish_media_captures_permission, read_media_capture_chunk, request_media_captures_permission,
    set_platform_media_captures,
};
pub use media_route::{
    MediaRoute, MediaRouteBackend, MediaRouteBackendRef, MediaRouteError, MediaRouteKind,
    MediaRouteObserver, MediaRouteState, clear_platform_media_route, media_route_picker_supported,
    media_route_state, observe_media_routes, publish_media_route_state, rememberMediaRouteState,
    select_media_route, set_platform_media_route, show_media_route_picker,
};
pub use memory_pressure::{
    MemoryPressure, MemoryPressureObserver, observe_memory_pressure, publish_memory_pressure,
    rememberMemoryPressure,
};
pub use microphone_action::{MicrophoneAction, rememberMicrophoneAction};
pub use microphone_permission::{
    MicrophoneAccess, MicrophonePermission, MicrophonePermissionObserver, PreparedMicrophone,
    microphone_permission, observe_microphone_permission, open_microphone_settings,
    prepare_microphone, publish_microphone_permission, rememberMicrophonePermission,
    rememberMicrophonePermissionEvents, request_microphone_permission,
    set_platform_microphone_access,
};
pub use microphone_standby::{
    MicrophoneStandby, MicrophoneStandbyLease, StandbyNotice, hold_microphone_standby,
    microphone_standby_available, microphone_standby_stopped, on_microphone_standby_stop,
    set_microphone_standby_notice, set_platform_microphone_standby,
};
pub use navigation::{
    BackEdge, BackEvent, BackGesture, BackHandler, BackRequestObserver, PredictiveBackHandler,
    back_interception_enabled, exit_requested, observe_back_requests, push_back_gesture,
    push_back_request, request_exit, set_back_interception, take_back_requests, take_exit_request,
};
#[cfg(any(unix, windows))]
pub use network_request::SocketHandle;
pub use network_request::{
    LinkSpeed, Network, NetworkHandle, NetworkReach, NetworkRequest, NetworkRequestId,
    NetworkRequestState, NetworkRequester, NetworkRequesterRef, NetworkTransport, RequestedNetwork,
    clear_platform_network_requester, publish_network_request_state, request_network,
    set_platform_network_requester,
};
pub use network_status::{
    Connectivity, Metering, NetworkMonitor, NetworkMonitorRef, NetworkStatus,
    clear_platform_network_monitor, network_monitor, network_status, set_platform_network_monitor,
};
pub use notification_actions::{
    NotificationAction, NotificationCategory, NotificationInput, NotificationResponse,
    NotificationSound, clear_notification_responses, notification_categories,
    observe_notification_responses, publish_notification_response, rememberNotificationResponses,
    set_notification_categories,
};
pub use notification_clip::NotificationClip;
#[cfg(all(
    feature = "notifier-native",
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
pub use notifier::desktop_notifier;
pub use notifier::{
    Notifier, NotifierRef, NotifyRequest, ProvideNotifier, clear_platform_notifier,
    default_notifier, local_notifier, publish_notification_permission,
    rememberNotificationsAllowed, set_platform_notifier,
};
pub use opened_links::{
    clear_opened_links, observe_opened_links, publish_opened_link, rememberOpenedLinks,
};
pub use passkeys::{
    ParsedAssertionOptions, ParsedRegistrationOptions, PasskeyAssertionFuture,
    PasskeyAssertionResponse, PasskeyAvailability, PasskeyError, PasskeyProvider,
    PasskeyRegistrationFuture, PasskeyRegistrationResponse, PasskeyRequest, authenticate_passkey,
    base64url_decode, base64url_encode, finish_passkey_assertion, finish_passkey_registration,
    parse_assertion_options, parse_assertion_response_json, parse_registration_options,
    parse_registration_response_json, passkey_availability, register_passkey,
    rememberPasskeyAvailability, set_platform_passkey_provider,
};
#[cfg(not(target_arch = "wasm32"))]
pub use peer::{
    ByteSource, BytesSource, FetchResult, PeerError, PeerServer, SourceResolver, content_length,
    fetch_range, fetch_to_writer,
};
pub use player::{
    AbrVariant, AudioRole, AvailableCommands, Cue, CueAlignment, CueGroup, DashAdaptationSet,
    DashManifest, DashRepresentation, DashSegment, FrameTiming, HlsMasterPlaylist,
    HlsMediaPlaylist, HlsRendition, HlsRenditionType, HlsSegment, HlsVariant, LIP_SYNC_TOLERANCE,
    LoadControl, ManifestError, MasterClock, MediaCache, MediaCacheError, MediaCacheStats,
    MediaDemand, MediaDownload, MediaProperties, PlaybackParameters, Player, PlayerBackend,
    PlayerBackendFactory, PlayerBuilder, PlayerCapabilities, PlayerCommand, PlayerError,
    PlayerEvent, PlayerId, PlayerObserver, PlayerPool, PlayerPoolConfig, PlayerPriority,
    PlayerSink, PlayerState, PositionDiscontinuityReason, ProgressiveMedia, RepeatMode,
    SubtitleTrack, TrackEntry, TrackFormat, TrackGroup, TrackSelectionOverride,
    TrackSelectionParameters, TrackType, Tracks, VideoContainer, VideoSize, WrongPartLength,
    clear_platform_player_factory, parse_dash_mpd, parse_hls_master, parse_hls_media, parse_srt,
    parse_subtitles, parse_webvtt, platform_player_factory, player_capabilities, rememberIsLoading,
    rememberIsPlaying, rememberPlayerError, rememberPlayerEvents, rememberPlayerState,
    select_abr_variant, set_platform_player_factory,
};
pub use power::{
    BatteryStatus, PowerCapabilities, PowerMonitor, PowerMonitorRef, PowerObserverRegistration,
    PowerReading, PowerState, ThermalState, clear_platform_power_monitor, observe_power_state,
    power_capabilities, power_monitor, power_state, publish_power_state, rememberPowerState,
    set_platform_power_monitor,
};
#[cfg(all(target_arch = "wasm32", feature = "preferences-web"))]
pub use preferences::BrowserPreferences;
#[cfg(not(target_arch = "wasm32"))]
pub use preferences::FilePreferences;
pub use preferences::{
    MemoryPreferences, PreferencesError, PreferencesRef, PreferencesStore, ProvideSaveableScope,
    SaveableScope, SaveableStorage, Saver, clear_platform_preferences, preferences,
    rememberSaveable, set_platform_preferences,
};
pub use purchases::{
    Product, PurchaseEvent, Purchases, PurchasesRef, StoreObserver, StorePhase, StoreState,
    clear_platform_purchases, note_store_news, observe_store_news, purchases,
    rememberPurchaseEvents, rememberStoreState, set_platform_purchases, store_available,
    store_state,
};
pub use push::{
    PushPayload, PushPlatform, PushProvider, PushProviderRef, PushToken,
    clear_platform_push_provider, clear_push_payloads, observe_push_payloads,
    observe_push_token_changes, publish_push_payload, publish_push_token_change, push_provider,
    push_token, request_push_registration, set_platform_push_provider,
};
#[cfg(feature = "qr")]
pub use qr::{
    QrCode, QrMatrix, decode_qr_luma, decode_qr_rgb, decode_qr_rgba, rememberCameraQrCodes,
    scan_camera_frame,
};
pub use retain::retain;
pub use screen_capture::{
    ScreenCapture, ScreenCaptureConfig, ScreenCaptureError, ScreenCaptureEvent, ScreenCaptureKind,
    ScreenCaptureRef, ScreenCaptureState, ScreenFrame, ScreenFrameObserver,
    clear_platform_screen_capture, clear_screen_frame, drain_screen_capture_events,
    latest_screen_frame, observe_screen_frames, publish_screen_capture_event, publish_screen_frame,
    rememberScreenCaptureEvents, rememberScreenFrames, screen_capture_changes,
    screen_capture_state, screen_capture_stream_supported, screen_capture_supported,
    set_platform_screen_capture, start_screen_capture_recording, start_screen_capture_stream,
    stop_screen_capture_recording, stop_screen_capture_stream, take_screen_capture_screenshot,
};
pub use screen_privacy::{
    ProtectScreenCapture, ScreenPrivacyBackend, ScreenPrivacyBackendRef, ScreenProtectionLease,
    ScreenshotEvent, ScreenshotObserver, acquire_screen_protection, clear_platform_screen_privacy,
    is_screen_capture_protected, observe_screenshots, publish_screenshot_event,
    rememberScreenshotEvents, screen_capture_protection_supported, screenshot_detection_supported,
    set_platform_screen_privacy,
};
pub use screens::{
    Screen, ScreenId, Screens, clear_platform_screens, screens, set_platform_screens,
};
pub use share_sheet::{
    ProvideShareSheet, ShareContent, ShareError, ShareSheet, ShareSheetRef,
    clear_platform_share_sheet, default_share_sheet, local_share_sheet, set_platform_share_sheet,
};
#[cfg(all(any(unix, windows), not(target_os = "hermit"), not(target_os = "zkvm")))]
pub use sockets::StdSocketProvider;
pub use sockets::{
    DnsLookup, DnsLookupHandle, SocketError, SocketProvider, SocketProviderRef,
    SocketReadyListener, TcpConnection, TcpStreamHandle, UdpReadListener, UdpSocket,
    UdpSocketHandle, clear_platform_sockets, set_platform_sockets, sockets,
};
pub use speech::{
    SpeechAvailability, SpeechBackend, SpeechBackendRef, SpeechError, SpeechEvent, SpeechObserver,
    SpeechOnDevicePreference, SpeechPartialMode, SpeechRequest, SpeechSession,
    cancel_speech_recognition, clear_platform_speech, drain_speech_events, observe_speech_events,
    publish_speech_event, rememberSpeechEvents, set_platform_speech, speech_availability,
    speech_supported, start_speech_recognition, stop_speech_recognition,
};
#[cfg(feature = "storage-space")]
pub use storage::{StorageSpace, StorageSpaceRef, available_storage, set_platform_storage_space};
pub use system_bars::{
    SystemBarAppearance, SystemBarIcons, ThemeSystemBarAppearance, system_bar_icons,
};
pub use theme::{
    ProvideSystemTheme, SystemTheme, clear_platform_system_theme, default_system_theme,
    isSystemInDarkTheme, known_system_theme, local_system_theme, set_platform_system_theme,
};
pub use uri_handler::{
    ExternalBrowser, ProvideUriHandler, UriHandler, UriHandlerError, UriHandlerRef,
    available_external_browsers, clear_platform_uri_handler, default_uri_handler,
    local_uri_handler, open_system_default_uri, open_uri_in_browser, set_platform_uri_handler,
    validate_browser_id, validate_external_uri, validate_web_uri,
};
#[cfg(all(feature = "video-web", target_arch = "wasm32", target_os = "unknown"))]
pub use video_decoder::WebVideoSource;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use video_decoder::video_frame_from_pixel_buffer_ptr;
pub use video_decoder::{
    AccessUnit, ChromaLocation, ColorPrimaries, ColorRange, ColorTransfer, CropRect, DecodeOrder,
    DecodedFrames, DecoderCapabilities, DecoderCapabilitySource, DecoderConfig, DecoderError,
    DecoderOutput, DecoderStats, FrameInfo, FrameProducer, VideoCodec, VideoColorInfo,
    VideoDecoder, VideoFrame, VideoRotation, set_platform_decoder_capabilities, split_access_units,
};
#[cfg(target_os = "windows")]
pub use video_decoder::{
    D3d11FrameDescriptor, D3d11SurfaceExporter, DxgiPixelFormat, DxgiSharedFrame,
};
#[cfg(target_os = "linux")]
pub use video_decoder::{
    DmaBufFrame, DmaBufPlane, LinuxFrameMemory, LinuxPixelFormat, SoftwareBiPlanarPlanes,
};
pub use video_encoder::{
    EncodeFrame, EncodedUnit, EncoderConfig, EncoderError, EncoderInputFormat, KeyframeRequest,
    VideoEncoder,
};
pub use wearable::{
    WearableError, WearableEvent, WearableLink, WearablePeer, WearableReceiver, WearableStream,
    open_on_wearable_peer, open_wearable_stream, publish_wearable_event, send_wearable_message,
    set_platform_wearable_link, set_wearable_receiver, wearable_peers,
};
pub use wearable_framed::{Delivery, FramedWearableLink, WearableTransport};
#[cfg(all(target_arch = "wasm32", feature = "web-services"))]
#[doc(hidden)]
pub use web::media_element;
pub use week::{DayOfWeek, first_day_of_week, local_first_day_of_week, refresh_first_day_of_week};
pub use writable_folder::{
    FolderEntry, FolderError, FolderReader, FolderWriter, WritableFolderStore,
    WritableFolderStoreRef, open_writable_folder, set_writable_folder_store_factory,
};

#[cfg(test)]
pub(crate) type TestComposition = Composition<MemoryApplier>;

#[cfg(test)]
pub(crate) fn test_scratch_dir(tag: &str) -> std::path::PathBuf {
    cranpose_core::test_scratch_dir(env!("CARGO_MANIFEST_DIR"), tag)
}

#[cfg(test)]
pub(crate) fn run_test_composition(build: impl FnMut()) -> TestComposition {
    let mut composition = Composition::new(MemoryApplier::new());
    composition
        .render(location_key(file!(), line!(), column!()), build)
        .expect("initial render succeeds");
    composition
}

/// What a composable read while a test composition ran once, or `None` when
/// the read never ran.
#[cfg(test)]
pub(crate) fn captured_in_composition<T: Copy + 'static>(
    read: impl Fn() -> T + 'static,
) -> Option<T> {
    let captured = std::rc::Rc::new(std::cell::Cell::new(None));
    let sink = std::rc::Rc::clone(&captured);
    run_test_composition(move || sink.set(Some(read())));
    captured.get()
}
