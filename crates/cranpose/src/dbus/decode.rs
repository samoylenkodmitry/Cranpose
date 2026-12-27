use super::encode::{Dict, ObjectPath, Wire, signature_of};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a malformed D-Bus value")]
pub(crate) struct Malformed;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Decoder<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Decoder<'a> {
    // `bytes` start at a multiple of eight in their message.
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub(crate) fn read<T: Decode<'a>>(&mut self) -> Result<T, Malformed> {
        T::decode(self)
    }

    pub(super) const fn is_at_end(&self) -> bool {
        self.at >= self.bytes.len()
    }

    fn align(&mut self, align: usize) {
        self.at = self.at.next_multiple_of(align);
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], Malformed> {
        let end = self.at.checked_add(length).ok_or(Malformed)?;
        let taken = self.bytes.get(self.at..end).ok_or(Malformed)?;
        self.at = end;
        Ok(taken)
    }

    fn number<const N: usize>(&mut self) -> Result<[u8; N], Malformed> {
        self.align(N);
        self.take(N)?.try_into().map_err(|_| Malformed)
    }

    fn length(&mut self) -> Result<usize, Malformed> {
        usize::try_from(self.read::<u32>()?).map_err(|_| Malformed)
    }

    fn text(&mut self, length: usize) -> Result<&'a str, Malformed> {
        let text = std::str::from_utf8(self.take(length)?).map_err(|_| Malformed)?;
        (self.take(1)? == [0]).then_some(text).ok_or(Malformed)
    }

    pub(super) fn signature(&mut self) -> Result<&'a str, Malformed> {
        let length = usize::from(self.read::<u8>()?);
        self.text(length)
    }

    // The items of an array whose items align at `align`.
    fn array<T>(
        &mut self,
        align: usize,
        mut item: impl FnMut(&mut Self) -> Result<T, Malformed>,
    ) -> Result<Vec<T>, Malformed> {
        let length = self.length()?;
        self.align(align);
        let end = self.at.checked_add(length).ok_or(Malformed)?;
        if end > self.bytes.len() {
            return Err(Malformed);
        }
        let mut items = Vec::new();
        while self.at < end {
            items.push(item(self)?);
        }
        (self.at == end).then_some(items).ok_or(Malformed)
    }

    // Steps over the value of the first complete type of `signature` and
    // returns the rest of the signature. `depth` bounds the containers.
    fn skip<'s>(&mut self, signature: &'s str, depth: usize) -> Result<&'s str, Malformed> {
        let depth = depth.checked_sub(1).ok_or(Malformed)?;
        let (code, rest) = split_first(signature)?;
        match code {
            b'y' => self.take(1).map(|_| rest),
            b'n' | b'q' => self.number::<2>().map(|_| rest),
            b'b' | b'i' | b'u' | b'h' => self.number::<4>().map(|_| rest),
            b'x' | b't' | b'd' => self.number::<8>().map(|_| rest),
            b's' | b'o' => self.read::<&str>().map(|_| rest),
            b'g' => self.signature().map(|_| rest),
            b'v' => {
                let held = self.signature()?;
                let after = self.skip(held, depth)?;
                after.is_empty().then_some(rest).ok_or(Malformed)
            }
            b'(' | b'{' => {
                self.align(8);
                let mut fields = fields_of(rest)?;
                while !fields.starts_with([')', '}']) {
                    fields = self.skip(fields, depth)?;
                }
                split_first(fields).map(|(_, rest)| rest)
            }
            b'a' => {
                let (item, _) = split_first(rest)?;
                // An empty array says nothing of its items' bytes, so their
                // type is stepped over in the signature alone.
                let after = complete_type(rest, depth)?;
                self.array(alignment(item)?, |items| {
                    items.skip(rest, depth).map(|_| ())
                })?;
                Ok(after)
            }
            _ => Err(Malformed),
        }
    }
}

const MOST_CONTAINERS: usize = 64;

fn split_first(signature: &str) -> Result<(u8, &str), Malformed> {
    let code = *signature.as_bytes().first().ok_or(Malformed)?;
    Ok((code, signature.get(1..).ok_or(Malformed)?))
}

fn alignment(code: u8) -> Result<usize, Malformed> {
    Ok(match code {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b'h' | b's' | b'o' | b'a' => 4,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => return Err(Malformed),
    })
}

