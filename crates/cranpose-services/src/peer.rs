//! Local-network peer streaming for Cranpose apps.
//!
//! One app instance **serves** byte ranges of content it can read (files,
//! `content://` documents, …) over plain HTTP on the LAN; another instance
//! **fetches** them. This is the transport for peer-to-peer media sharing — e.g.
//! one player streaming another player's library on the same network, with no
//! server, no cloud, and no account.
//!
//! The transport is deliberately the portable half: [`PeerServer`] and
//! [`fetch_range`] are pure `std::net` and work the same on desktop, Android,
//! and iOS. The *non*-portable pieces — LAN discovery (mDNS/NSD/Bonjour) and the
//! Android keep-alive foreground service — live elsewhere; this module only
//! moves bytes once you know an address.
//!
//! ## Model
//!
//! The app supplies a [`SourceResolver`]: given an opaque **handle** (a string
//! the app chose when it shared something), return a [`ByteSource`] or `None`.
//! The server only ever serves handles the resolver recognizes, so it is **not**
//! an open file server — an app exposes exactly what it decided to share. Every
//! request must carry the shared `Bearer` token established out-of-band (e.g. by
//! a pairing step), so a stray device on the LAN cannot read anything.
//!
//! `GET /track/{handle}` with an optional `Range: bytes=START-END` header
//! returns `200`/`206` with the bytes; `401` without the token; `404` for an
//! unknown handle.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

const MAX_ACTIVE_CONNECTIONS: usize = 64;
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_COUNT: usize = 64;
const MAX_FETCH_RANGE_BYTES: u64 = 64 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Errors from peer serving or fetching.
#[derive(thiserror::Error, Debug)]
pub enum PeerError {
    /// The token was missing or wrong.
    #[error("peer request was not authorized")]
    Unauthorized,
    /// No source is registered for the requested handle.
    #[error("peer handle not found")]
    NotFound,
    /// The peer returned an unexpected HTTP status.
    #[error("peer returned HTTP {0}")]
    Status(u16),
    /// A malformed request/response or other protocol error.
    #[error("peer protocol error: {0}")]
    Protocol(String),
    /// An underlying I/O failure.
    #[error("{0}")]
    Io(String),
}

impl From<std::io::Error> for PeerError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// Random-access source of bytes the app is willing to serve.
///
/// Implementations are `Send + Sync` so the server can read from a worker
/// thread. A non-seekable backing store (e.g. a streamed `content://` document)
/// should spool internally so `read_at` still answers arbitrary offsets.
pub trait ByteSource: Send + Sync {
    /// Total length in bytes, if known. `None` disables `Range` responses.
    fn len(&self) -> Option<u64>;

    /// Reads up to `buf.len()` bytes starting at `offset`; returns the number
    /// read (`0` at end of source).
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize>;

    /// Whether the source is empty. Provided for the `clippy::len_without_is_empty` lint.
    fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }
}

/// In-memory [`ByteSource`] backed by a byte buffer. Handy for small payloads
/// and tests.
pub struct BytesSource {
    bytes: Vec<u8>,
}

impl BytesSource {
    /// Creates a source that serves `bytes`.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
}

impl ByteSource for BytesSource {
    fn len(&self) -> Option<u64> {
        Some(self.bytes.len() as u64)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let offset = offset.min(self.bytes.len() as u64) as usize;
        let available = &self.bytes[offset..];
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        Ok(n)
    }
}

/// Resolves a shared handle to its [`ByteSource`], or `None` if not shared.
pub type SourceResolver = Arc<dyn Fn(&str) -> Option<Arc<dyn ByteSource>> + Send + Sync>;

/// A running peer server. Dropping it stops accepting new connections.
pub struct PeerServer {
    addr: SocketAddr,
    running: Arc<AtomicBool>,
}

struct ConnectionSlot {
    active: Arc<AtomicUsize>,
}

impl ConnectionSlot {
    fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        let mut current = active.load(Ordering::Acquire);
        loop {
            if current >= MAX_ACTIVE_CONNECTIONS {
                return None;
            }
            match active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: Arc::clone(active),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn wake_addr(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V4(v4) if v4.ip().is_unspecified() => {
            SocketAddr::from(([127, 0, 0, 1], v4.port()))
        }
        SocketAddr::V6(v6) if v6.ip().is_unspecified() => {
            SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], v6.port()))
        }
        other => other,
    }
}

