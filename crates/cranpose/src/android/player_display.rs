#![expect(
    unsafe_code,
    reason = "JNI calls into CranposeActivity for player display modes"
)]

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use jni::{
    EnvUnowned, jni_sig, jni_str,
    objects::{JClass, JValueOwned},
    sys::jint,
};

use super::{
    jni::{clear_pending_android_jni_exception, with_android_activity_env},
    services::wake_native_loop,
};
use crate::{
    DisplayModeError, PlayerDisplayCapabilities, PlayerDisplayController, PlayerDisplayMode,
    publish_player_display_mode, set_platform_player_display_controller,
};

const PIP_UNKNOWN: u8 = 0;
const PIP_UNSUPPORTED: u8 = 1;
const PIP_SUPPORTED: u8 = 2;

const MODE_NORMAL: jint = 0;
const MODE_FULLSCREEN: jint = 1;
const MODE_PICTURE_IN_PICTURE: jint = 2;

pub(crate) fn register(app: android_activity::AndroidApp) {
    set_platform_player_display_controller(Arc::new(AndroidPlayerDisplay {
        app,
        pip_support: AtomicU8::new(PIP_UNKNOWN),
    }));
}

struct AndroidPlayerDisplay {
    app: android_activity::AndroidApp,
    pip_support: AtomicU8,
}

impl AndroidPlayerDisplay {
    fn query_pip_support(&self) -> bool {
        match self.pip_support.load(Ordering::Acquire) {
            PIP_SUPPORTED => return true,
            PIP_UNSUPPORTED => return false,
            _ => {}
        }
        let supported = with_android_activity_env(&self.app, |env, activity| {
            let result = env
                .call_method(
                    &activity,
                    jni_str!("cranposeSupportsPictureInPicture"),
                    jni_sig!("()Z"),
                    &[],
                )
                .and_then(JValueOwned::z);
            match result {
                Ok(flag) => Ok(flag),
                Err(error) => {
                    clear_pending_android_jni_exception(env);
                    Err(format!("cranposeSupportsPictureInPicture failed: {error}"))
                }
            }
        })
        .unwrap_or(false);
        self.pip_support.store(
            if supported {
                PIP_SUPPORTED
            } else {
                PIP_UNSUPPORTED
            },
            Ordering::Release,
        );
        supported
    }
}

impl PlayerDisplayController for AndroidPlayerDisplay {
    fn capabilities(&self) -> PlayerDisplayCapabilities {
        PlayerDisplayCapabilities {
            fullscreen: true,
            picture_in_picture: self.query_pip_support(),
        }
    }

    fn request_mode(&self, mode: PlayerDisplayMode) -> Result<(), DisplayModeError> {
        let code = match mode {
            PlayerDisplayMode::Normal => MODE_NORMAL,
            PlayerDisplayMode::Fullscreen => MODE_FULLSCREEN,
            PlayerDisplayMode::PictureInPicture => MODE_PICTURE_IN_PICTURE,
        };
        let accepted = with_android_activity_env(&self.app, |env, activity| {
            let result = env
                .call_method(
                    &activity,
                    jni_str!("cranposeRequestPlayerDisplayMode"),
                    jni_sig!("(I)Z"),
                    &[code.into()],
                )
                .and_then(JValueOwned::z);
            match result {
                Ok(flag) => Ok(flag),
                Err(error) => {
                    clear_pending_android_jni_exception(env);
                    Err(format!("cranposeRequestPlayerDisplayMode failed: {error}"))
                }
            }
        })
        .map_err(DisplayModeError::Refused)?;
        if accepted {
            Ok(())
        } else {
            Err(DisplayModeError::Unsupported)
        }
    }
}

#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnPlayerDisplayModeChanged(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    mode: jint,
) {
    let next = match mode {
        MODE_FULLSCREEN => PlayerDisplayMode::Fullscreen,
        MODE_PICTURE_IN_PICTURE => PlayerDisplayMode::PictureInPicture,
        _ => PlayerDisplayMode::Normal,
    };
    publish_player_display_mode(next);
    wake_native_loop();
}
