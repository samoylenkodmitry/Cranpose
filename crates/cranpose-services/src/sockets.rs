//! Non-blocking TCP, UDP, and asynchronous DNS sockets for applications.
//!
//! Applications open network connections through [`sockets`] so the same code
//! runs on native operating systems, browsers, and bare-metal hosts without
//! target-specific branches. Desktop and mobile targets default to
//! [`StdSocketProvider`]; browsers and CranOS install a host implementation via
//! [`set_platform_sockets`].

use std::{
    io::{self, ErrorKind},
    net::SocketAddr,
    sync::{Arc, OnceLock},
};

use crate::registry::ServiceRegistry;

#[cfg(all(any(unix, windows), not(target_os = "hermit"), not(target_os = "zkvm")))]
mod std_sockets;

#[cfg(all(any(unix, windows), not(target_os = "hermit"), not(target_os = "zkvm")))]
pub use std_sockets::StdSocketProvider;

/// Errors returned by [`SocketProvider`] and its handles.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum SocketError {
    /// The non-blocking operation cannot make progress yet.
    #[error("socket operation would block")]
    WouldBlock,
    /// Hostname resolution failed.
    #[error("DNS lookup failed: {0}")]
    DnsFailed(String),
    /// Connecting a TCP socket to its peer failed.
    #[error("TCP connect failed: {0}")]
    ConnectFailed(String),
    /// An underlying socket I/O error occurred.
    #[error("socket I/O failed: {0}")]
    Io(String),
    /// The operation timed out.
    #[error("socket operation timed out")]
    TimedOut,
    /// The socket has been closed or reset by the peer.
    #[error("socket is closed")]
    Closed,
    /// No socket backend is available on this platform.
    #[error("sockets are not supported on this platform")]
    Unsupported,
    /// The supplied hostname or socket address was invalid.
    #[error("invalid socket address: {0}")]
    InvalidAddress(String),
}

impl From<io::Error> for SocketError {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            ErrorKind::WouldBlock => Self::WouldBlock,
            ErrorKind::TimedOut => Self::TimedOut,
            ErrorKind::NotConnected
            | ErrorKind::BrokenPipe
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::UnexpectedEof => Self::Closed,
            _ => Self::Io(err.to_string()),
        }
    }
}

/// An in-flight asynchronous DNS lookup.
pub trait DnsLookup: Send {
    /// Polls lookup completion. Returns `Ok(None)` while still pending, or
    /// `Ok(Some(addrs))` once resolved.
    fn poll(&mut self) -> Result<Option<Vec<SocketAddr>>, SocketError>;
}

/// Opaque handle owning a [`DnsLookup`].
pub struct DnsLookupHandle {
    inner: Box<dyn DnsLookup>,
}

impl DnsLookupHandle {
    /// Wraps a backend [`DnsLookup`] implementation.
    pub fn new(inner: impl DnsLookup + 'static) -> Self {
        Self {
            inner: Box::new(inner),
        }
    }

    /// Polls lookup completion. Returns `Ok(None)` while still pending.
    pub fn poll(&mut self) -> Result<Option<Vec<SocketAddr>>, SocketError> {
        self.inner.poll()
    }
}

/// A non-blocking TCP stream connection.
pub trait TcpConnection: Send {
    /// Registers a wakeup for connection completion, reads, writes and closure.
    /// Implementations without readiness support return [`SocketError::Unsupported`].
    fn on_ready(&mut self, _listener: SocketReadyListener) -> Result<(), SocketError> {
        Err(SocketError::Unsupported)
    }

    /// Advances the connection handshake. Returns `Ok(false)` while still
    /// connecting and `Ok(true)` once connected.
    fn poll_connect(&mut self) -> Result<bool, SocketError>;

    /// Reads available bytes into `buf`. Returns `Err(SocketError::WouldBlock)`
    /// when no data is ready and `Ok(0)` on clean EOF.
    fn try_read(&mut self, buf: &mut [u8]) -> Result<usize, SocketError>;

    /// Writes bytes from `data`. Returns `Err(SocketError::WouldBlock)` when
    /// the send buffer is full.
    fn try_write(&mut self, data: &[u8]) -> Result<usize, SocketError>;

    /// Flushes any buffered outbound bytes.
    fn flush(&mut self) -> Result<(), SocketError>;

    /// Shuts down both directions of the connection.
    fn shutdown(&mut self) -> Result<(), SocketError>;