impl PeerServer {
    /// Binds `bind_addr` (e.g. `"0.0.0.0:0"` for an OS-chosen port) and serves
    /// shared sources, authorizing every request against `token`.
    pub fn start(
        bind_addr: impl ToSocketAddrs,
        token: impl Into<String>,
        resolver: SourceResolver,
    ) -> Result<Self, PeerError> {
        let listener = TcpListener::bind(bind_addr)?;
        let addr = listener.local_addr()?;
        let running = Arc::new(AtomicBool::new(true));
        let active = Arc::new(AtomicUsize::new(0));
        let token = token.into();

        let loop_running = Arc::clone(&running);
        std::thread::Builder::new()
            .name("cranpose-peer".to_string())
            .spawn(move || {
                for stream in listener.incoming() {
                    if !loop_running.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { continue };
                    let Some(slot) = ConnectionSlot::try_acquire(&active) else {
                        drop(stream.set_nonblocking(true));
                        drop(write_status(&mut stream, 503, "Service Unavailable"));
                        continue;
                    };
                    let token = token.clone();
                    let resolver = Arc::clone(&resolver);
                    drop(
                        std::thread::Builder::new()
                            .name("cranpose-peer-conn".to_string())
                            .spawn(move || {
                                let _slot = slot;
                                drop(handle_connection(stream, &token, &resolver));
                            }),
                    );
                }
            })
            .map_err(|error| PeerError::Io(error.to_string()))?;

        Ok(Self { addr, running })
    }

    /// The bound address (use its `port()` to advertise).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The bound port.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }
}

impl Drop for PeerServer {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        drop(TcpStream::connect(wake_addr(self.addr)));
    }
}

enum ReadLineError {
    TooLong,
    InvalidUtf8,
    Io(std::io::Error),
}

fn read_line_bounded(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> Result<Option<String>, ReadLineError> {
    let mut bytes = Vec::new();
    loop {
        let buf = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(ReadLineError::Io(err)),
        };
        if buf.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if bytes.len() + take > max_bytes {
                return Err(ReadLineError::TooLong);
            }
            bytes.extend_from_slice(&buf[..take]);
            reader.consume(take);
            break;
        }
        let len = buf.len();
        if bytes.len() + len > max_bytes {
            return Err(ReadLineError::TooLong);
        }
        bytes.extend_from_slice(buf);
        reader.consume(len);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| ReadLineError::InvalidUtf8)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let len = a.len().max(b.len());
    for i in 0..len {
        let lhs = a.get(i).copied().unwrap_or(0);
        let rhs = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(lhs ^ rhs);
    }
    diff == 0
}

struct RequestHeaders {
    authorization: Option<String>,
    range: Option<(u64, Option<u64>)>,
}

enum HeaderParseOutcome {
    Parsed(RequestHeaders),
    Reject(u16, &'static str),
}

fn read_request_headers(reader: &mut impl BufRead) -> Result<HeaderParseOutcome, PeerError> {
    let mut authorization = None;
    let mut range = None;
    let mut header_count = 0usize;
    loop {
        let line = match read_line_bounded(reader, MAX_HEADER_LINE_BYTES) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(ReadLineError::TooLong) => {
                return Ok(HeaderParseOutcome::Reject(
                    431,
                    "Request Header Fields Too Large",
                ));
            }
            Err(ReadLineError::InvalidUtf8) => {
                return Ok(HeaderParseOutcome::Reject(400, "Bad Request"));
            }
            Err(ReadLineError::Io(err)) => return Err(err.into()),
        };
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADER_COUNT {
            return Ok(HeaderParseOutcome::Reject(
                431,
                "Request Header Fields Too Large",
            ));
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "authorization" => authorization = Some(value.to_string()),
                "range" => range = parse_range_header(value),
                _ => {}
            }
        }
    }
    Ok(HeaderParseOutcome::Parsed(RequestHeaders {
        authorization,
        range,
    }))
}

fn handle_connection(
    mut stream: TcpStream,
    token: &str,
    resolver: &SourceResolver,
) -> Result<(), PeerError> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut reader = BufReader::new(stream.try_clone()?);

    let request_line = match read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES) {
        Ok(Some(line)) => line,
        Ok(None) => return Ok(()),
        Err(ReadLineError::TooLong) => return write_status(&mut stream, 414, "URI Too Long"),
        Err(ReadLineError::InvalidUtf8) => return write_status(&mut stream, 400, "Bad Request"),
        Err(ReadLineError::Io(err)) => return Err(err.into()),
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let headers = match read_request_headers(&mut reader)? {
        HeaderParseOutcome::Parsed(headers) => headers,
        HeaderParseOutcome::Reject(code, reason) => return write_status(&mut stream, code, reason),
    };

    if method != "GET" {
        return write_status(&mut stream, 405, "Method Not Allowed");
    }
    let authorized = headers
        .authorization
        .as_deref()
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|presented| constant_time_eq(presented.as_bytes(), token.as_bytes()));
    if !authorized {
        return write_status(&mut stream, 401, "Unauthorized");
    }
    let Some(handle) = path.strip_prefix("/track/") else {
        return write_status(&mut stream, 404, "Not Found");
    };
    let handle = crate::content::percent_decode_lossy(handle);
    let Some(source) = resolver(&handle) else {
        return write_status(&mut stream, 404, "Not Found");
    };

    serve_source(&mut stream, source.as_ref(), headers.range)
}

