// The backends that the services link by themselves on Android, and what the
// `cranpose` crate shares with them: the application's context, the present
// activity and the calls into the Java classes of the framework.
mod context;
mod documents;
pub(crate) mod file_picker;
mod folder_walk;
mod java_class;
mod requests;
pub(crate) mod writable_folder;

pub use context::{AndroidContext, context, install_activity, install_context};
pub(crate) use documents::resolve;
pub use documents::{content_uri_length, open_content_uri};
pub use file_picker::record_recoverable_pick;
pub use java_class::{
    CachedClass, CachedStaticMethod, clear_pending_android_jni_exception, decode_jni_string,
    jni_failure, map_jni_error, nullable_string,
};
