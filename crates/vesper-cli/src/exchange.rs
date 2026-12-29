// SPDX-License-Identifier: MPL-2.0
use crate::prompt::Field;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::Duration,
};
use vesper_engine::{CloseReason, Conversation, Event, SendError, SendId, SpeakerKind, Uuid};

static CANCELLED: AtomicBool = AtomicBool::new(false);

pub fn cancelled() -> bool {
    CANCELLED.load(Ordering::SeqCst)
}

pub fn terminal() -> Result<File, Box<dyn std::error::Error>> {
    let tty = File::options().write(true).open("/dev/tty")?;
    ctrlc::set_handler(|| CANCELLED.store(true, Ordering::SeqCst))?;
    Ok(tty)
}

pub fn peer(label: &str) -> Result<Uuid, Box<dyn std::error::Error>> {
    let peer = Field::Confirmation(label.into()).read(cancelled)?;
    peer.parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil() && peer.eq_ignore_ascii_case(&id.to_string()))
        .ok_or_else(|| "Use the peer's full UUID.".into())
}

pub struct Exchange {
    pub tty: File,
    pub events: Receiver<Event>,
    pub peer: Uuid,
    pub me: Uuid,
}

impl Exchange {
    pub fn run(
        self,
        send: impl Fn(Conversation, &str) -> Result<SendId, SendError>,
        logout: impl FnOnce(),
        entry_failed: impl FnOnce() -> bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let Self {
            tty,
            events,
            peer,
            me,
        } = self;
        let mut chat = Chat {
            events,
            tty,
            peer,
            closed: None,
            pending: HashMap::new(),
            number: 0,
        };
        let mut result = if me == peer {
            Err(io::Error::other("The selected peer is your own avatar."))
        } else {
            chat.interact(me, send)
        };
        let restore = chat.tty.write_all(b"\x1b[?2004l");
        logout();
        while chat.closed.is_none() {
            let event = chat.events.recv().map_err(|_| "Logout unconfirmed.")?;
            if let Err(error) = chat.show(event) {
                result = Err(error);
            }
        }
        if chat.closed != Some(CloseReason::LoggedOut) {
            if entry_failed() {
                writeln!(chat.tty, "Chat never became active.")?;
            }
            return Err(
                "Logout unconfirmed. Check session status before any further attempt.".into(),
            );
        }
        writeln!(chat.tty, "Logout confirmed.")?;
        if entry_failed() {
            return Err("Chat never became active.".into());
        }
        result?;
        restore?;
        Ok(())
    }
}

struct Chat {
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
                ..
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

    fn interact(
        &mut self,
        me: Uuid,
        send: impl Fn(Conversation, &str) -> Result<SendId, SendError>,
    ) -> io::Result<()> {
        while !cancelled() {
            match self.events.recv_timeout(Duration::from_millis(100)) {
                Ok(Event::Active { .. }) => break,
                Ok(event) => {
                    self.show(event)?;
                    if self.closed.is_some() && !cancelled() {
                        return Err(io::Error::other("Chat never became active."));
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
        self.tty.write_all(b"\x1b[?2004h")?;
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
            let confirm = confirmation(confirm)?;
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
            match send(to, text) {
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

fn confirmation(label: &str) -> io::Result<String> {
    let mut bytes = [0; 4];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!(
        "{label} {:06}",
        u32::from_ne_bytes(bytes) % 1_000_000
    ))
}

fn draft(line: &str, peer: Uuid) -> Option<(Conversation, &str)> {
    let (command, text) = line.split_once(' ')?;
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    let to = match command {
        "/nearby" => Conversation::Nearby,
        "/im" if text.split_whitespace().next()?.parse::<Uuid>().is_err() => Conversation::Im(peer),
        _ => return None,
    };
    Some((to, text))
}

#[test]
fn only_an_explicit_destination_can_create_a_draft() {
    let peer = Uuid::from_bytes([0x33; 16]);
    assert_eq!(
        draft("/nearby hello", peer),
        Some((Conversation::Nearby, "hello"))
    );
    assert_eq!(
        draft("/im hello", peer),
        Some((Conversation::Im(peer), "hello"))
    );
    for line in [
        "bare text",
        "/im",
        "/im   ",
        "/nearby ",
        "/IM wrong",
        "/im hello\nSEND IM",
        "/nearby \x1b[2J",
        "/im 11111111-1111-1111-1111-111111111111 wrong",
    ] {
        assert_eq!(draft(line, peer), None);
    }
}
