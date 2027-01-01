use std::{
    io::{self, ErrorKind, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket as StdUdpSocketImpl},
    sync::Arc,
    thread,
};

#[cfg(any(feature = "udp-events", feature = "tcp-events"))]
mod readiness;

use parking_lot::Mutex;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};

use super::{
    DnsLookup, DnsLookupHandle, SocketError, SocketProvider, TcpConnection, TcpStreamHandle,
    UdpSocket, UdpSocketHandle,
};

/// Default [`SocketProvider`] backed by non-blocking `std::net` and `socket2`
/// sockets, with off-thread DNS resolution.
pub struct StdSocketProvider;

impl SocketProvider for StdSocketProvider {
    fn resolve(&self, host: &str, port: u16) -> Result<DnsLookupHandle, SocketError> {
        if host.is_empty() {
            return Err(SocketError::InvalidAddress("empty hostname".to_owned()));
        }
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(DnsLookupHandle::new(StdDnsLookup {
                state: Arc::new(Mutex::new(DnsState::Ready(Ok(vec![SocketAddr::new(
                    ip, port,
                )])))),
            }));
        }
        let state = Arc::new(Mutex::new(DnsState::Pending));
        let worker_state = Arc::clone(&state);
        let host_owned = host.to_owned();
        thread::Builder::new()
            .name("cranpose-dns".to_owned())
            .spawn(move || {
                let result = (host_owned.as_str(), port)
                    .to_socket_addrs()
                    .map(Iterator::collect::<Vec<_>>)
                    .map_err(|err| SocketError::DnsFailed(err.to_string()))
                    .and_then(|addrs| {
                        if addrs.is_empty() {
                            Err(SocketError::DnsFailed(format!(
                                "no addresses resolved for {host_owned}:{port}"
                            )))
                        } else {
                            Ok(addrs)
                        }
                    });
                *worker_state.lock() = DnsState::Ready(result);
            })?;
        Ok(DnsLookupHandle::new(StdDnsLookup { state }))
    }

    fn connect_tcp(&self, addr: SocketAddr) -> Result<TcpStreamHandle, SocketError> {
        let domain = Domain::for_address(addr);
        let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
        socket.set_nonblocking(true)?;
        socket.set_tcp_nodelay(true)?;
        let connected = match socket.connect(&SockAddr::from(addr)) {
            Ok(()) => true,
            Err(err) if is_in_progress(&err) => false,
            Err(err) => return Err(SocketError::ConnectFailed(err.to_string())),
        };
        let stream: TcpStream = socket.into();
        #[cfg(feature = "tcp-events")]
        let stream = mio::net::TcpStream::from_std(stream);
        let peer = connected.then_some(addr);
        Ok(TcpStreamHandle::new(StdTcpConnection {
            #[cfg(feature = "tcp-events")]
            readiness: None,
            stream,
            connected,
            peer,
        }))
    }

    fn bind_routed_udp(&self, peer: SocketAddr) -> Result<UdpSocketHandle, SocketError> {
        let wildcard = match peer {
            SocketAddr::V4(_) => IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
            SocketAddr::V6(_) => IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
        };
        let route = StdUdpSocketImpl::bind(SocketAddr::new(wildcard, 0))?;
        route.connect(peer)?;
        let mut local = route.local_addr()?;
        local.set_port(0);
        self.bind_udp(local)
    }

    fn bind_udp(&self, bind: SocketAddr) -> Result<UdpSocketHandle, SocketError> {
        let socket = StdUdpSocketImpl::bind(bind)?;
        socket.set_nonblocking(true)?;
        #[cfg(feature = "udp-events")]
        let socket = mio::net::UdpSocket::from_std(socket);
        Ok(UdpSocketHandle::new(StdUdpSocket {
            socket,
            #[cfg(feature = "udp-events")]
            readiness: None,
        }))
    }
}

enum DnsState {
    Pending,
    Ready(Result<Vec<SocketAddr>, SocketError>),
}

struct StdDnsLookup {
    state: Arc<Mutex<DnsState>>,
}

impl DnsLookup for StdDnsLookup {
    fn poll(&mut self) -> Result<Option<Vec<SocketAddr>>, SocketError> {
        match &*self.state.lock() {
            DnsState::Pending => Ok(None),
            DnsState::Ready(Ok(addrs)) => Ok(Some(addrs.clone())),
            DnsState::Ready(Err(err)) => Err(err.clone()),
        }
    }
}

