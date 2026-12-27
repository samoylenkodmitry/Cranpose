use std::{
    ffi::OsStr,
    io,
    os::{
        linux::net::SocketAddrExt,
        unix::{
            ffi::OsStrExt,
            net::{SocketAddr, UnixStream},
        },
    },
};

pub(crate) struct BusAddress(String);

impl BusAddress {
    pub(crate) fn new(address: impl Into<String>) -> Self {
        Self(address.into())
    }

    pub(crate) fn session() -> Self {
        Self::of("DBUS_SESSION_BUS_ADDRESS").unwrap_or_else(|| {
            let folder = read("XDG_RUNTIME_DIR").unwrap_or_default();
            Self(format!("unix:path={folder}/bus"))
        })
    }

    pub(crate) fn system() -> Self {
        Self::of("DBUS_SYSTEM_BUS_ADDRESS")
            .unwrap_or_else(|| Self("unix:path=/run/dbus/system_bus_socket".to_owned()))
    }

    pub(crate) fn of(variable: &str) -> Option<Self> {
        read(variable).map(Self)
    }

    pub(super) fn connect(&self) -> io::Result<UnixStream> {
        let mut failure = io::Error::new(
            io::ErrorKind::Unsupported,
            format!("no Unix socket in the bus address {:?}", self.0),
        );
        for socket in self.0.split(';').filter_map(socket_address) {
            match socket.and_then(|socket| UnixStream::connect_addr(&socket)) {
                Ok(stream) => return Ok(stream),
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the desktop names its buses in the environment"
)]
fn read(variable: &str) -> Option<String> {
    std::env::var(variable)
        .ok()
        .filter(|value| !value.is_empty())
}

fn socket_address(address: &str) -> Option<io::Result<SocketAddr>> {
    let pairs = address.trim().strip_prefix("unix:")?;
    pairs.split(',').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        let value = unescaped(value);
        match key {
            "path" => Some(SocketAddr::from_pathname(OsStr::from_bytes(&value))),
            "abstract" => Some(SocketAddr::from_abstract_name(&value)),
            _ => None,
        }
    })
}

// An address writes a byte outside a small set as `%` and two digits.
fn unescaped(value: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let [byte, after @ ..] = rest {
        let escaped = (*byte == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        bytes.push(escaped.unwrap_or(*byte));
        rest = if escaped.is_some() {
            &after[2..]
        } else {
            after
        };
    }
    bytes
}
