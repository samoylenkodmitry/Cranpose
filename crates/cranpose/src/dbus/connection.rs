use std::{
    collections::VecDeque,
    io::{self, BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
};

use super::{
    address::BusAddress,
    decode::{Decode, Malformed, Received},
    encode::Encode,
    message::{Body, FixedHeader, Kind, Message},
};

const BUS: Destination<'_> = Destination {
    name: "org.freedesktop.DBus",
    path: "/org/freedesktop/DBus",
    interface: "org.freedesktop.DBus",
};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const CHANGED: &str = "PropertiesChanged";

#[derive(Debug, thiserror::Error)]
pub(crate) enum BusError {
    #[error("the bus connection failed: {0}")]
    Connection(#[from] io::Error),
    #[error("the bus refused the connection: {0}")]
    Handshake(String),
    #[error(transparent)]
    Malformed(#[from] Malformed),
    #[error("{name}: {message}")]
    Refused { name: String, message: String },
}

#[derive(Clone, Copy)]
pub(crate) struct Destination<'a> {
    pub(crate) name: &'a str,
    pub(crate) path: &'a str,
    pub(crate) interface: &'a str,
}

struct Outgoing {
    stream: UnixStream,
    // Held for one whole message, so messages of two threads do not mix.
    turn: Mutex<()>,
    last_serial: AtomicU32,
}

#[derive(Clone)]
pub(crate) struct Sender(Arc<Outgoing>);

impl Sender {
    pub(crate) fn call(&self, to: Destination<'_>, member: &str, body: Body) -> io::Result<u32> {
        let mut call = Message::signal(to.path, to.interface, member, body);
        call.kind = Kind::Call;
        call.wants_reply = true;
        call.destination = Some(to.name.to_owned());
        self.send(&call)
    }

    pub(crate) fn send(&self, message: &Message) -> io::Result<u32> {
        // No message has the serial 0.
        let serial = self.0.last_serial.fetch_add(1, Ordering::Relaxed).max(1);
        let bytes = message.encoded(serial);
        let _turn = self.0.turn.lock().unwrap_or_else(PoisonError::into_inner);
        (&self.0.stream).write_all(&bytes)?;
        Ok(serial)
    }

