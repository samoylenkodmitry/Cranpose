#![expect(
    unsafe_code,
    reason = "Objective-C messages to Apple AuthenticationServices"
)]

//! WebAuthn passkeys on iOS and macOS through `AuthenticationServices`
//! (`ASAuthorizationPlatformPublicKeyCredentialProvider` and
//! `ASAuthorizationController`), behind `cranpose_services::passkeys` and
//! `cranpose`'s `passkeys` feature.

use std::{
    cell::Cell,
    sync::{Arc, Mutex, PoisonError},
};

use cranpose_services::{
    PasskeyAssertionResponse, PasskeyAvailability, PasskeyError, PasskeyProvider,
    PasskeyRegistrationResponse, PasskeyRequest, base64url_encode, finish_passkey_assertion,
    finish_passkey_registration, parse_assertion_options, parse_registration_options,
    set_platform_passkey_provider,
};
use dispatch2::DispatchQueue;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_authentication_services::{
    ASAuthorization, ASAuthorizationController, ASAuthorizationControllerDelegate,
    ASAuthorizationControllerPresentationContextProviding, ASAuthorizationError,
    ASAuthorizationErrorDomain, ASAuthorizationPlatformPublicKeyCredentialAssertion,
    ASAuthorizationPlatformPublicKeyCredentialDescriptor,
    ASAuthorizationPlatformPublicKeyCredentialProvider,
    ASAuthorizationPlatformPublicKeyCredentialRegistration,
    ASAuthorizationPublicKeyCredentialAssertion, ASAuthorizationPublicKeyCredentialRegistration,
    ASAuthorizationRequest, ASPresentationAnchor, ASPublicKeyCredential,
};
use objc2_foundation::{NSArray, NSData, NSError, NSString};

use crate::capabilities::Backend;

#[doc(hidden)]
pub const PASSKEYS: Backend = Backend::new(|_| {
    set_platform_passkey_provider(Some(Arc::new(ApplePasskeys)));
});

#[derive(Clone, Copy)]
enum Mode {
    Register,
    Authenticate,
}

struct DelegateIvars {
    request: Cell<u64>,
    mode: Cell<Mode>,
}

struct ActiveSession {
    _controller: Retained<ASAuthorizationController>,
    _delegate: Retained<PasskeyDelegate>,
}

// SAFETY: `ActiveSession` is only created, mutated, and dropped inside
// `DispatchQueue::main()` callbacks.
unsafe impl Send for ActiveSession {}

static ACTIVE: Mutex<Option<ActiveSession>> = Mutex::new(None);

fn take_active() {
    let mut guard = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = None;
}

fn set_active(session: ActiveSession) {
    let mut guard = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = Some(session);
}

#[cfg(target_os = "macos")]
fn presentation_anchor(mtm: MainThreadMarker) -> Retained<ASPresentationAnchor> {
    use objc2_app_kit::{NSApplication, NSWindow};

    let app = NSApplication::sharedApplication(mtm);
    let window = app
        .keyWindow()
        .or_else(|| app.mainWindow())
        .or_else(|| app.windows().firstObject())
        .unwrap_or_else(|| {
            // SAFETY: creating a fallback window on the main thread when no key window is active.
            unsafe { NSWindow::new(mtm) }
        });
    Retained::into_super(Retained::into_super(window))
}

#[cfg(target_os = "ios")]
fn presentation_anchor(mtm: MainThreadMarker) -> Retained<ASPresentationAnchor> {
    use objc2_ui_kit::{UIApplication, UIWindow, UIWindowScene};

    let app = UIApplication::sharedApplication(mtm);
    for scene in &app.connectedScenes() {
        let Ok(window_scene) = scene.downcast::<UIWindowScene>() else {
            continue;
        };
        if let Some(window) = window_scene.windows().firstObject() {
            return Retained::into_super(Retained::into_super(Retained::into_super(window)));
        }
    }
    let fallback = UIWindow::new(mtm);
    Retained::into_super(Retained::into_super(Retained::into_super(fallback)))
}

