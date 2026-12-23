// SPDX-License-Identifier: MPL-2.0
use std::{
    io::{self, IsTerminal, Write},
    num::NonZeroU16,
    process::ExitCode,
    sync::Arc,
};
use vesper_engine::{
    Client, CloseReason, Credentials, Event, LoginError, VIEWER_CHANNEL, VIEWER_VERSION,
};

fn hidden(label: &str) -> Result<String, Box<dyn std::error::Error>> {
    let input = rpassword::prompt_password(label).map_err(|_| LoginError::Cancelled)?;
    if input.is_empty() {
        return Err(LoginError::Cancelled.into());
    }
    Ok(input)
}

pub(super) fn run(port: NonZeroU16) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()) {
        return Err("login rehearsal requires an interactive terminal".into());
    }
    writeln!(
        io::stderr(),
        "{VIEWER_CHANNEL} {VIEWER_VERSION}\n\
         Offline rehearsal at https://127.0.0.1:{port}/cgi-bin/login.cgi\n\
         Use disposable test data only. Never enter a real account or code.\n\
         This signs out immediately. No chat or terms acceptance."
    )?;
    if hidden("Type REHEARSE to continue: ")? != "REHEARSE" {
        return Err(LoginError::Cancelled.into());
    }
    let name = hidden("Test username: ")?;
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
        password: hidden("Test password: ")?,
    };

    drop(name);
    let (client, events) = Client::new();
    let client = Arc::new(client);
    let on_signal = Arc::clone(&client);
    ctrlc::set_handler(move || on_signal.log_out())?;
    let mut prompted = false;
    client.rehearse_login(port, credentials, || {
        prompted = true;
        super::verification_code()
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