    // Ends the connection, also for a thread that reads from it.
    pub(crate) fn close(&self) {
        if let Err(error) = self.0.stream.shutdown(Shutdown::Both) {
            log::debug!("the bus connection was closed already: {error}");
        }
    }
}

pub(crate) struct Connection {
    input: BufReader<UnixStream>,
    sender: Sender,
    name: String,
    // What arrived while a call waited for its reply.
    waiting: VecDeque<Message>,
}

impl Connection {
    pub(crate) fn open(address: &BusAddress) -> Result<Self, BusError> {
        let stream = address.connect()?;
        let mut input = BufReader::new(stream.try_clone()?);
        authenticate(&stream, &mut input)?;
        let sender = Sender(Arc::new(Outgoing {
            stream,
            turn: Mutex::new(()),
            last_serial: AtomicU32::new(1),
        }));
        let mut connection = Self {
            input,
            sender,
            name: String::new(),
            waiting: VecDeque::new(),
        };
        let hello = connection.send_call(BUS, "Hello", Body::default())?;
        (connection.name,) = connection.reply(hello)?.read()?;
        Ok(connection)
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn sender(&self) -> Sender {
        self.sender.clone()
    }

    // Asks for the well-known name `name`. False says that another client
    // owns it.
    #[cfg(any(feature = "media-backend", test))]
    pub(crate) fn request_name(&mut self, name: &str) -> Result<bool, BusError> {
        // These take the name from an owner that allows it and do not wait in
        // a queue for one that does not.
        const REPLACE_EXISTING: u32 = 2;
        const DO_NOT_QUEUE: u32 = 4;
        const PRIMARY_OWNER: u32 = 1;
        const ALREADY_OWNER: u32 = 4;
        let flags = REPLACE_EXISTING | DO_NOT_QUEUE;
        let (answer,): (u32,) = self.call(BUS, "RequestName", &(name, flags))?.read()?;
        Ok(matches!(answer, PRIMARY_OWNER | ALREADY_OWNER))
    }

    pub(crate) fn subscribe(&mut self, rule: &str) -> Result<(), BusError> {
        self.call(BUS, "AddMatch", &(rule,)).map(|_| ())
    }

    // Calls `member` with the fields of the tuple `arguments` and waits for
    // the reply.
    pub(crate) fn call(
        &mut self,
        to: Destination<'_>,
        member: &str,
        arguments: &impl Encode,
    ) -> Result<Message, BusError> {
        let serial = self.send_call(to, member, Body::of(arguments))?;
        self.reply(serial)
    }

    pub(crate) fn property<T>(&mut self, of: Destination<'_>, name: &str) -> Result<T, BusError>
    where
        T: for<'a> Decode<'a>,
    {
        let properties = Destination {
            interface: PROPERTIES,
            ..of
        };
        let reply = self.call(properties, "Get", &(of.interface, name))?;
        let (value,): (Received<'_>,) = reply.read()?;
        Ok(value.get().ok_or(Malformed)?)
    }

    pub(crate) fn watch_properties(&mut self, of: Destination<'_>) -> Result<(), BusError> {
        let Destination {
            name,
            path,
            interface,
        } = of;
        self.subscribe(&format!(
            "type='signal',sender='{name}',path='{path}',interface='{PROPERTIES}',\
             member='{CHANGED}',arg0='{interface}'"
        ))
    }

    // Waits until a watched property changes. The connection watches the
    // properties of one interface and serves no object.
    pub(crate) fn wait_for_change(&mut self) -> Result<(), BusError> {
        while !self.next()?.is(PROPERTIES, CHANGED) {}
        Ok(())
    }

    // Calls `member` and leaves the reply among the messages of `next`.
    pub(crate) fn send_call(
        &self,
        to: Destination<'_>,
        member: &str,
        body: Body,
    ) -> Result<u32, BusError> {
        Ok(self.sender.call(to, member, body)?)
    }

    fn reply(&mut self, serial: u32) -> Result<Message, BusError> {
        loop {
            let message = self.receive()?;
            if message.reply_to != Some(serial) {
                self.waiting.push_back(message);
                continue;
            }
            return match message.error {
                None => Ok(message),
                Some(name) => Err(BusError::Refused {
                    message: message.body.first_text(),
                    name,
                }),
            };
        }
    }

    pub(crate) fn next(&mut self) -> Result<Message, BusError> {
        match self.waiting.pop_front() {
            Some(message) => Ok(message),
            None => self.receive(),
        }
    }

    fn receive(&mut self) -> Result<Message, BusError> {
        loop {
            let mut start = [0; 16];
            self.input.read_exact(&mut start)?;
            let header = FixedHeader::new(start);
            let mut rest = vec![0; header.remaining()?];
            self.input.read_exact(&mut rest)?;
            if let Some(message) = header.message(&rest)? {
                return Ok(message);
            }
        }
    }
}

// The bus reads who the other side is from the socket itself, so the client
// names no user: an empty answer to the bus' question is enough.
fn authenticate(mut output: &UnixStream, input: &mut impl BufRead) -> Result<(), BusError> {
    output.write_all(b"\0AUTH EXTERNAL\r\nDATA\r\n")?;
    let mut line = String::new();
    loop {
        line.clear();
        // A bus that never ends its line is no bus.
        input.by_ref().take(4096).read_line(&mut line)?;
        let answer = line.trim_end();
        if answer.starts_with("OK ") {
            break;
        }
        if answer != "DATA" && !answer.starts_with("DATA ") {
            return Err(BusError::Handshake(answer.to_owned()));
        }
    }
    output.write_all(b"BEGIN\r\n")?;
    Ok(())
}
