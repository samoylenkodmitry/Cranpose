use super::{
    decode::{Decode, Decoder, Malformed, Received},
    encode::{Encode, ObjectPath, encode_signature, pad, push_length, signature_of},
};

const LITTLE_ENDIAN: u8 = b'l';
const BIG_ENDIAN: u8 = b'B';
const VERSION: u8 = 1;
const NO_REPLY_EXPECTED: u8 = 1;
const FIXED_HEADER: usize = 16;
const LARGEST_MESSAGE: usize = 1 << 27;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Call = 1,
    Return = 2,
    Error = 3,
    Signal = 4,
}

impl Kind {
    fn of(code: u8) -> Option<Self> {
        [Self::Call, Self::Return, Self::Error, Self::Signal]
            .into_iter()
            .find(|&kind| kind as u8 == code)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Body {
    signature: String,
    bytes: Vec<u8>,
}

impl Body {
    // The body whose arguments are the fields of the tuple `arguments`.
    pub(crate) fn of<T: Encode>(arguments: &T) -> Self {
        let mut signature = signature_of::<T>();
        debug_assert!(signature.starts_with('('), "the arguments are a tuple");
        signature.pop();
        signature.remove(0);
        let mut bytes = Vec::new();
        arguments.encode(&mut bytes);
        Self { signature, bytes }
    }

    pub(super) fn first_text(&self) -> String {
        if self.signature.starts_with('s') {
            Decoder::new(&self.bytes).read().unwrap_or_default()
        } else {
            String::new()
        }
    }
}

// A message of a bus connection. A field that the message does not carry is
// `None`.
#[derive(Debug)]
pub(crate) struct Message {
    pub(crate) kind: Kind,
    pub(crate) wants_reply: bool,
    pub(crate) serial: u32,
    pub(crate) reply_to: Option<u32>,
    pub(crate) path: Option<String>,
    pub(crate) interface: Option<String>,
    pub(crate) member: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) destination: Option<String>,
    pub(crate) sender: Option<String>,
    pub(crate) body: Body,
}

impl Message {
    pub(crate) const fn new(kind: Kind, body: Body) -> Self {
        Self {
            kind,
            wants_reply: matches!(kind, Kind::Call),
            serial: 0,
            reply_to: None,
            path: None,
            interface: None,
            member: None,
            error: None,
            destination: None,
            sender: None,
            body,
        }
    }

    pub(crate) fn signal(path: &str, interface: &str, member: &str, body: Body) -> Self {
        Self {
            path: Some(path.to_owned()),
            interface: Some(interface.to_owned()),
            member: Some(member.to_owned()),
            ..Self::new(Kind::Signal, body)
        }
    }

    pub(crate) fn is(&self, interface: &str, member: &str) -> bool {
        self.interface.as_deref() == Some(interface) && self.member.as_deref() == Some(member)
    }

    pub(crate) fn signature(&self) -> &str {
        &self.body.signature
    }

    pub(crate) fn arguments(&self) -> Decoder<'_> {
        Decoder::new(&self.body.bytes)
    }

    // The arguments as the fields of the tuple `T`.
    pub(crate) fn read<'a, T: Decode<'a>>(&'a self) -> Result<T, Malformed> {
        let expected = signature_of::<T>();
        if expected.get(1..expected.len() - 1) != Some(self.signature()) {
            return Err(Malformed);
        }
        self.arguments().read()
    }