struct StdTcpConnection {
    #[cfg(feature = "tcp-events")]
    readiness: Option<readiness::Subscription>,
    #[cfg(feature = "tcp-events")]
    stream: mio::net::TcpStream,
    #[cfg(not(feature = "tcp-events"))]
    stream: TcpStream,
    connected: bool,
    peer: Option<SocketAddr>,
}

impl StdTcpConnection {
    fn ensure_connected(&mut self) -> Result<(), SocketError> {
        if !self.connected && !self.poll_connect()? {
            return Err(SocketError::WouldBlock);
        }
        Ok(())
    }
}

impl TcpConnection for StdTcpConnection {
    #[cfg(feature = "tcp-events")]
    fn on_ready(&mut self, listener: super::SocketReadyListener) -> Result<(), SocketError> {
        readiness::subscribe(
            &mut self.readiness,
            &mut self.stream,
            mio::Interest::READABLE | mio::Interest::WRITABLE,
            listener,
        )
    }

    fn poll_connect(&mut self) -> Result<bool, SocketError> {
        if self.connected {
            return Ok(true);
        }
        if let Some(err) = self.stream.take_error()? {
            return Err(SocketError::ConnectFailed(err.to_string()));
        }
        match self.stream.peer_addr() {
            Ok(addr) => {
                self.connected = true;
                self.peer = Some(addr);
                Ok(true)
            }
            Err(err) if err.kind() == ErrorKind::NotConnected || is_in_progress(&err) => Ok(false),
            Err(err) => {
                if let Some(so_err) = self.stream.take_error()? {
                    return Err(SocketError::ConnectFailed(so_err.to_string()));
                }
                Err(SocketError::ConnectFailed(err.to_string()))
            }
        }
    }

    fn try_read(&mut self, buf: &mut [u8]) -> Result<usize, SocketError> {
        self.ensure_connected()?;
        loop {
            match self.stream.read(buf) {
                Ok(read) => return Ok(read),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    fn try_write(&mut self, data: &[u8]) -> Result<usize, SocketError> {
        self.ensure_connected()?;
        loop {
            match self.stream.write(data) {
                Ok(written) => return Ok(written),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    fn flush(&mut self) -> Result<(), SocketError> {
        self.ensure_connected()?;
        loop {
            match self.stream.flush() {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    fn shutdown(&mut self) -> Result<(), SocketError> {
        match self.stream.shutdown(Shutdown::Both) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotConnected => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    fn peer_addr(&self) -> Option<SocketAddr> {
        self.peer
    }
}

struct StdUdpSocket {
    #[cfg(feature = "udp-events")]
    readiness: Option<readiness::Subscription>,
    #[cfg(feature = "udp-events")]
    socket: mio::net::UdpSocket,
    #[cfg(not(feature = "udp-events"))]
    socket: StdUdpSocketImpl,
}

impl UdpSocket for StdUdpSocket {
    #[cfg(feature = "udp-events")]
    fn on_readable(&mut self, listener: super::UdpReadListener) -> Result<(), SocketError> {
        readiness::subscribe(
            &mut self.readiness,
            &mut self.socket,
            mio::Interest::READABLE,
            listener,
        )
    }

    fn try_send_to(&mut self, data: &[u8], addr: SocketAddr) -> Result<usize, SocketError> {
        loop {
            match self.socket.send_to(data, addr) {
                Ok(sent) => return Ok(sent),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    fn try_recv_from(&mut self, buf: &mut [u8]) -> Result<(usize, SocketAddr), SocketError> {
        loop {
            match self.socket.recv_from(buf) {
                Ok(packet) => return Ok(packet),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    fn local_addr(&self) -> Option<SocketAddr> {
        self.socket.local_addr().ok()
    }
}

fn is_in_progress(err: &io::Error) -> bool {
    if err.kind() == ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(unix)]
    {
        if matches!(
            rustix::io::Errno::from_io_error(err),
            Some(
                rustix::io::Errno::INPROGRESS
                    | rustix::io::Errno::ALREADY
                    | rustix::io::Errno::AGAIN
            )
        ) {
            return true;
        }
    }
    #[cfg(windows)]
    {
        if matches!(err.raw_os_error(), Some(10035..=10037)) {
            return true;
        }
    }
    false
}
