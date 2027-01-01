//! The desktop shell owns a per-application COM class on the UI thread.
//! Windows can start the executable with no notification data on its command line.
#![expect(
    unsafe_code,
    reason = "Win32 COM registration and the native toast callback ABI"
)]

mod registration;

pub(super) const LAUNCH: &str = "--cranpose-notification";

use std::{
    ffi::c_void,
    sync::{PoisonError, Weak},
};

use windows::{
    Win32::{
        Foundation::{CLASS_E_NOAGGREGATION, E_INVALIDARG, E_POINTER, RPC_E_CHANGED_MODE},
        System::Com::{
            CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoInitializeEx, CoRegisterClassObject,
            CoRevokeClassObject, CoUninitialize, IClassFactory, IClassFactory_Impl,
            REGCLS_MULTIPLEUSE,
        },
        UI::Notifications::{
            INotificationActivationCallback, INotificationActivationCallback_Impl,
            NOTIFICATION_USER_INPUT_DATA,
        },
    },
    core::{BOOL, GUID, IUnknown, Interface, PCWSTR, Ref, Result, implement},
};

use super::{Visible, content::INPUT, routes};

struct Apartment {
    initialized: bool,
}

impl Apartment {
    fn enter() -> Result<Self> {
        // SAFETY: The UI thread pumps messages. If it already uses a different
        // apartment, keep that one and leave its lifetime to its owner.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr != RPC_E_CHANGED_MODE {
            hr.ok()?;
        }
        Ok(Self {
            initialized: hr.is_ok(),
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: Thread-local guard balances this thread's successful call.
            unsafe { CoUninitialize() };
        }
    }
}

pub(crate) struct Server {
    id: String,
    cookie: u32,
    _apartment: Apartment,
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: Only this thread owns the registration and its COM guard.
        let _ = unsafe { CoRevokeClassObject(self.cookie) };
    }
}

pub(super) fn register(id: &str, visible: Weak<Visible>) -> Result<()> {
    crate::thread_state::with(|state| {
        let slot = &state.toast_server;
        if let Some(server) = slot.get() {
            return if server.id == id {
                Ok(())
            } else {
                Err(E_INVALIDARG.into())
            };
        }
        let apartment = Apartment::enter()?;
        let class = registration::identity(id)?;
        let factory: IClassFactory = Factory {
            id: id.to_owned(),
            visible,
        }
        .into();
        // SAFETY: COM takes a reference to the factory until Server is dropped.
        let cookie = unsafe {
            CoRegisterClassObject(&class, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)?
        };
        let server = Server {
            id: id.to_owned(),
            cookie,
            _apartment: apartment,
        };
        registration::install(id, class)?;
        slot.set(server).map_err(|_| E_INVALIDARG.into())
    })
}

#[implement(IClassFactory)]
struct Factory {
    id: String,
    visible: Weak<Visible>,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        output: *mut *mut c_void,
    ) -> Result<()> {
        if output.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: COM provides a writable result slot even on failure.
        unsafe { output.write(std::ptr::null_mut()) };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let callback: INotificationActivationCallback = Callback {
            id: self.id.clone(),
            visible: Weak::clone(&self.visible),
        }
        .into();
        // SAFETY: The caller supplies an IID and an interface pointer slot.
        // QueryInterface adds the caller's reference on success.
        unsafe { callback.query(iid, output).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        // The desktop application owns the lifetime of the server.
        Ok(())
    }
}

#[implement(INotificationActivationCallback)]
struct Callback {
    id: String,
    visible: Weak<Visible>,
}

impl INotificationActivationCallback_Impl for Callback_Impl {
    fn Activate(
        &self,
        app: &PCWSTR,
        args: &PCWSTR,
        data: *const NOTIFICATION_USER_INPUT_DATA,
        count: u32,
    ) -> Result<()> {
        if app.is_null() || args.is_null() || count > 1 || (count != 0 && data.is_null()) {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: Activate lends NUL-terminated UTF-16 strings for this call.
        let (app, args) = unsafe { (app.to_string(), args.to_string()) };
        if app.as_deref().ok() != Some(self.id.as_str()) {
            return Err(E_INVALIDARG.into());
        }
        let args = args.map_err(|_| E_INVALIDARG)?;
        let text = if count == 1 {
            // SAFETY: The ABI supplies one item per input. Cranpose declares
            // at most one editor, and both string pointers are borrowed.
            let input = unsafe { &*data };
            if input.Key.is_null() || input.Value.is_null() {
                return Err(E_INVALIDARG.into());
            }
            // SAFETY: As above. Copy before returning control to Windows.
            let (key, value) = unsafe { (input.Key.to_string(), input.Value.to_string()) };
            if key.as_deref().ok() != Some(INPUT) {
                return Err(E_INVALIDARG.into());
            }
            Some(value.map_err(|_| E_INVALIDARG)?)
        } else {
            None
        };
        // The shell can use COM even if the process that posted this alert
        // is still running. Release only the matching instance of the toast.
        if let Some(visible) = self.visible.upgrade()
            && let Some(argument) = args.split(':').next()
            && let Some((key, _)) = argument.split_once('.')
        {
            let mut entries = visible.lock().unwrap_or_else(PoisonError::into_inner);
            if entries.get(key).and_then(|entry| entry.route.as_deref()) == Some(argument) {
                let removed = entries.remove(key);
                drop(entries);
                drop(removed);
            }
        }
        routes::activate(&args, text);
        Ok(())
    }
}