    /// Returns the connected peer address, if known.
    fn peer_addr(&self) -> Option<SocketAddr>;
}

/// Opaque handle owning a [`TcpConnection`].
pub struct TcpStreamHandle {
    inner: Box<dyn TcpConnection>,
}

impl TcpStreamHandle {
    /// Wraps a backend [`TcpConnection`] implementation.
    pub fn new(inner: impl TcpConnection + 'static) -> Self {
        Self {
            inner: Box::new(inner),
        }
    }

    /// Advances the connection handshake. Returns `Ok(false)` while still
    /// connecting and `Ok(true)` once connected.
    pub fn poll_connect(&mut self) -> Result<bool, SocketError> {
        self.inner.poll_connect()
    }

    /// Registers one edge-triggered listener for the lifetime of this stream.
    /// The native backend requires the `tcp-events` feature. A signal means
    /// connection, read or write progress may be possible. It can also mean EOF.
    ///
    /// Register before the first I/O attempt. The callback should wake the owner
    /// without blocking. The owner rechecks the connection and drains pending
    /// work until [`SocketError::WouldBlock`]. Signals may coalesce. Dropping the
    /// stream cancels registration. A callback already in progress may finish.
    pub fn on_ready(
        &mut self,
        callback: impl Fn(Result<(), SocketError>) + Send + 'static,
    ) -> Result<(), SocketError> {
        self.inner.on_ready(SocketReadyListener::new(callback))
    }

    /// Reads available bytes into `buf`. Returns `Err(SocketError::WouldBlock)`
    /// when no data is ready and `Ok(0)` on clean EOF.
    pub fn try_read(&mut self, buf: &mut [u8]) -> Result<usize, SocketError> {
        self.inner.try_read(buf)
    }

    /// Writes bytes from `data`. Returns `Err(SocketError::WouldBlock)` when
    /// the send buffer is full.
    pub fn try_write(&mut self, data: &[u8]) -> Result<usize, SocketError> {
        self.inner.try_write(data)
    }

    /// Flushes any buffered outbound bytes.
    pub fn flush(&mut self) -> Result<(), SocketError> {
        self.inner.flush()
    }

    /// Shuts down both directions of the connection.
    pub fn shutdown(&mut self) -> Result<(), SocketError> {
        self.inner.shutdown()
    }

    /// Returns the connected peer address, if known.
    pub fn peer_addr(&self) -> Option<SocketAddr> {
        self.inner.peer_addr()
    }
}

/// Wakeup callback for a socket that may be ready for I/O.
pub struct SocketReadyListener(Box<dyn Fn(Result<(), SocketError>) + Send>);

/// A readiness listener for incoming datagrams.
pub type UdpReadListener = SocketReadyListener;

impl SocketReadyListener {
    /// Wraps a callback that wakes the socket owner.
    pub fn new(callback: impl Fn(Result<(), SocketError>) + Send + 'static) -> Self {
        Self(Box::new(callback))
    }

    /// Signals possible I/O progress or a terminal failure of the event source.
    pub fn notify(&self, event: Result<(), SocketError>) {
        (self.0)(event);
    }
}

/// A non-blocking UDP socket.
pub trait UdpSocket: Send {
    /// Registers a listener for the lifetime of this socket.
    fn on_readable(&mut self, _listener: UdpReadListener) -> Result<(), SocketError> {
        Err(SocketError::Unsupported)
    }

    /// Sends a datagram to `addr`. Returns `Err(SocketError::WouldBlock)` when
    /// the socket cannot accept the datagram yet.
    fn try_send_to(&mut self, data: &[u8], addr: SocketAddr) -> Result<usize, SocketError>;

    /// Receives a datagram into `buf` along with its sender address. Returns
    /// `Err(SocketError::WouldBlock)` when no datagram is ready.
    fn try_recv_from(&mut self, buf: &mut [u8]) -> Result<(usize, SocketAddr), SocketError>;

    /// Returns the local bound socket address, if known.
    fn local_addr(&self) -> Option<SocketAddr>;
}

/// Opaque handle owning a [`UdpSocket`].
pub struct UdpSocketHandle {
    inner: Box<dyn UdpSocket>,
}

