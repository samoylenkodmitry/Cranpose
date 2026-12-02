use super::*;

fn resolver_for(handle: &'static str, bytes: Vec<u8>) -> SourceResolver {
    Arc::new(move |requested: &str| {
        if requested == handle {
            Some(Arc::new(BytesSource::new(bytes.clone())) as Arc<dyn ByteSource>)
        } else {
            None
        }
    })
}

#[test]
fn round_trips_full_and_partial() {
    let data: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
    let server = PeerServer::start("127.0.0.1:0", "secret", resolver_for("song", data.clone()))
        .expect("start");
    let base = format!("127.0.0.1:{}", server.port());

    let full = fetch_range(&base, "secret", "song", 0, None).expect("full");
    assert_eq!(full.bytes, data);
    assert_eq!(full.total_len, Some(5000));

    let part = fetch_range(&base, "secret", "song", 1000, Some(256)).expect("part");
    assert_eq!(part.bytes, data[1000..1256]);
    assert_eq!(part.total_len, Some(5000));

    assert_eq!(content_length(&base, "secret", "song").unwrap(), Some(5000));
}

#[test]
fn streams_to_writer_without_buffering() {
    let data: Vec<u8> = (0..2000u32).map(|i| i as u8).collect();
    let server =
        PeerServer::start("127.0.0.1:0", "k", resolver_for("s", data.clone())).expect("start");
    let base = format!("127.0.0.1:{}", server.port());
    let mut out = Vec::new();
    let total = fetch_to_writer(&base, "k", "s", 0, None, &mut out).expect("stream");
    assert_eq!(out, data);
    assert_eq!(total, Some(2000));
}

#[test]
fn rejects_wrong_token() {
    let server =
        PeerServer::start("127.0.0.1:0", "right", resolver_for("a", vec![1, 2, 3])).expect("s");
    let base = format!("127.0.0.1:{}", server.port());
    assert!(matches!(
        fetch_range(&base, "wrong", "a", 0, None),
        Err(PeerError::Unauthorized)
    ));
}

#[test]
fn unknown_handle_is_not_found() {
    let server =
        PeerServer::start("127.0.0.1:0", "t", resolver_for("a", vec![1, 2, 3])).expect("s");
    let base = format!("127.0.0.1:{}", server.port());
    assert!(matches!(
        fetch_range(&base, "t", "missing", 0, None),
        Err(PeerError::NotFound)
    ));
}

#[test]
fn handle_is_percent_encoded_round_trip() {
    let server =
        PeerServer::start("127.0.0.1:0", "t", resolver_for("a b/c.mp3", vec![9, 8, 7])).expect("s");
    let base = format!("127.0.0.1:{}", server.port());
    let got = fetch_range(&base, "t", "a b/c.mp3", 0, None).expect("fetch");
    assert_eq!(got.bytes, vec![9, 8, 7]);
}

#[test]
fn rejects_crlf_in_base_and_token() {
    assert!(matches!(
        fetch_range("127.0.0.1:9\r\nX-Injected: 1", "t", "a", 0, None),
        Err(PeerError::Protocol(_))
    ));
    assert!(matches!(
        fetch_range("127.0.0.1:9", "tok\r\nX-Injected: 1", "a", 0, None),
        Err(PeerError::Protocol(_))
    ));
}

#[test]
fn rejects_oversized_header_line_and_excess_headers() {
    let server =
        PeerServer::start("127.0.0.1:0", "secret", resolver_for("a", vec![1])).expect("start");

    let mut stream = TcpStream::connect(server.local_addr()).expect("connect");
    let huge = "X".repeat(MAX_HEADER_LINE_BYTES + 256);
    drop(write!(
        stream,
        "GET /track/a HTTP/1.1\r\nX-Big: {huge}\r\n\r\n"
    ));
    let mut response = String::new();
    BufReader::new(stream)
        .read_line(&mut response)
        .expect("read status");
    assert!(response.starts_with("HTTP/1.1 431 "), "got {response:?}");

    let mut stream = TcpStream::connect(server.local_addr()).expect("connect");
    drop(stream.write_all(b"GET /track/a HTTP/1.1\r\n"));
    for i in 0..=MAX_HEADER_COUNT {
        if write!(stream, "X-H-{i}: v\r\n").is_err() {
            break;
        }
    }
    drop(stream.write_all(b"\r\n"));
    let mut response = String::new();
    BufReader::new(stream)
        .read_line(&mut response)
        .expect("read status");
    assert!(response.starts_with("HTTP/1.1 431 "), "got {response:?}");
}

#[test]
fn rejects_oversized_content_length_without_allocating() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req = [0u8; 512];
        drop(stream.read(&mut req));
        drop(stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 999999999999\r\nConnection: close\r\n\r\n",
        ));
    });

    let err = fetch_range(&addr.to_string(), "t", "a", 0, Some(1))
        .err()
        .expect("oversized Content-Length must fail");
    assert!(matches!(err, PeerError::Protocol(_)), "got {err:?}");
    server.join().expect("server thread");
}

#[test]
fn caps_active_connections_with_503() {
    let server =
        PeerServer::start("127.0.0.1:0", "secret", resolver_for("a", vec![42])).expect("start");
    let addr = server.local_addr();

    let mut held = Vec::with_capacity(MAX_ACTIVE_CONNECTIONS);
    for _ in 0..MAX_ACTIVE_CONNECTIONS {
        let mut s = TcpStream::connect(addr).expect("connect");
        s.write_all(b"GET /track/a").expect("partial write");
        held.push(s);
    }

    let mut rejected = false;
    for _ in 0..20 {
        let mut extra = TcpStream::connect(addr).expect("extra connect");
        extra
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("timeout");
        let mut buf = String::new();
        if extra.read_to_string(&mut buf).is_ok() && buf.starts_with("HTTP/1.1 503 ") {
            rejected = true;
            break;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "waits for listener thread to accept held connections before probing 503"
        )]
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(rejected, "expected 503 when active connections reach cap");

    drop(held);
    let mut recovered = false;
    for _ in 0..20 {
        if let Ok(res) = fetch_range(&addr.to_string(), "secret", "a", 0, None) {
            assert_eq!(res.bytes, vec![42]);
            recovered = true;
            break;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "waits for connection worker threads to release slots after sockets close"
        )]
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(recovered, "server should serve again once slots free");
}

#[test]
fn drop_wakes_unspecified_bind_address() {
    let server =
        PeerServer::start("0.0.0.0:0", "secret", resolver_for("a", vec![1])).expect("start");
    assert!(server.local_addr().ip().is_unspecified());
    drop(server);
}