fn map_error(error: &NSError) -> PasskeyError {
    // SAFETY: `ASAuthorizationErrorDomain` is an immutable framework constant.
    let domain = unsafe { ASAuthorizationErrorDomain };
    if &*error.domain() == domain {
        let code = ASAuthorizationError(error.code());
        if code == ASAuthorizationError::Canceled {
            return PasskeyError::Cancelled;
        }
        if code == ASAuthorizationError::NotHandled
            || code == ASAuthorizationError::DeviceNotConfiguredForPasskeyCreation
        {
            return PasskeyError::NoCredentials;
        }
    }
    PasskeyError::Failed(error.localizedDescription().to_string())
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposePasskeyDelegate"]
    #[ivars = DelegateIvars]
    struct PasskeyDelegate;

    unsafe impl NSObjectProtocol for PasskeyDelegate {}

    unsafe impl ASAuthorizationControllerDelegate for PasskeyDelegate {
        #[unsafe(method(authorizationController:didCompleteWithAuthorization:))]
        fn did_complete(
            &self,
            _controller: &ASAuthorizationController,
            authorization: &ASAuthorization,
        ) {
            let req = PasskeyRequest::from_id(self.ivars().request.get());
            let mode = self.ivars().mode.get();
            take_active();
            // SAFETY: `authorization.credential()` returns the completed credential object.
            let credential = unsafe { authorization.credential() };
            match mode {
                Mode::Register => {
                    let result = extract_registration(&credential);
                    finish_passkey_registration(req, result);
                }
                Mode::Authenticate => {
                    let result = extract_assertion(&credential);
                    finish_passkey_assertion(req, result);
                }
            }
        }

        #[unsafe(method(authorizationController:didCompleteWithError:))]
        fn did_fail(&self, _controller: &ASAuthorizationController, error: &NSError) {
            let req = PasskeyRequest::from_id(self.ivars().request.get());
            let mode = self.ivars().mode.get();
            take_active();
            let mapped = map_error(error);
            match mode {
                Mode::Register => finish_passkey_registration(req, Err(mapped)),
                Mode::Authenticate => finish_passkey_assertion(req, Err(mapped)),
            }
        }
    }

    #[cfg(target_os = "macos")]
    unsafe impl ASAuthorizationControllerPresentationContextProviding for PasskeyDelegate {
        #[unsafe(method_id(presentationAnchorForAuthorizationController:))]
        fn anchor(
            &self,
            _controller: &ASAuthorizationController,
        ) -> Retained<ASPresentationAnchor> {
            let mtm = MainThreadMarker::from(self);
            presentation_anchor(mtm)
        }
    }

    #[cfg(target_os = "ios")]
    unsafe impl ASAuthorizationControllerPresentationContextProviding for PasskeyDelegate {}

    #[cfg(target_os = "ios")]
    impl PasskeyDelegate {
        #[unsafe(method_id(presentationAnchorForAuthorizationController:))]
        fn anchor(
            &self,
            _controller: &ASAuthorizationController,
        ) -> Retained<ASPresentationAnchor> {
            let mtm = MainThreadMarker::from(self);
            presentation_anchor(mtm)
        }
    }
);

impl PasskeyDelegate {
    fn new(mtm: MainThreadMarker, request: PasskeyRequest, mode: Mode) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(DelegateIvars {
            request: Cell::new(request.id()),
            mode: Cell::new(mode),
        });
        // SAFETY: `NSObject::init` on freshly allocated subclass.
        unsafe { msg_send![super(this), init] }
    }
}

fn extract_registration(
    credential: &ProtocolObject<dyn objc2_authentication_services::ASAuthorizationCredential>,
) -> Result<PasskeyRegistrationResponse, PasskeyError> {
    let any_obj: &AnyObject = credential.as_ref();
    let reg = any_obj
        .downcast_ref::<ASAuthorizationPlatformPublicKeyCredentialRegistration>()
        .ok_or_else(|| {
            PasskeyError::Failed("unexpected credential type for passkey registration".to_owned())
        })?;
    // SAFETY: `reg` conforms to `ASAuthorizationPublicKeyCredentialRegistration`.
    let (raw_id_data, client_data, attestation) = unsafe {
        (
            reg.credentialID(),
            reg.rawClientDataJSON(),
            reg.rawAttestationObject(),
        )
    };
    let raw_id = raw_id_data.to_vec();
    let id = base64url_encode(&raw_id);
    let client_data_json = String::from_utf8(client_data.to_vec()).map_err(|_| {
        PasskeyError::Failed("passkey registration clientDataJSON is not valid UTF-8".to_owned())
    })?;
    let attestation_object = attestation.map_or_default(|data| data.to_vec());
    Ok(PasskeyRegistrationResponse {
        id,
        raw_id,
        client_data_json,
        attestation_object,
    })
}

fn extract_assertion(
    credential: &ProtocolObject<dyn objc2_authentication_services::ASAuthorizationCredential>,
) -> Result<PasskeyAssertionResponse, PasskeyError> {
    let any_obj: &AnyObject = credential.as_ref();
    let assertion = any_obj
        .downcast_ref::<ASAuthorizationPlatformPublicKeyCredentialAssertion>()
        .ok_or_else(|| {
            PasskeyError::Failed("unexpected credential type for passkey sign-in".to_owned())
        })?;
    // SAFETY: `assertion` conforms to `ASAuthorizationPublicKeyCredentialAssertion`.
    let (raw_id_data, client_data, auth_data, sig_data, user_id_data) = unsafe {
        (
            assertion.credentialID(),
            assertion.rawClientDataJSON(),
            assertion.rawAuthenticatorData(),
            assertion.signature(),
            assertion.userID(),
        )
    };
    let raw_id = raw_id_data.to_vec();
    let id = base64url_encode(&raw_id);
    let client_data_json = String::from_utf8(client_data.to_vec()).map_err(|_| {
        PasskeyError::Failed("passkey assertion clientDataJSON is not valid UTF-8".to_owned())
    })?;
    Ok(PasskeyAssertionResponse {
        id,
        raw_id,
        client_data_json,
        authenticator_data: auth_data.to_vec(),
        signature: sig_data.to_vec(),
        user_handle: user_id_data.to_vec(),
    })
}

