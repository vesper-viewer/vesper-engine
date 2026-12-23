// SPDX-License-Identifier: MPL-2.0
use std::process::ExitCode;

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
    use super::prompt::Field;
    use std::{
        collections::HashMap,
        fs::File,
        io::{self, IsTerminal, Write},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc::{Receiver, RecvTimeoutError},
        },
        time::Duration,
    };
    use vesper_engine::{
        Client, CloseReason, Conversation, Credentials, Event, Fixture, LoginError, SendId,
        SpeakerKind, Uuid, VIEWER_CHANNEL, VIEWER_VERSION,
    };

    static CANCELLED: AtomicBool = AtomicBool::new(false);
    fn cancelled() -> bool {
        CANCELLED.load(Ordering::SeqCst)
    }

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
        let tty = File::options().write(true).open("/dev/tty")?;
        ctrlc::set_handler(|| CANCELLED.store(true, Ordering::SeqCst))?;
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
        let peer = Field::Confirmation("Test peer UUID: ".into()).read(cancelled)?;
        let peer = peer
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil() && peer.eq_ignore_ascii_case(&id.to_string()))
            .ok_or("Use the test peer's full UUID.")?;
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
        let mut chat = Chat {
            client,
            events,
            tty,
            peer,
            closed: None,
            pending: HashMap::new(),
            number: 0,
        };
        let mut result = if person.id == peer {
            Err(io::Error::other("The selected peer is your own avatar."))
        } else {
            chat.interact(person.id)
        };
        chat.client.log_out();
        while chat.closed.is_none() {
            let event = chat.events.recv().map_err(|_| "Logout unconfirmed.")?;
            if let Err(error) = chat.show(event) {
                result = Err(error);
            }
        }
        if chat.closed != Some(CloseReason::LoggedOut) {
            return Err(
                "Logout unconfirmed. Check session status before any further attempt.".into(),
            );
        }
        writeln!(chat.tty, "Logout confirmed.")?;
        result?;
        Ok(())
    }

    struct Chat {
        client: Client,
        events: Receiver<Event>,
        tty: File,
        peer: Uuid,
        closed: Option<CloseReason>,
        pending: HashMap<SendId, u64>,
        number: u64,
    }

    impl Chat {
        fn show(&mut self, event: Event) -> io::Result<()> {
            match event {
                Event::Closed(reason) => self.closed = Some(reason),
                Event::Message {
                    conversation,
                    from,
                    text,
                } if from.id == self.peer => {
                    let source = match (conversation, from.kind) {
                        (Conversation::Nearby, SpeakerKind::Avatar) => "Nearby",
                        (Conversation::Im(id), SpeakerKind::Avatar) if id == self.peer => "IM",
                        (Conversation::Im(id), SpeakerKind::System) if id == self.peer => "System",
                        _ => return Ok(()),
                    };
                    writeln!(self.tty, "\n[{source} {}] {text:?}", self.peer)?;
                }
                Event::Acknowledged(id) | Event::Unconfirmed(id) => {
                    if let Some(n) = self.pending.remove(&id) {
                        let status = if matches!(event, Event::Acknowledged(_)) {
                            "Region acknowledged. Recipient delivery unknown."
                        } else {
                            "Unconfirmed. It may have arrived. No automatic resend."
                        };
                        writeln!(self.tty, "\n#{n} {status}")?;
                    }
                }
                _ => {}
            }
            Ok(())
        }

        fn read(&mut self, label: String) -> Option<String> {
            Field::Confirmation(label)
                .read(|| {
                    while !cancelled()
                        && self.closed.is_none()
                        && let Ok(event) = self.events.try_recv()
                    {
                        if self.show(event).is_err() {
                            return true;
                        }
                    }
                    cancelled() || self.closed.is_some()
                })
                .ok()
        }

        fn interact(&mut self, me: Uuid) -> io::Result<()> {
            while !cancelled() {
                match self.events.recv_timeout(Duration::from_millis(100)) {
                    Ok(Event::Active { .. }) => break,
                    Ok(event) => {
                        self.show(event)?;
                        if self.closed.is_some() {
                            return Ok(());
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(io::Error::other("Session ended."));
                    }
                }
            }
            if cancelled() {
                return Ok(());
            }
            writeln!(
                self.tty,
                "Your ID {me}\nOnly messages from peer {} are shown.\n/nearby TEXT is public. /im TEXT is direct. /quit signs out.",
                self.peer
            )?;
            while let Some(line) = self.read("Draft> ".into()) {
                if line == "/quit" {
                    break;
                }
                let Some((to, text)) = draft(&line, self.peer) else {
                    writeln!(self.tty, "Not sent. Use /nearby TEXT, /im TEXT or /quit.")?;
                    continue;
                };
                let (destination, confirm) = match to {
                    Conversation::Nearby => ("PUBLIC Nearby".to_owned(), "SEND NEARBY"),
                    Conversation::Im(id) => (format!("Direct IM to {id}"), "SEND IM"),
                };
                let Some(answer) = self.read(format!(
                    "{destination} {text:?}\nType {confirm} to send or cancel to discard: "
                )) else {
                    break;
                };
                if answer == "/quit" || cancelled() {
                    break;
                }
                if answer != confirm {
                    writeln!(self.tty, "Draft discarded.")?;
                    continue;
                }
                match self.client.send(to, text) {
                    Ok(id) => {
                        self.number += 1;
                        self.pending.insert(id, self.number);
                        writeln!(self.tty, "#{} queued for {destination}.", self.number)?;
                    }
                    Err(error) => writeln!(self.tty, "Not sent. {error}")?,
                }
            }
            Ok(())
        }
    }

    fn draft(line: &str, peer: Uuid) -> Option<(Conversation, &str)> {
        let (command, text) = line.split_once(' ')?;
        if text.trim().is_empty() || text.chars().any(char::is_control) {
            return None;
        }
        let to = match command {
            "/nearby" => Conversation::Nearby,
            "/im" if text.split_whitespace().next()?.parse::<Uuid>().is_err() => {
                Conversation::Im(peer)
            }
            _ => return None,
        };
        Some((to, text))
    }
}