    pub(super) fn encoded(&self, serial: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(128 + self.body.bytes.len());
        let flags = if self.wants_reply {
            0
        } else {
            NO_REPLY_EXPECTED
        };
        out.extend_from_slice(&[LITTLE_ENDIAN, self.kind as u8, flags, VERSION]);
        push_length(&mut out, self.body.bytes.len());
        serial.encode(&mut out);
        let fields_at = out.len();
        push_length(&mut out, 0);
        let mut field = |code: u8, signature: &str, value: &dyn Fn(&mut Vec<u8>)| {
            pad(&mut out, 8);
            out.push(code);
            encode_signature(signature, &mut out);
            value(&mut out);
        };
        let texts = [
            (1, "o", &self.path),
            (2, "s", &self.interface),
            (3, "s", &self.member),
            (4, "s", &self.error),
            (6, "s", &self.destination),
        ];
        for (code, signature, text) in texts {
            if let Some(text) = text {
                field(code, signature, &|out| text.encode(out));
            }
        }
        if let Some(reply_to) = self.reply_to {
            field(5, "u", &|out| reply_to.encode(out));
        }
        if !self.body.signature.is_empty() {
            field(8, "g", &|out| encode_signature(&self.body.signature, out));
        }
        let mut length = Vec::with_capacity(4);
        push_length(&mut length, out.len() - fields_at - 4);
        out[fields_at..fields_at + 4].copy_from_slice(&length);
        pad(&mut out, 8);
        out.extend_from_slice(&self.body.bytes);
        out
    }

    fn take_field(&mut self, code: u8, value: &Received<'_>) -> Result<(), Malformed> {
        let text = || value.get::<String>();
        match code {
            1 => self.path = value.get::<ObjectPath>().map(|path| path.0.into_owned()),
            2 => self.interface = text(),
            3 => self.member = text(),
            4 => self.error = text(),
            5 => self.reply_to = value.get(),
            6 => self.destination = text(),
            7 => self.sender = text(),
            8 => self.body.signature = value.signature_text().ok_or(Malformed)?.into(),
            _ => {}
        }
        Ok(())
    }
}

pub(super) struct FixedHeader([u8; FIXED_HEADER]);

impl FixedHeader {
    pub(super) const fn new(bytes: [u8; FIXED_HEADER]) -> Self {
        Self(bytes)
    }

    fn lengths(&self) -> Result<(usize, usize), Malformed> {
        let read = match self.0[0] {
            LITTLE_ENDIAN => u32::from_le_bytes,
            BIG_ENDIAN => u32::from_be_bytes as fn([u8; 4]) -> u32,
            _ => return Err(Malformed),
        };
        let [_, body, _, fields] = self.0.as_chunks().0 else {
            return Err(Malformed);
        };
        let size = |length| usize::try_from(read(length)).map_err(|_| Malformed);
        Ok((size(*fields)?, size(*body)?))
    }

    pub(super) fn remaining(&self) -> Result<usize, Malformed> {
        if self.0[3] != VERSION {
            return Err(Malformed);
        }
        let (fields, body) = self.lengths()?;
        fields
            .checked_next_multiple_of(8)
            .and_then(|fields| fields.checked_add(body))
            .filter(|&length| length <= LARGEST_MESSAGE)
            .ok_or(Malformed)
    }

    // The message whose other bytes are `rest`, or `None` for one that this
    // side ignores: a kind that it does not know, and the other byte order,
    // which no client on this machine has a reason to write. Any client may
    // send such a message, so it must not end the connection.
    pub(super) fn message(&self, rest: &[u8]) -> Result<Option<Message>, Malformed> {
        let Some(kind) = Kind::of(self.0[1]).filter(|_| self.0[0] == LITTLE_ENDIAN) else {
            return Ok(None);
        };
        let (fields, _) = self.lengths()?;
        let body_at = fields.next_multiple_of(8);
        let mut message = Message::new(kind, Body::default());
        message.wants_reply = kind == Kind::Call && self.0[2] & NO_REPLY_EXPECTED == 0;
        message.serial = Decoder::new(&self.0[8..12]).read()?;
        // The fields start at byte 16, a multiple of eight.
        let mut fields = Decoder::new(rest.get(..fields).ok_or(Malformed)?);
        while !fields.is_at_end() {
            let (code, value) = fields.read()?;
            message.take_field(code, &value)?;
        }
        message.body.bytes = rest.get(body_at..).ok_or(Malformed)?.to_vec();
        Ok(Some(message))
    }
}