fn serve_source(
    stream: &mut TcpStream,
    source: &dyn ByteSource,
    range: Option<(u64, Option<u64>)>,
) -> Result<(), PeerError> {
    let total = source.len();

    let (status, reason, start, length) = match (range, total) {
        (Some((start, end)), Some(total)) if start < total => {
            let last = end.unwrap_or(total - 1).min(total - 1);
            if last < start {
                return write_status(stream, 416, "Range Not Satisfiable");
            }
            (206, "Partial Content", start, last - start + 1)
        }
        (Some((start, _)), Some(total)) if start >= total => {
            return write_status(stream, 416, "Range Not Satisfiable");
        }
        (_, Some(total)) => (200, "OK", 0, total),
        (Some(_), None) => return write_status(stream, 416, "Range Not Satisfiable"),
        (None, None) => {
            return serve_unknown_length(stream, source);
        }
    };

    let mut header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n"
    );
    if status == 206
        && let Some(total) = total
    {
        let end = start + length - 1;
        header.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
    }
    header.push_str("\r\n");
    stream.write_all(header.as_bytes())?;

    stream_bytes(stream, source, start, length)
}

fn serve_unknown_length(stream: &mut TcpStream, source: &dyn ByteSource) -> Result<(), PeerError> {
    let header =
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n";
    stream.write_all(header.as_bytes())?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut offset = 0u64;
    loop {
        let n = source.read_at(offset, &mut buf)?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
        offset += n as u64;
    }
    Ok(())
}

fn stream_bytes(
    stream: &mut TcpStream,
    source: &dyn ByteSource,
    start: u64,
    length: u64,
) -> Result<(), PeerError> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut sent = 0u64;
    while sent < length {
        let want = ((length - sent) as usize).min(buf.len());
        let n = source.read_at(start + sent, &mut buf[..want])?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
        sent += n as u64;
    }
    Ok(())
}

fn write_status(stream: &mut TcpStream, code: u16, reason: &str) -> Result<(), PeerError> {
    let response =
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(response.as_bytes())?;
    Ok(())
}

fn parse_range_header(value: &str) -> Option<(u64, Option<u64>)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = end.trim();
    let end = if end.is_empty() {
        None
    } else {
        Some(end.parse::<u64>().ok()?)
    };
    Some((start, end))
}

/// Result of a [`fetch_range`] call.
pub struct FetchResult {
    /// Total source length, parsed from `Content-Range` when present.
    pub total_len: Option<u64>,
    /// The fetched bytes.
    pub bytes: Vec<u8>,
}

struct ResponseHead {
    total_len: Option<u64>,
    content_length: Option<u64>,
    reader: BufReader<TcpStream>,
}

fn validate_header_value(field: &str, value: &str) -> Result<(), PeerError> {
    if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(PeerError::Protocol(format!(
            "{field} must not contain CR, LF, or NUL"
        )));
    }
    Ok(())
}

fn read_client_line(reader: &mut impl BufRead) -> Result<Option<String>, PeerError> {
    match read_line_bounded(reader, MAX_HEADER_LINE_BYTES) {
        Ok(line) => Ok(line),
        Err(ReadLineError::TooLong) => {
            Err(PeerError::Protocol("response header line too long".into()))
        }
        Err(ReadLineError::InvalidUtf8) => {
            Err(PeerError::Protocol("response header is not UTF-8".into()))
        }
        Err(ReadLineError::Io(err)) => Err(err.into()),
    }
}

fn build_range_header(start: u64, len: Option<u64>) -> Result<String, PeerError> {
    match len {
        Some(len) if len > 0 => {
            let end = start
                .checked_add(len - 1)
                .ok_or_else(|| PeerError::Protocol("range end overflow".into()))?;
            Ok(format!("bytes={start}-{end}"))
        }
        Some(_) => Ok(format!("bytes={start}-{start}")),
        None => Ok(format!("bytes={start}-")),
    }
}

