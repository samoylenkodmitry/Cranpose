use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    thread,
    time::{Duration, Instant},
};

use cranpose_services::{
    BlobStore, BlobStoreError, FileBlobStore, SocketError, fill_random, monotonic_nanos, sockets,
    unix_time_ms,
};

const LOOPBACK: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

// Repeats a call of a socket until it no longer has to wait.
fn finish<T>(mut call: impl FnMut() -> Result<Option<T>, SocketError>) -> Result<T, SocketError> {
    let start = Instant::now();
    loop {
        match call() {
            Ok(Some(value)) => return Ok(value),
            Ok(None) | Err(SocketError::WouldBlock) => {}
            Err(err) => return Err(err),
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the socket never got ready"
        );
        thread::yield_now();
    }
}

#[test]
fn a_tcp_stream_sends_receives_and_sees_the_end() {
    let listener = TcpListener::bind(LOOPBACK).expect("a local server");
    let addr = listener.local_addr().expect("its address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a client");
        let mut request = [0; 4];
        stream.read_exact(&mut request).expect("the request");
        stream.write_all(b"pong").expect("the answer");
        request
    });

    let mut stream = sockets().connect_tcp(addr).expect("a connection starts");
    finish(|| stream.poll_connect().map(|done| done.then_some(()))).expect("it connects");
    assert_eq!(stream.peer_addr(), Some(addr));
    assert_eq!(finish(|| stream.try_write(b"ping").map(Some)), Ok(4));

    let mut answer = Vec::new();
    let mut part = [0; 16];
    loop {
        let read = finish(|| stream.try_read(&mut part).map(Some)).expect("the answer arrives");
        if read == 0 {
            break;
        }
        answer.extend_from_slice(&part[..read]);
    }
    assert_eq!(answer, b"pong");
    assert_eq!(server.join().expect("the server ends"), *b"ping");
}

#[test]
fn a_port_that_nobody_listens_on_refuses_the_connection() {
    let free = TcpListener::bind(LOOPBACK)
        .and_then(|listener| listener.local_addr())
        .expect("a free port");
    let refused = sockets()
        .connect_tcp(free)
        .and_then(|mut stream| finish(|| stream.poll_connect().map(|done| done.then_some(()))));
    assert!(
        matches!(refused, Err(SocketError::ConnectFailed(_))),
        "{refused:?}"
    );
}

#[test]
fn a_udp_socket_exchanges_datagrams() {
    let mut first = sockets().bind_udp(LOOPBACK).expect("a socket");
    let mut second = sockets().bind_udp(LOOPBACK).expect("another socket");
    let to = second.local_addr().expect("its address");
    let mut packet = [0; 16];
    assert_eq!(
        second.try_recv_from(&mut packet),
        Err(SocketError::WouldBlock)
    );
    assert_eq!(finish(|| first.try_send_to(b"hello", to).map(Some)), Ok(5));
    let (size, from) =
        finish(|| second.try_recv_from(&mut packet).map(Some)).expect("the datagram arrives");
    assert_eq!(&packet[..size], b"hello");
    assert_eq!(Some(from), first.local_addr());
}

#[test]
fn a_host_name_resolves_without_a_wait_of_the_caller() {
    for host in ["localhost", "127.0.0.1"] {
        let mut lookup = sockets().resolve(host, 80).expect("the lookup starts");
        let addrs = finish(|| lookup.poll()).expect("the host has an address");
        assert!(
            addrs
                .iter()
                .all(|addr| addr.ip().is_loopback() && addr.port() == 80),
            "{host}: {addrs:?}"
        );
    }
    assert!(matches!(
        sockets().resolve("", 80).err(),
        Some(SocketError::InvalidAddress(_))
    ));
}

