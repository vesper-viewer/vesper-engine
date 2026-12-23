// SPDX-License-Identifier: MPL-2.0
use std::process::ExitCode;

#[cfg(target_os = "linux")]
#[path = "../exchange.rs"]
mod exchange;
#[cfg(target_os = "linux")]
#[path = "../prompt.rs"]
mod prompt;

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("The chat rehearsal requires Linux.");
    ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    match chat::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
mod chat {
    use crate::{
        exchange::{self, cancelled},
        prompt::Field,
    };
    use std::io::{self, IsTerminal};
    use vesper_engine::{Client, Credentials, Fixture, LoginError, VIEWER_CHANNEL, VIEWER_VERSION};

    fn fixture() -> Result<Fixture, &'static str> {
        let usage = "Use --opensim or --https PORT with a disposable local fixture.";
        let mut args = std::env::args_os().skip(1);
        match (args.next().as_deref(), args.next(), args.next()) {
            (Some(flag), None, None) if flag == "--opensim" => Ok(Fixture::OpenSim),
            (Some(flag), Some(port), None) if flag == "--https" => port
                .to_str()
                .and_then(|s| s.parse().ok())
                .map(Fixture::Https)
                .ok_or(usage),
            _ => Err(usage),
        }
    }

    pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture()?;
        if !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal())
        {
            return Err("Use a private interactive terminal.".into());
        }
        let tty = exchange::terminal()?;
        let confirmation = Field::Confirmation(format!(
            "{VIEWER_CHANNEL} {VIEWER_VERSION}\nOffline chat rehearsal at {}\n\
             Use only synthetic users and messages. Never enter real account details.\n\
             Sends the test name, password digest and viewer version. HTTPS also sends synthetic device fields and one code if challenged.\n\
             Nearby is public. IMs go to one test avatar. No inbox retrieval or terms acceptance.\n\
             Only the password is hidden. Ctrl-C or empty input stops the rehearsal.\n\
             Type REHEARSE CHAT to continue: ",
            fixture.endpoint()
        ));
        if confirmation.read(cancelled)? != "REHEARSE CHAT" {
            return Err(LoginError::Cancelled.into());
        }
        let peer = exchange::peer("Test peer UUID: ")?;
        let name = Field::Username("Test username: ").read(cancelled)?;
        let (first, last) = name.split_once(['.', ' ']).unwrap_or((&name, "Resident"));
        if first.is_empty()
            || last.is_empty()
            || last.contains(['.', ' '])
            || name.chars().any(char::is_control)
        {
            return Err("Use a test username or first.last.".into());
        }
        let credentials = Credentials {
            first_name: first.into(),
            last_name: last.into(),
            password: Field::Password("Test password: ").read(cancelled)?,
        };
        let (client, events) = Client::new();
        let person = client.rehearse_chat(fixture, credentials, cancelled, || {
            Field::Code.read(cancelled)
        })?;
        exchange::Exchange {
            tty,
            events,
            peer,
            me: person.id,
        }
        .run(
            |to, text| client.send(to, text),
            || client.log_out(),
            |label| Ok(label.to_owned()),
        )
    }
}
