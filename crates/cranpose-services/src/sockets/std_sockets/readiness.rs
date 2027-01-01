use std::{io, thread};

use mio::{Events, Interest, Poll, Token, Waker, event::Source};

use super::super::{SocketError, SocketReadyListener};

const READY: Token = Token(0);
const STOP: Token = Token(1);

pub(super) struct Subscription(Waker);

pub(super) fn subscribe(
    slot: &mut Option<Subscription>,
    socket: &mut impl Source,
    interest: Interest,
    listener: SocketReadyListener,
) -> Result<(), SocketError> {
    if slot.is_some() {
        return Err(SocketError::Io("Socket listener already registered".into()));
    }
    let poll = Poll::new()?;
    let stop = Waker::new(poll.registry(), STOP)?;
    poll.registry().register(socket, READY, interest)?;
    thread::Builder::new()
        .name("cranpose-socket".into())
        .spawn(move || receive(poll, &listener))?;
    *slot = Some(Subscription(stop));
    Ok(())
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Err(error) = self.0.wake() {
            log::debug!("Socket event source already closed: {error}");
        }
    }
}

fn receive(mut poll: Poll, listener: &SocketReadyListener) {
    let mut events = Events::with_capacity(2);
    loop {
        if let Err(error) = poll.poll(&mut events, None) {
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            listener.notify(Err(error.into()));
            return;
        }
        if events.iter().any(|event| event.token() == STOP) {
            return;
        }
        if events.iter().any(|event| event.token() == READY) {
            listener.notify(Ok(()));
        }
    }
}
