use std::{
    io::{BufRead, BufReader, Read, Write},
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixListener, UnixStream},
    },
    process::{Child, Command, Stdio},
    thread::JoinHandle,
};

use super::{decode::Received, *};

const NAME: &str = "io.cranpose.Test";
const PATH: &str = "/io/cranpose/Test";
const INTERFACE: &str = "io.cranpose.Test";
const OBJECT: Destination<'_> = Destination {
    name: NAME,
    path: PATH,
    interface: INTERFACE,
};

// A bus of the test's own.
struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    fn start() -> Self {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon starts");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().expect("the daemon's output"))
            .read_line(&mut address)
            .expect("the daemon's address");
        Self {
            daemon,
            address: address.trim().to_owned(),
        }
    }

    fn connect(&self) -> Connection {
        Connection::open(&BusAddress::new(self.address.as_str())).expect("a bus connection")
    }

    fn busctl(&self, arguments: &[&str]) -> String {
        let output = Command::new("busctl")
            .arg(format!("--address={}", self.address))
            .args(arguments)
            .output()
            .expect("busctl runs");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        assert!(
            output.status.success(),
            "busctl {arguments:?}: {} {}",
            text(&output.stdout),
            text(&output.stderr)
        );
        text(&output.stdout)
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.daemon.kill().expect("the daemon ends");
        self.daemon.wait().expect("the daemon is gone");
    }
}

type Texts = (
    String,
    ObjectPath,
    Vec<(i32, Vec<String>)>,
    Dict<String, f64>,
);

struct Counter;

static COUNTER: Interface<Counter> = Interface {
    name: INTERFACE,
    members: &[
        method("Numbers", "biuxd", "biuxd"),
        method("Texts", "soa(ias)a{sd}", "soa(ias)a{sd}"),
        method("Fail", "", ""),
        method("End", "", ""),
        property("Title", "s"),
        property("Gone", "s"),
        Member::Property {
            name: "Level",
            holds: "d",
            access: Access::ReadWrite,
            change: Change::Silent,
        },
    ],
    call: |_, member, arguments| match member {
        "Numbers" => Ok(Body::of(&arguments.read::<(bool, i32, u32, i64, f64)>()?)),
        "Texts" => Ok(Body::of(&arguments.read::<Texts>()?)),
        "End" => Ok(Body::default()),
        _ => Err(Refusal::failed("it always fails")),
    },
    get: |_, property| match property {
        "Title" => Ok(Variant::new("Zähler")),
        "Level" => Ok(Variant::new(0.5)),
        _ => Err(Refusal::failed("no such value now")),
    },
    set: |_, _, value| match value.get::<f64>() {
        Some(2.0) => Ok(()),
        _ => Err(Refusal::invalid("the level is 2")),
    },
};

// Serves the counter until a client calls `End`.
fn serve(bus: &Bus) -> JoinHandle<()> {
    let mut connection = bus.connect();
    assert!(
        connection
            .request_name(NAME)
            .expect("an answer for the name")
    );
    std::thread::spawn(move || {
        let sender = connection.sender();
        loop {
            let call = connection.next().expect("a message");
            if call.kind != Kind::Call {
                continue;
            }
            let reply = match call.path.as_deref() {
                Some(PATH) => answer(&call, &Counter, &[&COUNTER]),
                Some("/io/other") => answer(&call, &Counter, &[]),
                _ => answer_above(&call, [PATH, "/io/other"]),
            };
            sender.send(&reply).expect("the reply goes out");
            if call.is(INTERFACE, "End") {
                return;
            }
        }
    })
}