#[test]
fn a_blob_store_keeps_its_blobs_and_refuses_names_that_leave_it() {
    let root = tempfile::tempdir().expect("a folder");
    let store = FileBlobStore::at_dir(root.path());
    assert_eq!(store.read("keys", "a"), Ok(None));
    assert_eq!(store.list_keys("keys"), Ok(Vec::new()));

    store.write("keys", "b", &[0, 255]).expect("a blob");
    store.write("keys", "a", b"first").expect("another blob");
    store.write("keys", "a", b"next").expect("a new content");
    let reopened = FileBlobStore::at_dir(root.path());
    assert_eq!(reopened.read("keys", "a"), Ok(Some(b"next".to_vec())));
    assert_eq!(reopened.read("keys", "b"), Ok(Some(vec![0, 255])));
    assert_eq!(
        reopened.list_keys("keys"),
        Ok(vec!["a".to_owned(), "b".to_owned()])
    );
    assert_eq!(reopened.read("other", "a"), Ok(None));

    reopened.remove("keys", "a").expect("a blob goes");
    reopened.remove("keys", "a").expect("a second time too");
    assert_eq!(store.read("keys", "a"), Ok(None));

    for name in ["", ".", "..", ".hidden", "a/b", "a\\b", "a..b", "ключ"] {
        assert!(
            matches!(
                store.write("keys", name, b""),
                Err(BlobStoreError::InvalidKey(_))
            ),
            "{name:?} is a key"
        );
        assert!(
            matches!(store.list_keys(name), Err(BlobStoreError::InvalidKey(_))),
            "{name:?} is a namespace"
        );
    }
}

#[test]
fn blob_sizes_follow_cached_writes_and_removal() {
    let dir = tempfile::tempdir().expect("directory");
    let store = FileBlobStore::at_dir(dir.path());
    assert_eq!(store.stored_bytes("media", "a"), Ok(None));
    store.write("media", "a", b"").expect("empty blob");
    assert_eq!(store.stored_bytes("media", "a"), Ok(Some(0)));
    store
        .write_cached("media", "a", b"test")
        .expect("overwrite");
    let reopened = FileBlobStore::at_dir(dir.path());
    assert_eq!(reopened.stored_bytes("media", "a"), Ok(Some(4)));
    assert_eq!(reopened.stored_bytes("other", "a"), Ok(None));
    reopened.remove("media", "a").expect("remove");
    assert_eq!(store.stored_bytes("media", "a"), Ok(None));
    for (namespace, key) in [("../", "a"), ("media", "../a")] {
        assert!(matches!(
            store.stored_bytes(namespace, key),
            Err(BlobStoreError::InvalidKey(_))
        ));
    }
}

#[test]
fn a_cached_blob_is_there_for_the_next_reader_and_replaces_the_old_one() {
    let root = tempfile::tempdir().expect("a folder");
    let store = FileBlobStore::at_dir(root.path());
    store.write("media", "photo", b"old").expect("a blob");
    let photo = vec![7; 200 << 10];
    store
        .write_cached("media", "photo", &photo)
        .expect("a cached blob");

    let reader = FileBlobStore::at_dir(root.path());
    assert_eq!(reader.read("media", "photo"), Ok(Some(photo)));
    assert_eq!(
        reader.list_keys("media"),
        Ok(vec!["photo".to_owned()]),
        "no temporary file stays"
    );
    assert!(matches!(
        store.write_cached("media", "../photo", b""),
        Err(BlobStoreError::InvalidKey(_))
    ));
}

#[test]
fn the_clocks_and_the_random_bytes_come_from_the_system() {
    let before = monotonic_nanos();
    assert!(monotonic_nanos() >= before);
    // 1 January 2026.
    assert!(unix_time_ms() > 1_767_225_600_000);

    let mut bytes = [[0_u8; 32]; 2];
    for part in &mut bytes {
        fill_random(part).expect("the system has random bytes");
    }
    assert_ne!(bytes[0], bytes[1]);
    assert_ne!(bytes[0], [0; 32]);
}