// A structure without fields has no bytes, so an array of them has no end.
fn fields_of(rest: &str) -> Result<&str, Malformed> {
    (!rest.starts_with([')', '}']))
        .then_some(rest)
        .ok_or(Malformed)
}

// What follows the first complete type of `signature`.
fn complete_type(signature: &str, depth: usize) -> Result<&str, Malformed> {
    let depth = depth.checked_sub(1).ok_or(Malformed)?;
    let (code, rest) = split_first(signature)?;
    match code {
        b'a' => complete_type(rest, depth),
        b'(' | b'{' => {
            let mut fields = fields_of(rest)?;
            while !fields.starts_with([')', '}']) {
                fields = complete_type(fields, depth)?;
            }
            split_first(fields).map(|(_, rest)| rest)
        }
        _ => alignment(code).map(|_| rest),
    }
}

pub(super) fn complete_types(mut signature: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let rest = complete_type(signature, MOST_CONTAINERS).ok()?;
        let first = signature.get(..signature.len() - rest.len())?;
        signature = rest;
        Some(first)
    })
}

pub(crate) trait Decode<'a>: Wire + Sized {
    fn decode(from: &mut Decoder<'a>) -> Result<Self, Malformed>;
}

macro_rules! numbers {
    ($($number:ty),*) => {$(
        impl Decode<'_> for $number {
            fn decode(from: &mut Decoder<'_>) -> Result<Self, Malformed> {
                from.number().map(Self::from_le_bytes)
            }
        }
    )*};
}

numbers!(u8, i32, u32, i64, f64);

impl Decode<'_> for bool {
    fn decode(from: &mut Decoder<'_>) -> Result<Self, Malformed> {
        match from.read::<u32>()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Malformed),
        }
    }
}

impl<'a> Decode<'a> for &'a str {
    fn decode(from: &mut Decoder<'a>) -> Result<Self, Malformed> {
        let length = from.length()?;
        from.text(length)
    }
}

impl Decode<'_> for String {
    fn decode(from: &mut Decoder<'_>) -> Result<Self, Malformed> {
        from.read::<&str>().map(str::to_owned)
    }
}

impl Decode<'_> for ObjectPath {
    fn decode(from: &mut Decoder<'_>) -> Result<Self, Malformed> {
        from.read::<String>().map(|path| Self(path.into()))
    }
}

impl<'a, T: Decode<'a>> Decode<'a> for Vec<T> {
    fn decode(from: &mut Decoder<'a>) -> Result<Self, Malformed> {
        from.array(T::ALIGN, Decoder::read)
    }
}

impl<'a, K: Decode<'a>, V: Decode<'a>> Decode<'a> for Dict<K, V> {
    fn decode(from: &mut Decoder<'a>) -> Result<Self, Malformed> {
        from.array(8, |items| {
            items.align(8);
            Ok((items.read()?, items.read()?))
        })
        .map(Self)
    }
}

macro_rules! structs {
    ($(($($name:ident),*))*) => {$(
        impl<'a, $($name: Decode<'a>),*> Decode<'a> for ($($name,)*) {
            fn decode(from: &mut Decoder<'a>) -> Result<Self, Malformed> {
                from.align(8);
                Ok(($(from.read::<$name>()?,)*))
            }
        }
    )*};
}

structs! {
    (A)
    (A, B)
    (A, B, C)
    (A, B, C, D)
    (A, B, C, D, E)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Received<'a> {
    signature: &'a str,
    value: Decoder<'a>,
}

impl<'a> Received<'a> {
    pub(crate) fn get<T: Decode<'a>>(&self) -> Option<T> {
        let mut value = self.value;
        (self.signature == signature_of::<T>())
            .then(|| value.read().ok())
            .flatten()
    }

    // The signature that the value itself is.
    pub(super) fn signature_text(&self) -> Option<&'a str> {
        let mut value = self.value;
        (self.signature == "g")
            .then(|| value.signature().ok())
            .flatten()
    }
}

impl Wire for Received<'_> {
    const ALIGN: usize = 1;

    fn push_signature(out: &mut String) {
        out.push('v');
    }
}

impl<'a> Decode<'a> for Received<'a> {
    fn decode(from: &mut Decoder<'a>) -> Result<Self, Malformed> {
        let signature = from.signature()?;
        let value = *from;
        let rest = from.skip(signature, MOST_CONTAINERS)?;
        rest.is_empty()
            .then_some(Self { signature, value })
            .ok_or(Malformed)
    }
}