impl UdpSocketHandle {
    /// Registers one edge-triggered callback. Native sockets need the `udp-events` feature.
    /// The callback should wake the owner, which must drain the socket until
    /// [`SocketError::WouldBlock`]. Signals may coalesce or arrive without data.
    /// Dropping the socket cancels the subscription. An in-flight callback may finish.
    pub fn on_readable(
        &mut self,
        callback: impl Fn(Result<(), SocketError>) + Send + 'static,
    ) -> Result<(), SocketError> {
        self.inner.on_readable(UdpReadListener::new(callback))
    }

    /// Wraps a backend [`UdpSocket`] implementation.
    pub fn new(inner: impl UdpSocket + 'static) -> Self {
        Self {
            inner: Box::new(inner),
        }
    }

    /// Sends a datagram to `addr`. Returns `Err(SocketError::WouldBlock)` when
    /// the socket cannot accept the datagram yet.
    pub fn try_send_to(&mut self, data: &[u8], addr: SocketAddr) -> Result<usize, SocketError> {
        self.inner.try_send_to(data, addr)
    }

    /// Receives a datagram into `buf` along with its sender address. Returns
    /// `Err(SocketError::WouldBlock)` when no datagram is ready.
    pub fn try_recv_from(&mut self, buf: &mut [u8]) -> Result<(usize, SocketAddr), SocketError> {
        self.inner.try_recv_from(buf)
    }

    /// Returns the local bound socket address, if known.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.inner.local_addr()
    }
}

/// Platform provider creating non-blocking DNS lookups, TCP streams, and UDP
/// sockets.
pub trait SocketProvider: Send + Sync {
    /// Starts resolving `host:port` without blocking the caller.
    fn resolve(&self, host: &str, port: u16) -> Result<DnsLookupHandle, SocketError>;

    /// Starts a non-blocking TCP connection to `addr`.
    fn connect_tcp(&self, addr: SocketAddr) -> Result<TcpStreamHandle, SocketError>;

    /// Binds a non-blocking UDP socket to `bind`.
    fn bind_udp(&self, bind: SocketAddr) -> Result<UdpSocketHandle, SocketError>;

    /// Binds an unconnected socket to a concrete local address for the route to `peer`.
    /// The provider sends no datagrams during address selection.
    fn bind_routed_udp(&self, _peer: SocketAddr) -> Result<UdpSocketHandle, SocketError> {
        Err(SocketError::Unsupported)
    }
}

/// Shared handle to a [`SocketProvider`].
pub type SocketProviderRef = Arc<dyn SocketProvider>;

static PLATFORM_SOCKETS: ServiceRegistry<dyn SocketProvider> = ServiceRegistry::new();

/// Installs the platform socket provider, replacing any previous one.
pub fn set_platform_sockets(provider: SocketProviderRef) {
    PLATFORM_SOCKETS.set(provider);
}

/// Removes any installed platform socket provider (tests and teardown).
pub fn clear_platform_sockets() {
    PLATFORM_SOCKETS.clear();
}

/// Returns the active socket provider: the installed platform backend, or the
/// default backend for this target.
pub fn sockets() -> SocketProviderRef {
    if let Some(provider) = PLATFORM_SOCKETS.get() {
        return provider;
    }
    default_sockets()
}

#[cfg(all(any(unix, windows), not(target_os = "hermit"), not(target_os = "zkvm")))]
fn default_sockets() -> SocketProviderRef {
    static DEFAULT: OnceLock<SocketProviderRef> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| Arc::new(StdSocketProvider) as SocketProviderRef))
}

#[cfg(not(all(any(unix, windows), not(target_os = "hermit"), not(target_os = "zkvm"))))]
fn default_sockets() -> SocketProviderRef {
    static DEFAULT: OnceLock<SocketProviderRef> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| Arc::new(UnsupportedSocketProvider) as SocketProviderRef))
}

#[cfg(not(all(any(unix, windows), not(target_os = "hermit"), not(target_os = "zkvm"))))]
struct UnsupportedSocketProvider;

#[cfg(not(all(any(unix, windows), not(target_os = "hermit"), not(target_os = "zkvm"))))]
impl SocketProvider for UnsupportedSocketProvider {
    fn resolve(&self, _host: &str, _port: u16) -> Result<DnsLookupHandle, SocketError> {
        Err(SocketError::Unsupported)
    }

    fn connect_tcp(&self, _addr: SocketAddr) -> Result<TcpStreamHandle, SocketError> {
        Err(SocketError::Unsupported)
    }

    fn bind_udp(&self, _bind: SocketAddr) -> Result<UdpSocketHandle, SocketError> {
        Err(SocketError::Unsupported)
    }
}