#[test]
fn a_client_and_a_served_object_exchange_every_type() {
    let bus = Bus::start();
    let service = serve(&bus);
    let mut client = bus.connect();

    let numbers = (true, -3, u32::MAX, i64::MIN, 0.25);
    let echo = client.call(OBJECT, "Numbers", &numbers).expect("Numbers");
    assert_eq!(
        echo.read::<(bool, i32, u32, i64, f64)>().expect("numbers"),
        numbers
    );
    let texts: Texts = (
        "grüße".to_owned(),
        ObjectPath::fixed(PATH),
        vec![(7, vec!["x".to_owned(), String::new()]), (8, Vec::new())],
        Dict(vec![("a".to_owned(), 1.5), ("bcd".to_owned(), -2.0)]),
    );
    let echo = client.call(OBJECT, "Texts", &texts).expect("Texts");
    assert_eq!(echo.read::<Texts>().expect("texts"), texts);
    let nothing: Texts = (
        String::new(),
        ObjectPath::fixed("/"),
        Vec::new(),
        Dict(Vec::new()),
    );
    let echo = client.call(OBJECT, "Texts", &nothing).expect("Texts");
    assert_eq!(echo.read::<Texts>().expect("empty texts"), nothing);

    end(&mut client, service);
}

fn end(client: &mut Connection, service: JoinHandle<()>) {
    client.call(OBJECT, "End", &()).expect("End");
    service.join().expect("the service ends");
}

