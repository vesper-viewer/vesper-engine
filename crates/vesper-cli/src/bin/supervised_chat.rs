// SPDX-License-Identifier: MPL-2.0
use std::process::ExitCode;

#[cfg(target_os = "linux")]
#[path = "../consent.rs"]
mod consent;
#[cfg(target_os = "linux")]
#[path = "../credentials.rs"]
mod credentials;
#[cfg(target_os = "linux")]
#[path = "../exchange.rs"]
mod exchange;
#[cfg(target_os = "linux")]
#[path = "../prompt.rs"]
mod prompt;

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("The private chat check requires Linux.");
    ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    match terminal::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            use std::io::Write;
            if let Ok(mut tty) = std::fs::File::options().write(true).open("/dev/tty") {
                let _ = writeln!(tty, "{error}");
            } else {
                eprintln!("{error}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
mod terminal {
    use crate::{
        credentials,
        exchange::{self, cancelled},
        prompt::Field,
    };
    use std::io::{self, IsTerminal, Write};
    use vesper_engine::{
        Conversation, Credentials, LoginError, Uuid,
        supervised::{Chat, ChatPrompts, Prompts},
    };

    struct Terminal {
        peer: Uuid,
    }

    impl ChatPrompts for Terminal {
        fn peer(&self) -> Uuid {
            self.peer
        }
    }

    impl Prompts for Terminal {
        fn cancelled(&self) -> bool {
            cancelled()
        }

        fn confirm(&self) -> bool {
            crate::consent::confirm(Some(self.peer), |field| field.read(cancelled))
        }

        fn credentials(&self) -> Result<Credentials, LoginError> {
            credentials::credentials(|field| field.read(cancelled))
        }

        fn code(&self) -> Result<String, LoginError> {
            Field::Code.read(cancelled)
        }
    }

    pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
        crate::consent::no_arguments(std::env::args_os().skip(1))?;
        if !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal())
        {
            return Err("Use a private interactive terminal.".into());
        }
        let mut tty = exchange::terminal()?;
        writeln!(
            tty,
            "Private Second Life chat check. Stop unless this session and peer are approved."
        )?;
        let peer = exchange::peer("Consenting peer UUID: ")?;
        let (session, events) = Chat::sign_in(&Terminal { peer })?;
        exchange::Exchange {
            tty,
            events,
            me: session.avatar(),
            peer,
        }
        .run(
            |to, text| match to {
                Conversation::Nearby => session.send_nearby(text),
                Conversation::Im(_) => session.send_im(text),
            },
            || session.log_out(),
            || session.entry_failed(),
        )
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn each_prompt_accepts_only_its_own_phrase() {
    use vesper_engine::Uuid;
    for (peer, phrase) in [
        (None, "SIGN IN ONCE"),
        (Some(Uuid::from_bytes([0x33; 16])), "CHAT ONCE"),
    ] {
        for answer in ["", "SIGN IN ONCE", "CHAT ONCE", "CHAT ONCE\n"] {
            assert_eq!(
                consent::confirm(peer, |_| Ok(answer.into())),
                answer == phrase
            );
        }
    }
}
