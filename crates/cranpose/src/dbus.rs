//! The parts of D-Bus that a Cranpose app uses on Linux: a blocking
//! connection to a bus over its Unix socket, typed values in the wire format,
//! and objects with their interfaces for the clients of the app.

mod address;
mod connection;
mod decode;
mod encode;
mod message;
mod object;

pub(crate) use address::BusAddress;
pub(crate) use connection::{BusError, Connection, Destination, Sender};
pub(crate) use decode::{Decoder, Received};
pub(crate) use encode::{Dict, Encode, ObjectPath, Variant};
pub(crate) use message::{Body, Kind, Message};
pub(crate) use object::{
    Access, Answer, Change, Interface, Member, Refusal, answer, answer_above, method, property,
    refused,
};

#[cfg(test)]
#[path = "tests/dbus_tests.rs"]
mod tests;