fn refusal(result: Result<Message, BusError>) -> String {
    match result {
        Err(BusError::Refused { name, .. }) => name
            .trim_start_matches("org.freedesktop.DBus.Error.")
            .to_owned(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn an_object_answers_for_its_properties_and_refuses_what_it_lacks() {
    let bus = Bus::start();
    let service = serve(&bus);
    let mut client = bus.connect();
    let properties = Destination {
        interface: "org.freedesktop.DBus.Properties",
        ..OBJECT
    };

    let title = client
        .call(properties, "Get", &(INTERFACE, "Title"))
        .expect("Title");
    let (title,): (Received<'_>,) = title.read().expect("a variant");
    assert_eq!(title.get::<&str>(), Some("Zähler"));
    assert_eq!(title.get::<u32>(), None, "a text is no number");

    let all = client
        .call(properties, "GetAll", &(INTERFACE,))
        .expect("GetAll");
    let (Dict(all),): (Dict<&str, Received<'_>>,) = all.read().expect("a dictionary");
    let names: Vec<&str> = all.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        ["Title", "Level"],
        "a value that is gone is left out"
    );

    let mut set = |property: &str, value: Variant| {
        client.call(properties, "Set", &(INTERFACE, property, value))
    };
    set("Level", Variant::new(2.0)).expect("the level");
    assert_eq!(refusal(set("Level", Variant::new(3.0))), "InvalidArgs");
    assert_eq!(refusal(set("Title", Variant::new("x"))), "PropertyReadOnly");
    assert_eq!(
        refusal(set("Nothing", Variant::new("x"))),
        "UnknownProperty"
    );

    assert_eq!(refusal(client.call(OBJECT, "Fail", &())), "Failed");
    assert_eq!(
        refusal(client.call(OBJECT, "Nothing", &())),
        "UnknownMethod"
    );
    assert_eq!(
        refusal(client.call(OBJECT, "Numbers", &("text",))),
        "InvalidArgs"
    );
    let elsewhere = Destination {
        interface: "io.cranpose.Other",
        ..OBJECT
    };
    assert_eq!(
        refusal(client.call(elsewhere, "End", &())),
        "UnknownInterface"
    );
    end(&mut client, service);
}

// `busctl` reads the wire with code of its own.
#[test]
fn another_client_reads_and_describes_the_object() {
    let bus = Bus::start();
    let service = serve(&bus);
    let object = [NAME, PATH, INTERFACE];
    let with = |command: &str, more: &[&str]| bus.busctl(&[&[command][..], &object, more].concat());

    assert_eq!(with("get-property", &["Level"]), "d 0.5");
    let texts = [
        "Texts",
        "soa(ias)a{sd}",
        "é",
        "/x",
        "2",
        "1",
        "2",
        "a",
        "b",
        "3",
        "0",
        "1",
        "k",
        "0.5",
    ];
    assert_eq!(
        with("call", &texts),
        r#"soa(ias)a{sd} "\303\251" "/x" 2 1 2 "a" "b" 3 0 1 "k" 0.5"#
    );
    let described = with("introspect", &[]);
    for line in [
        ".Texts method soa(ias)a{sd} soa(ias)a{sd} -",
        ".Level property d 0.5 writable",
    ] {
        let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            described.lines().any(|found| words(found) == line),
            "{line} is missing in\n{described}"
        );
    }
    let tree = bus.busctl(&["--list", "tree", NAME]);
    let paths: Vec<&str> = tree.lines().collect();
    assert_eq!(paths, ["/", "/io", "/io/cranpose", PATH, "/io/other"]);
    end(&mut bus.connect(), service);
}

#[test]
fn a_signal_reaches_who_asked_for_it_and_waits_behind_a_reply() {
    let bus = Bus::start();
    let service = serve(&bus);
    let mut listener = bus.connect();
    listener
        .subscribe("type='signal',interface='io.cranpose.Test'")
        .expect("a match rule");
    let speaker = bus.connect();
    let said = Message::signal(
        PATH,
        INTERFACE,
        "Said",
        Body::of(&("word", Variant::new(5))),
    );
    speaker.sender().send(&said).expect("the signal goes out");
    listener
        .call(OBJECT, "Numbers", &(true, 1, 2_u32, 3_i64, 4.0))
        .expect("Numbers");

    let heard = loop {
        let message = listener.next().expect("a message");
        if message.is(INTERFACE, "Said") {
            break message;
        }
    };
    assert_eq!(heard.sender.as_deref(), Some(speaker.name()));
    let (word, number): (&str, Received<'_>) = heard.read().expect("the arguments");
    assert_eq!((word, number.get()), ("word", Some(5)));
    end(&mut listener, service);
}

#[test]
fn a_name_has_one_owner_and_a_closed_connection_ends_its_reader() {
    let bus = Bus::start();
    let mut first = bus.connect();
    let mut second = bus.connect();
    assert!(first.request_name(NAME).expect("an answer"));
    assert!(!second.request_name(NAME).expect("an answer"));
    let sender = first.sender();
    let reader = std::thread::spawn(move || while first.next().is_ok() {});
    sender.close();
    reader.join().expect("the reader ends");
}

// A peer that greets like a bus and then sends `bytes` and hangs up.
fn peer_that_sends(bytes: Vec<u8>) -> Result<Message, BusError> {
    static PEERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let peer = PEERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("cranpose-dbus-{}-{peer}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).expect("an abstract name");
    let listener = UnixListener::bind_addr(&address).expect("a listener");
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("the client");
        read_until(&mut stream, b"DATA\r\n");
        stream
            .write_all(b"DATA\r\nOK 0123\r\n")
            .expect("the greeting");
        read_until(&mut stream, b"BEGIN\r\n");
        // The call `Hello`, whose serial is 1, and its reply.
        let mut start = [0; 16];
        stream.read_exact(&mut start).expect("the call's start");
        let length = message::FixedHeader::new(start).remaining();
        let mut call = vec![0; length.expect("the call's length")];
        stream.read_exact(&mut call).expect("the call");
        let mut hello = Message::new(Kind::Return, Body::of(&(":1.7",)));
        hello.reply_to = Some(1);
        stream.write_all(&hello.encoded(1)).expect("the name");
        stream.write_all(&bytes).expect("the bytes");
    });
    let address = BusAddress::new(format!("tcp:host=x;unix:abstract={name}"));
    let mut connection = Connection::open(&address).expect("the peer greets");
    assert_eq!(connection.name(), ":1.7");
    let next = connection.next();
    peer.join().expect("the peer is done");
    next
}

fn read_until(stream: &mut UnixStream, end: &[u8]) {
    let mut read = Vec::new();
    while !read.ends_with(end) {
        let mut byte = [0];
        stream.read_exact(&mut byte).expect("the client's line");
        read.push(byte[0]);
    }
}

// A signal with one argument of type `v` whose bytes are `value`.
fn signal_with(value: &[u8]) -> Vec<u8> {
    let whole = Message::signal(PATH, INTERFACE, "Said", Body::of(&(Variant::new(0_u8),)));
    let mut bytes = whole.encoded(2);
    // The body is `\x01y\0\0`, and byte 4 starts its length.
    bytes.truncate(bytes.len() - 4);
    bytes.extend_from_slice(value);
    let length = u32::try_from(value.len()).expect("a short value");
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
    bytes
}

// `message` with a header field and a flag that no version of D-Bus has yet.
fn from_a_later_version(message: &[u8]) -> Vec<u8> {
    let (start, rest) = message.split_at(16);
    let length = u32::from_le_bytes(*start.last_chunk().expect("a whole start"));
    let (fields, _) = rest.split_at(usize::try_from(length).expect("a short header"));
    let mut later = start.to_vec();
    later[2] |= 0x80;
    later.extend_from_slice(fields);
    later.resize(later.len().next_multiple_of(8), 0);
    later.extend_from_slice(b"\xc8\x01s\0\x02\0\0\0hi\0");
    let length = u32::try_from(later.len() - 16).expect("a short header");
    later[12..16].copy_from_slice(&length.to_le_bytes());
    later.resize(later.len().next_multiple_of(8), 0);
    later.extend_from_slice(&rest[fields.len().next_multiple_of(8)..]);
    later
}

#[test]
fn a_message_that_this_side_does_not_know_ends_no_connection() {
    let whole = signal_with(&[1, b'y', 0, 9]);
    let argument = |message: Message| {
        let (value,): (Received<'_>,) = message.read().expect("its argument");
        value.get::<u8>()
    };
    let later = peer_that_sends(from_a_later_version(&whole)).expect("the later message");
    assert_eq!(argument(later), Some(9));

    let mut other_kind = whole.clone();
    other_kind[1] = 77;
    // A signal without fields and arguments, in the other byte order.
    let other_order = b"B\x04\0\x01\0\0\0\0\0\0\0\x02\0\0\0\0".to_vec();
    for ignored in [other_kind, other_order] {
        let after = peer_that_sends([ignored, whole.clone()].concat());
        assert_eq!(argument(after.expect("the message after it")), Some(9));
    }
}

#[test]
fn broken_messages_are_errors_and_never_a_panic_or_an_endless_loop() {
    let whole = signal_with(&[1, b'y', 0, 9]);
    let message = peer_that_sends(whole.clone()).expect("a whole message");
    let (value,): (Received<'_>,) = message.read().expect("its argument");
    assert_eq!(value.get::<u8>(), Some(9));

    for length in [1, 15, 16, 40, whole.len() - 1] {
        let cut = whole[..length].to_vec();
        assert!(matches!(peer_that_sends(cut), Err(BusError::Connection(_))));
    }
    let mut no_order = whole.clone();
    no_order[0] = b'x';
    let mut huge = whole;
    huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    for refused in [no_order, huge] {
        assert!(matches!(
            peer_that_sends(refused),
            Err(BusError::Malformed(_))
        ));
    }

    // Variants in variants, each three bytes long.
    let deep = [&b"\x01v\0"[..]; 100_000].concat();
    let broken: [&[u8]; 6] = [
        &deep,
        // An array of structures without fields, and one that is too long.
        b"\x04a()\0\0\0\x08\0\0\0\0\0\0\0\0\0\0\0",
        b"\x02ay\0\xff\0\0\0",
        // A text without its end and one that is no UTF-8.
        b"\x01s\0\0\x01\0\0\0ab",
        b"\x01s\0\0\x01\0\0\0\xff\0",
        // A signature that opens a structure and does not close it.
        b"\x02(y\0\0\0\0\0\x01",
    ];
    for value in broken {
        let message = peer_that_sends(signal_with(value)).expect("the frame is whole");
        assert!(message.read::<(Received<'_>,)>().is_err());
    }
}
