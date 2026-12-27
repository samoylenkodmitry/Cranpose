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
        if let Some(size) = fixed_size(code) {
            self.align(size);
            return self.take(size).map(|_| rest);
        }
        match code {
            b's' | b'o' => self.read::<&str>().map(|_| rest),
            b'g' => self.signature().map(|_| rest),
            b'v' => {
                let held = self.signature()?;
                let after = self.skip(held, depth)?;
                after.is_empty().then_some(rest).ok_or(Malformed)
            }
            b'(' | b'{' => {
                self.align(8);
                after_fields(rest, |field| self.skip(field, depth))
            }
            b'a' => self.skip_array(rest, depth),
            _ => Err(Malformed),
        }
    }

    fn skip_array<'s>(&mut self, items: &'s str, depth: usize) -> Result<&'s str, Malformed> {
        let (item, _) = split_first(items)?;
        // An empty array says nothing of its items' bytes, so their type is
        // stepped over in the signature alone.
        let after = complete_type(items, depth)?;
        self.array(alignment(item)?, |bytes| {
            bytes.skip(items, depth).map(|_| ())
        })?;
        Ok(after)
    }
}

const MOST_CONTAINERS: usize = 64;

fn split_first(signature: &str) -> Result<(u8, &str), Malformed> {
    let code = *signature.as_bytes().first().ok_or(Malformed)?;
    Ok((code, signature.get(1..).ok_or(Malformed)?))
}

// The size of a value that always has the same one, which is its alignment too.
const fn fixed_size(code: u8) -> Option<usize> {
    match code {
        b'y' => Some(1),
        b'n' | b'q' => Some(2),
        b'b' | b'i' | b'u' | b'h' => Some(4),
        b'x' | b't' | b'd' => Some(8),
        _ => None,
    }
}

fn alignment(code: u8) -> Result<usize, Malformed> {
    match code {
        b'g' | b'v' => Ok(1),
        b's' | b'o' | b'a' => Ok(4),
        b'(' | b'{' => Ok(8),
        _ => fixed_size(code).ok_or(Malformed),
    }
}

// What follows the structure whose fields `signature` starts with. A structure
// without fields has no bytes, so an array of them would have no end.
fn after_fields(
    signature: &str,
    mut step: impl FnMut(&str) -> Result<&str, Malformed>,
) -> Result<&str, Malformed> {
    let mut fields = step(signature)?;
    while !fields.starts_with([')', '}']) {
        fields = step(fields)?;
    }
    split_first(fields).map(|(_, rest)| rest)
}

// What follows the first complete type of `signature`.
fn complete_type(signature: &str, depth: usize) -> Result<&str, Malformed> {
    let depth = depth.checked_sub(1).ok_or(Malformed)?;
    let (code, rest) = split_first(signature)?;
    match code {
        b'a' => complete_type(rest, depth),
        b'(' | b'{' => after_fields(rest, |field| complete_type(field, depth)),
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
