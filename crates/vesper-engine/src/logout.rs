// SPDX-License-Identifier: MPL-2.0
use crate::login::Grant;
use std::io;

pub(crate) fn immediate_logout(grant: Grant) -> io::Result<bool> {
    use crate::clock;
    use vesper_proto::{CloseReason, Event, Session};
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))?;
    socket.connect(grant.simulator)?;
    let mut session = Session::new();
    session.start_login().expect("new session");
    session.log_out(clock::now());
    session
        .login_succeeded(grant.pass, clock::now())
        .expect("pending login");
    let circuit = session.circuit().expect("login succeeded");
    let mut buffer = [0; 65535];
    loop {
        while let Some((_, packet)) = session.poll_transmit() {
            socket.send(&packet)?;
        }
        while let Some(event) = session.poll_event() {
            if let Event::Closed(reason) = event {
                return Ok(reason == CloseReason::LoggedOut);
            }
        }
        let Some(deadline) = session.deadline() else {
            return Ok(false);
        };
        let wait = deadline.saturating_sub(clock::now());
        if wait.is_zero() {
            session.tick(clock::now());
            continue;
        }
        socket.set_read_timeout(Some(wait))?;
        let result = socket.recv(&mut buffer);
        let now = clock::now();
        session.tick(now);
        match result {
            Ok(len) => {
                let _ = session.receive(circuit, &buffer[..len], now);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
}
