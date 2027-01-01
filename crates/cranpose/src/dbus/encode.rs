use std::borrow::Cow;

// The alignment of a type counts from the start of the message, whose header
// ends at a multiple of eight.
pub(super) fn pad(out: &mut Vec<u8>, align: usize) {
    out.resize(out.len().next_multiple_of(align), 0);
}

// A D-Bus message holds at most 128 MiB, so a length of 32 bits is enough.
pub(super) fn push_length(out: &mut Vec<u8>, length: usize) {
    let length = u32::try_from(length).unwrap_or(u32::MAX);
    out.extend_from_slice(&length.to_le_bytes());
}

pub(crate) trait Wire {
    const ALIGN: usize;

    fn push_signature(out: &mut String);
}

pub(crate) trait Encode: Wire {
    fn encode(&self, out: &mut Vec<u8>);
}

pub(crate) fn signature_of<T: Wire>() -> String {
    let mut signature = String::new();
    T::push_signature(&mut signature);
    signature
}

macro_rules! numbers {
    ($($number:ty: $code:literal),*) => {$(
        impl Wire for $number {
            const ALIGN: usize = size_of::<Self>();

            fn push_signature(out: &mut String) {
                out.push($code);
            }
        }

        impl Encode for $number {
            fn encode(&self, out: &mut Vec<u8>) {
                pad(out, Self::ALIGN);
                out.extend_from_slice(&self.to_le_bytes());
            }
        }
    )*};
}

numbers!(u8: 'y', i32: 'i', u32: 'u', i64: 'x', f64: 'd');

impl Wire for bool {
    const ALIGN: usize = 4;

    fn push_signature(out: &mut String) {
        out.push('b');
    }
}

impl Encode for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        u32::from(*self).encode(out);
    }
}

impl Wire for &str {
    const ALIGN: usize = 4;

    fn push_signature(out: &mut String) {
        out.push('s');
    }
}

impl Encode for &str {
    fn encode(&self, out: &mut Vec<u8>) {
        pad(out, 4);
        push_length(out, self.len());
        out.extend_from_slice(self.as_bytes());
        out.push(0);
    }
}

impl Wire for String {
    const ALIGN: usize = 4;

    fn push_signature(out: &mut String) {
        <&str>::push_signature(out);
    }
}

impl Encode for String {
    fn encode(&self, out: &mut Vec<u8>) {
        self.as_str().encode(out);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObjectPath(pub(crate) Cow<'static, str>);

impl ObjectPath {
    pub(crate) const fn fixed(path: &'static str) -> Self {
        Self(Cow::Borrowed(path))
    }
}

impl Wire for ObjectPath {
    const ALIGN: usize = 4;

    fn push_signature(out: &mut String) {
        out.push('o');
    }
}

impl Encode for ObjectPath {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.as_ref().encode(out);
    }
}

pub(super) fn encode_signature(signature: &str, out: &mut Vec<u8>) {
    debug_assert!(signature.len() < 256, "a signature's length is one byte");
    out.push(u8::try_from(signature.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(signature.as_bytes());
    out.push(0);
}

fn encode_array<T: Encode>(items: &[T], out: &mut Vec<u8>) {
    pad(out, 4);
    let length_at = out.len();
    out.extend_from_slice(&[0; 4]);
    pad(out, T::ALIGN);
    let start = out.len();
    for item in items {
        item.encode(out);
    }
    // The length leaves out the padding ahead of the first item.
    let length = u32::try_from(out.len() - start).unwrap_or(u32::MAX);
    out[length_at..length_at + 4].copy_from_slice(&length.to_le_bytes());
}

impl<T: Wire> Wire for Vec<T> {
    const ALIGN: usize = 4;

    fn push_signature(out: &mut String) {
        out.push('a');
        T::push_signature(out);
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_array(self, out);
    }
}

// A D-Bus dictionary, in the order in which it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dict<K, V>(pub(crate) Vec<(K, V)>);

impl<K: Wire, V: Wire> Wire for Dict<K, V> {
    const ALIGN: usize = 4;

    fn push_signature(out: &mut String) {
        out.push_str("a{");
        K::push_signature(out);
        V::push_signature(out);
        out.push('}');
    }
}

impl<K: Encode, V: Encode> Encode for Dict<K, V> {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_array(&self.0, out);
    }
}

macro_rules! structs {
    ($(($($name:ident $index:tt),*))*) => {$(
        impl<$($name: Wire),*> Wire for ($($name,)*) {
            const ALIGN: usize = 8;

            fn push_signature(out: &mut String) {
                out.push('(');
                $($name::push_signature(out);)*
                out.push(')');
            }
        }

        impl<$($name: Encode),*> Encode for ($($name,)*) {
            fn encode(&self, out: &mut Vec<u8>) {
                pad(out, 8);
                $(self.$index.encode(out);)*
            }
        }
    )*};
}

structs! {
    (A 0)
    (A 0, B 1)
    (A 0, B 1, C 2)
    (A 0, B 1, C 2, D 3)
    (A 0, B 1, C 2, D 3, E 4)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9)
}

// No arguments. D-Bus has no such type, so it stands in no other value.
impl Wire for () {
    const ALIGN: usize = 8;

    fn push_signature(out: &mut String) {
        out.push_str("()");
    }
}

impl Encode for () {
    fn encode(&self, _out: &mut Vec<u8>) {}
}

trait AnyValue: Send {
    fn encode_any(&self, out: &mut Vec<u8>);
}

impl<T: Encode + Send> AnyValue for T {
    fn encode_any(&self, out: &mut Vec<u8>) {
        encode_signature(&signature_of::<T>(), out);
        self.encode(out);
    }
}

pub(crate) struct Variant(Box<dyn AnyValue>);

impl Variant {
    pub(crate) fn new(value: impl Encode + Send + 'static) -> Self {
        Self(Box::new(value))
    }
}

impl Wire for Variant {
    const ALIGN: usize = 1;

    fn push_signature(out: &mut String) {
        out.push('v');
    }
}

impl Encode for Variant {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode_any(out);
    }
}
