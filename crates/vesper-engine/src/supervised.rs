// SPDX-License-Identifier: MPL-2.0
//! One supervised Linux sign-in with immediate logout. No chat client is exposed.

mod device;

use crate::{
    Credentials, LoginError,
    login::{self, Grant},
};
use std::{
    io::{self, IsTerminal},
    net::SocketAddrV4,
};

pub const CHANNEL: &str = "Vesper Linux Terminal";
pub const ENDPOINT: &str = "https://login.agni.lindenlab.com/cgi-bin/login.cgi";

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Confirmed { challenged: bool },
    Unconfirmed,
}

/// The terminal must disclose the destination and data before asking for approval.
pub trait Prompts {
    fn confirm(&self) -> bool;
    fn credentials(&self) -> Result<Credentials, LoginError>;
    fn code(&self) -> Result<String, LoginError>;
    fn cancelled(&self) -> bool;
}

/// No Linux fields or credentials are read before approval. A grant arriving
/// after cancellation still goes through immediate logout.
pub fn sign_in_and_out(prompts: &impl Prompts) -> Result<Outcome, &'static str> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()) {
        return Err("An interactive terminal is required.");
    }
    if [
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "OPENSSL_CONF",
        "OPENSSL_MODULES",
        "SSLKEYLOGFILE",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        return Err("Custom TLS settings are unsupported.");
    }
    attempt(
        &device::Linux,
        prompts,
        |url, body| {
            // A fresh agent per submission prevents reuse of a stale connection.
            login::post(&login::agent("https")?, url, body)
        },
        |grant| immediate_logout(grant).unwrap_or(false),
    )
}

fn attempt(
    source: &impl device::Source,
    prompts: &impl Prompts,
    mut post: impl FnMut(&str, String) -> Result<Grant, LoginError>,
    logout: impl FnOnce(Grant) -> bool,
) -> Result<Outcome, &'static str> {
    if !prompts.confirm() || prompts.cancelled() {
        return Err("Cancelled before sign-in.");
    }
    let fields =
        device::fields(source).ok_or("Required Linux fields unavailable. Nothing sent.")?;
    if prompts.cancelled() {
        return Err("Cancelled before sign-in.");
    }
    let credentials = prompts
        .credentials()
        .map_err(|_| "Cancelled before sign-in.")?;
    let mut challenged = false;
    let result = login::authenticate(
        "https",
        || {
            if prompts.cancelled() {
                return Err(LoginError::Cancelled);
            }
            challenged = true;
            prompts.code()
        },
        |token| {
            if prompts.cancelled() {
                return Err(LoginError::Cancelled);
            }
            post(
                ENDPOINT,
                login::request_body(&credentials, token, CHANNEL, &fields),
            )
        },
    );
    drop(credentials);
    drop(fields);
    let grant = result.map_err(|error| match error {
        LoginError::Cancelled | LoginError::CodeInput => "Sign-in cancelled.",
        LoginError::InvalidCode => "Invalid code format. Stopped.",
        LoginError::MfaRequired => "Another code was requested. Stopped.",
        LoginError::Rejected { reason, .. } if reason == "tos" || reason == "critical" => {
            "Terms or a required notice need review. Nothing accepted."
        }
        LoginError::Rejected { .. } => "Sign-in refused.",
        _ => "Sign-in outcome unknown. Check account status before any further attempt.",
    })?;
    // Never pass an untrusted or incomplete grant to the UDP layer.
    if !permitted(grant.simulator)
        || grant.pass.circuit_code == 0
        || grant.pass.agent.agent_id == [0; 16]
        || grant.pass.agent.session_id == [0; 16]
        || grant.pass.agent.agent_id == grant.pass.agent.session_id
    {
        return Err("Unsafe or incomplete simulator grant. Logout unconfirmed.");
    }
    Ok(if logout(grant) {
        Outcome::Confirmed { challenged }
    } else {
        Outcome::Unconfirmed
    })
}

// Only the authenticated login response may select a simulator. Exclude IANA
// special-purpose IPv4 networks, multicast and ports outside the simulator range.
fn permitted(simulator: SocketAddrV4) -> bool {
    (12000..=29999).contains(&simulator.port())
        && !matches!(
            simulator.ip().octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 31, 196, _]
                | [192, 52, 193, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [192, 175, 48, _]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        )
}

// A private, synchronous session has no chat input, no background task and no
// socket left behind when we return. Only the connected peer can answer.
fn immediate_logout(grant: Grant) -> io::Result<bool> {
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
    let mut buffer = [0; 65535];
    loop {
        while let Some(packet) = session.poll_transmit() {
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
                let _ = session.receive(&buffer[..len], now);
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

#[cfg(test)]
mod tests;
