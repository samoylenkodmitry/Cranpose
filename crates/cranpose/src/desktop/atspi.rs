//! The accessibility bridge on Linux: the windows of the app as objects on
//! the AT-SPI bus, for as long as a screen reader or a like tool wants them.
//! `accesskit_atspi_common` says what an object is and what changed; the
//! modules here carry that over D-Bus.

mod adapter;
mod bus;
mod interfaces;
mod object_id;
mod objects;
mod root_interfaces;
mod signals;

pub(super) use adapter::PlatformAdapter;
