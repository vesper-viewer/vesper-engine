// SPDX-License-Identifier: MPL-2.0
use crate::prompt::Field;
use std::{
    io::{self, IsTerminal, Write},
    num::NonZeroU16,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use vesper_engine::{
    Client, CloseReason, Credentials, Event, LoginError, VIEWER_CHANNEL, VIEWER_VERSION,
};

pub(super) fn run(port: NonZeroU16) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()) {
        return Err("login rehearsal requires an interactive terminal".into());
    }
    static CANCELLED: AtomicBool = AtomicBool::new(false);
    let cancelled = || CANCELLED.load(Ordering::SeqCst);
    let (client, events) = Client::new();
    let client = Arc::new(client);
    let on_signal = Arc::clone(&client);
    ctrlc::set_handler(move || {
        CANCELLED.store(true, Ordering::SeqCst);
        on_signal.log_out();
    })?;
    writeln!(
        io::stderr(),
        "{VIEWER_CHANNEL} {VIEWER_VERSION}\n\
         Offline rehearsal at https://127.0.0.1:{port}/cgi-bin/login.cgi\n\
         Use disposable test data only. Never enter a real account or code.\n\
         Only the password is hidden. Empty input cancels.\n\
         This signs out immediately. No chat or terms acceptance."
    )?;
    if Field::Confirmation("Type REHEARSE to continue: ").read(cancelled)? != "REHEARSE" {
        return Err(LoginError::Cancelled.into());
    }
    let name = Field::Username("Test username: ").read(cancelled)?;
    let (first, last) = name.split_once(['.', ' ']).unwrap_or((&name, "Resident"));
    if first.is_empty()
        || last.is_empty()
        || last.contains(['.', ' '])
        || name.chars().any(char::is_control)
    {
        return Err("use a test username or first.last".into());
    }
    let credentials = Credentials {
        first_name: first.into(),
        last_name: last.into(),
        password: Field::Password("Test password: ").read(cancelled)?,
    };

    drop(name);
    let mut prompted = false;
    client.rehearse_login(port, credentials, || {
        prompted = true;
        Field::Code.read(cancelled)
    })?;
    let status = if prompted {
        "Login accepted after a code."
    } else {
        "Login accepted without a code."
    };
    // Consume no chat input and never display anything returned by the server.
    for event in events {
        if let Event::Closed(reason) = event {
            if reason == CloseReason::LoggedOut {
                writeln!(io::stdout(), "{status} Logout confirmed.")?;
                return Ok(ExitCode::SUCCESS);
            }
            break;
        }
    }
    Err(format!("{status} Logout was not confirmed.").into())
}