fn read_response_headers(
    reader: &mut impl BufRead,
) -> Result<(Option<u64>, Option<u64>), PeerError> {
    let mut total_len = None;
    let mut content_length = None;
    let mut header_count = 0usize;
    while let Some(line) = read_client_line(reader)? {
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADER_COUNT {
            return Err(PeerError::Protocol("too many response headers".into()));
        }
        if let Some((name, value)) = line.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = value.trim().parse::<u64>().ok(),
                "content-range" => total_len = parse_content_range_total(value.trim()),
                _ => {}
            }
        }
    }
    Ok((total_len, content_length))
}

fn open_request(
    base: &str,
    token: &str,
    handle: &str,
    start: u64,
    len: Option<u64>,
) -> Result<ResponseHead, PeerError> {
    validate_header_value("base", base)?;
    validate_header_value("token", token)?;
    let range = build_range_header(start, len)?;

    let mut stream = TcpStream::connect(base)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;

    let request = format!(
        "GET /track/{} HTTP/1.1\r\nHost: {base}\r\nAuthorization: Bearer {token}\r\nRange: {range}\r\nConnection: close\r\n\r\n",
        encode_handle(handle)
    );
    stream.write_all(request.as_bytes())?;

    let mut reader = BufReader::new(stream);
    let status_line = read_client_line(&mut reader)?
        .ok_or_else(|| PeerError::Protocol("empty response status line".into()))?;
    let status = parse_status(&status_line)?;
    let (total_len, content_length) = read_response_headers(&mut reader)?;

    match status {
        401 => Err(PeerError::Unauthorized),
        404 => Err(PeerError::NotFound),
        200 | 206 => Ok(ResponseHead {
            total_len,
            content_length,
            reader,
        }),
        other => Err(PeerError::Status(other)),
    }
}

/// Fetches a byte range of a shared handle from a peer at `base` (e.g.
/// `"192.168.1.20:54123"`) into memory. `len = None` fetches to the end.
pub fn fetch_range(
    base: &str,
    token: &str,
    handle: &str,
    start: u64,
    len: Option<u64>,
) -> Result<FetchResult, PeerError> {
    let head = open_request(base, token, handle, start, len)?;
    let mut bytes = Vec::new();
    match head.content_length {
        Some(length) => {
            if length > MAX_FETCH_RANGE_BYTES {
                return Err(PeerError::Protocol(format!(
                    "response Content-Length {length} exceeds {MAX_FETCH_RANGE_BYTES} byte limit"
                )));
            }
            bytes.reserve(usize::try_from(length.min(64 * 1024)).unwrap_or(0));
            head.reader.take(length).read_to_end(&mut bytes)?;
            if bytes.len() as u64 != length {
                return Err(PeerError::Io("unexpected end of response body".into()));
            }
        }
        None => {
            head.reader
                .take(MAX_FETCH_RANGE_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_FETCH_RANGE_BYTES {
                return Err(PeerError::Protocol(format!(
                    "response body exceeds {MAX_FETCH_RANGE_BYTES} byte limit"
                )));
            }
        }
    }
    Ok(FetchResult {
        total_len: head.total_len,
        bytes,
    })
}

/// Streams a byte range of a shared handle from a peer into `writer`, in chunks,
/// without buffering the whole range in memory — use this to spool a track to
/// disk. Returns the total source length (from `Content-Range`) when known.
pub fn fetch_to_writer(
    base: &str,
    token: &str,
    handle: &str,
    start: u64,
    len: Option<u64>,
    writer: &mut dyn Write,
) -> Result<Option<u64>, PeerError> {
    let mut head = open_request(base, token, handle, start, len)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut remaining = head.content_length;
    loop {
        let want = match remaining {
            Some(0) => break,
            Some(r) => (r as usize).min(buf.len()),
            None => buf.len(),
        };
        let n = head.reader.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        if let Some(r) = remaining.as_mut() {
            *r -= n as u64;
        }
    }
    Ok(head.total_len)
}

/// Returns the total length of a shared handle, via a one-byte range probe.
pub fn content_length(base: &str, token: &str, handle: &str) -> Result<Option<u64>, PeerError> {
    Ok(fetch_range(base, token, handle, 0, Some(1))?.total_len)
}

fn parse_status(line: &str) -> Result<u16, PeerError> {
    line.split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| PeerError::Protocol(format!("bad status line: {line:?}")))
}

fn parse_content_range_total(value: &str) -> Option<u64> {
    value.rsplit('/').next()?.trim().parse::<u64>().ok()
}

fn encode_handle(handle: &str) -> String {
    let mut out = String::with_capacity(handle.len());
    for byte in handle.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
#[path = "tests/peer_tests.rs"]
mod tests;
