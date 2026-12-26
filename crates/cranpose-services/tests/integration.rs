mod app_info_integration;
mod app_services_integration;
mod audio_haptics_integration;
mod capability_state_integration;
mod clipboard_service;
mod composition_support;
mod content_resolution;
mod content_work_bounds;
mod device_motion_integration;
mod drag_and_drop_service;
mod file_preferences_regressions;
mod hook_caller_identity;
mod host_messages_delivery;
mod http_client_integration;
#[cfg(all(target_os = "linux", feature = "http-native"))]
mod http_exit_during_request;
#[cfg(all(feature = "image-loading", feature = "http-native"))]
mod image_loading_integration;
mod incoming_share_delivery;
mod launch_args_integration;
mod launcher_integration;
mod lifecycle_steps;
mod linux_video_integration;
mod media_captures_integration;
mod media_foundation_integration;
mod media_integration;
mod media_support;
mod network_request_integration;
mod opened_links_delivery;
mod persistence_regressions;
mod player_integration;
mod player_pool_cache_integration;
mod power_integration;
mod saver_forms;
mod screen_capture_integration;
mod split_access_units_integration;
mod theme_integration;
#[cfg(target_vendor = "apple")]
mod undeclared_services;
mod uri_handler_integration;
mod video_decoder_integration;
mod video_toolbox_integration;
mod windowless_command;

mod folder_media_reference;
mod folder_streaming;
mod webdav;
mod week_integration;
