// SPDX-License-Identifier: MPL-2.0
use std::process::ExitCode;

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
    use std::{
        fs::File,
        io::{self, IsTerminal, Read, Write},
    };
    use vesper_engine::{
        Conversation, Credentials, LoginError, Uuid, VIEWER_VERSION,
        supervised::{CHANNEL, Chat, ChatPrompts, ENDPOINT, Prompts},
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
            Field::Confirmation(format!(
                "{CHANNEL} {VIEWER_VERSION} (private test)\n\
                 One real Second Life sign-in at {ENDPOINT}\n\
                 Sends your account name, password digest, a code if requested, viewer and Linux versions,\n\
                 address width, and hashes of the default network interface MAC and a disk UUID to Linden Lab.\n\
                 Your IP is visible. Your avatar, session and circuit IDs and chat travel over UDP\n\
                 to the assigned simulator. Nearby is public. Direct IMs go only to {}.\n\
                 Others may keep messages. No saved login, transcript, inbox retrieval or automatic terms acceptance.\n\
                 Continue only with approval, a consenting peer and agreement to the applicable terms.\n\
                 https://lindenlab.com/tos\nhttps://lindenlab.com/legal/second-life-terms-and-conditions\n\
                 https://go.secondlife.com/corporate/third-party-viewers\n\
                 Only the password is hidden. Empty input cancels. Do not retry an uncertain result.\n\
                 Type CHAT ONCE to continue: ", self.peer
            )).read(cancelled).is_ok_and(|s|s=="CHAT ONCE")
        }

        fn credentials(&self) -> Result<Credentials, LoginError> {
            credentials::credentials(|field| field.read(cancelled))
        }

        fn code(&self) -> Result<String, LoginError> {
            Field::Code.read(cancelled)
        }
    }

    fn confirmation(label: &str) -> io::Result<String> {
        let mut bytes = [0; 4];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(format!(
            "{label} {:06}",
            u32::from_ne_bytes(bytes) % 1_000_000
        ))
    }

    pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
        if std::env::args_os().len() != 1 {
            return Err("No arguments accepted.".into());
        }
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
        let mut terminal_mode = tty.try_clone()?;
        let (session, events) = Chat::sign_in(&Terminal { peer })?;
        let result = exchange::Exchange {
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
            |label| {
                terminal_mode.write_all(b"\x1b[?2004h")?;
                confirmation(label)
            },
        );
        let restore = terminal_mode.write_all(b"\x1b[?2004l");
        result?;
        restore?;
        Ok(())
    }
}
