use std::{io, thread};

use mio::{Events, Interest, Poll, Token, Waker, net::UdpSocket};

use super::super::UdpReadListener;

const RECEIVE: Token = Token(0);
const STOP: Token = Token(1);

pub(super) struct Subscription(Waker);

impl Subscription {
    pub(super) fn install(socket: &mut UdpSocket, listener: UdpReadListener) -> io::Result<Self> {
        let poll = Poll::new()?;
        let stop = Waker::new(poll.registry(), STOP)?;
        poll.registry()
            .register(socket, RECEIVE, Interest::READABLE)?;
        thread::Builder::new()
            .name("cranpose-udp".into())
            .spawn(move || receive(poll, &listener))?;
        Ok(Self(stop))
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Err(error) = self.0.wake() {
            log::debug!("UDP event source already closed: {error}");
        }
    }
}

fn receive(mut poll: Poll, listener: &UdpReadListener) {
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
        if events.iter().any(|event| event.token() == RECEIVE) {
            listener.notify(Ok(()));
        }
    }
}
