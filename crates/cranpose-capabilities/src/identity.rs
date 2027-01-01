//! Services that verify identity or read personal device context:
//! device unlock, platform passkeys, contacts, and geographic location.

use crate::Service;

// What an identity or personal-context service asks of a device.
pub(crate) struct IdentityUse {
    pub(crate) name: &'static str,
    pub(crate) permissions: &'static [&'static str],
    pub(crate) apple_key: Option<&'static str>,
}

const DEVICE_AUTH: IdentityUse = IdentityUse {
    name: "device-auth",
    // Android 9 and older ask with the screen lock alone, which needs no permission.
    permissions: &["android.permission.USE_BIOMETRIC"],
    // Face ID shows it the first time; Touch ID and the passcode need no sentence.
    apple_key: Some("NSFaceIDUsageDescription"),
};

const PASSKEYS: IdentityUse = IdentityUse {
    name: "passkeys",
    permissions: &[],
    apple_key: None,
};

const CALL_UI: IdentityUse = IdentityUse {
    name: "call-ui",
    permissions: &["android.permission.MANAGE_OWN_CALLS"],
    apple_key: None,
};

const CONTACTS: IdentityUse = IdentityUse {
    name: "contacts",
    permissions: &["android.permission.READ_CONTACTS"],
    apple_key: Some("NSContactsUsageDescription"),
};

const LOCATION: IdentityUse = IdentityUse {
    name: "location",
    permissions: &[
        "android.permission.ACCESS_COARSE_LOCATION",
        "android.permission.ACCESS_FINE_LOCATION",
    ],
    apple_key: Some("NSLocationWhenInUseUsageDescription"),
};

pub(crate) const fn of(service: Service) -> &'static IdentityUse {
    match service {
        Service::Passkeys => &PASSKEYS,
        Service::CallUi => &CALL_UI,
        Service::Contacts => &CONTACTS,
        Service::Location => &LOCATION,
        _ => &DEVICE_AUTH,
    }
}