fn launch_apple_authorization(
    request: PasskeyRequest,
    mode: Mode,
    build: impl FnOnce() -> Retained<ASAuthorizationRequest> + Send + 'static,
) {
    DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            let err = PasskeyError::Failed("passkey prompt requires main thread".to_owned());
            match mode {
                Mode::Register => finish_passkey_registration(request, Err(err)),
                Mode::Authenticate => finish_passkey_assertion(request, Err(err)),
            }
            return;
        };
        let base_req = build();
        // SAFETY: all arguments are valid Foundation objects on the main thread.
        let (controller, delegate) = unsafe {
            let requests = NSArray::from_retained_slice(&[base_req]);
            let controller = ASAuthorizationController::initWithAuthorizationRequests(
                ASAuthorizationController::alloc(),
                &requests,
            );
            let delegate = PasskeyDelegate::new(mtm, request, mode);
            let delegate_proto = ProtocolObject::from_ref(&*delegate);
            let anchor_proto = ProtocolObject::from_ref(&*delegate);
            controller.setDelegate(Some(delegate_proto));
            controller.setPresentationContextProvider(Some(anchor_proto));
            controller.performRequests();
            (controller, delegate)
        };
        set_active(ActiveSession {
            _controller: controller,
            _delegate: delegate,
        });
    });
}

struct ApplePasskeys;

impl PasskeyProvider for ApplePasskeys {
    fn availability(&self) -> PasskeyAvailability {
        PasskeyAvailability::Available
    }

    fn register(&self, request: PasskeyRequest, options_json: &str) {
        let Ok(parsed) = parse_registration_options(options_json)
            .inspect_err(|err| finish_passkey_registration(request, Err(err.clone())))
        else {
            return;
        };
        launch_apple_authorization(request, Mode::Register, move || {
            let rp = NSString::from_str(&parsed.rp_id);
            let challenge = NSData::with_bytes(&parsed.challenge);
            let name = NSString::from_str(&parsed.user_name);
            let user_id = NSData::with_bytes(&parsed.user_id);
            // SAFETY: valid Foundation objects constructed on the main thread.
            unsafe {
                let provider = ASAuthorizationPlatformPublicKeyCredentialProvider::initWithRelyingPartyIdentifier(
                    ASAuthorizationPlatformPublicKeyCredentialProvider::alloc(),
                    &rp,
                );
                let req = provider.createCredentialRegistrationRequestWithChallenge_name_userID(
                    &challenge, &name, &user_id,
                );
                Retained::into_super(req)
            }
        });
    }

    fn authenticate(&self, request: PasskeyRequest, options_json: &str) {
        let Ok(parsed) = parse_assertion_options(options_json)
            .inspect_err(|err| finish_passkey_assertion(request, Err(err.clone())))
        else {
            return;
        };
        launch_apple_authorization(request, Mode::Authenticate, move || {
            let rp = NSString::from_str(&parsed.rp_id);
            let challenge = NSData::with_bytes(&parsed.challenge);
            // SAFETY: valid Foundation objects constructed on the main thread.
            unsafe {
                let provider = ASAuthorizationPlatformPublicKeyCredentialProvider::initWithRelyingPartyIdentifier(
                    ASAuthorizationPlatformPublicKeyCredentialProvider::alloc(),
                    &rp,
                );
                let req = provider.createCredentialAssertionRequestWithChallenge(&challenge);
                if !parsed.allow_credential_ids.is_empty() {
                    let descriptors: Vec<
                        Retained<ASAuthorizationPlatformPublicKeyCredentialDescriptor>,
                    > = parsed
                        .allow_credential_ids
                        .iter()
                        .map(|cred_id| {
                            let data = NSData::with_bytes(cred_id);
                            ASAuthorizationPlatformPublicKeyCredentialDescriptor::initWithCredentialID(
                                ASAuthorizationPlatformPublicKeyCredentialDescriptor::alloc(),
                                &data,
                            )
                        })
                        .collect();
                    let allowed = NSArray::from_retained_slice(&descriptors);
                    req.setAllowedCredentials(&allowed);
                }
                Retained::into_super(req)
            }
        });
    }
}
