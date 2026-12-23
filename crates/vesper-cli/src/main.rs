// SPDX-License-Identifier: MPL-2.0
//! A terminal chat client for one avatar.

use std::{
    collections::HashMap,
    io::{BufRead, IsTerminal},
    process::ExitCode,
    sync::{Arc, Mutex},
    thread,
};
use vesper_engine::{
    Client, CloseReason, Conversation, Credentials, Event, SendId, Speaker, SpeakerKind, Uuid,
};

const USAGE: &str = "Usage: vesper <login URL> <first name> <last name>

Asks for the password, or reads it from the first line of piped input.";
const COMMANDS: &str = "Type a line to say it nearby.
/im <avatar ID> <text>  sends an instant message.
/profile <avatar ID>    asks the region for About and Born On.
/typing on|off [ID]     starts or stops typing nearby or in an IM.
/quit                   logs out, as do Ctrl-C and Ctrl-D.";

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("{}", clean(&error.to_string()));
        ExitCode::FAILURE
    })
}

fn run() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--help"] {
        println!("{USAGE}\n\n{COMMANDS}");
        return Ok(ExitCode::SUCCESS);
    }
    let [url, first_name, last_name] = args.try_into().map_err(|_| USAGE)?;
    let password = if std::io::stdin().is_terminal() {
        rpassword::prompt_password("Password: ")?
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        line.trim_end_matches(['\r', '\n']).to_owned()
    };
    let (client, events) = Client::new();
    let client = Arc::new(client);
    let on_signal = Arc::clone(&client);
    ctrlc::set_handler(move || on_signal.log_out())?;
    let me = client.log_in(
        &url,
        Credentials {
            first_name,
            last_name,
            password,
        },
    )?;
    println!("You are {} ({})", clean(&me.name), me.id);

    let sent = Arc::new(Mutex::new(HashMap::new()));
    for event in &events {
        match event {
            Event::Active { region } => {
                println!("In {}\n{COMMANDS}", clean(&region));
                let (client, sent) = (Arc::clone(&client), Arc::clone(&sent));
                thread::spawn(move || {
                    read_commands(&client, &sent);
                    client.log_out();
                });
            }
            Event::Message {
                conversation,
                from,
                text,
            } => println!("{}: {}", label(conversation, &from), clean(&text)),
            Event::Typing {
                conversation,
                from,
                typing,
            } => {
                let verb = if typing { "is" } else { "stopped" };
                println!("{} {verb} typing", label(conversation, &from));
            }
            Event::Profile { avatar, result, .. } => match result {
                Ok(profile) => println!(
                    "[profile {avatar}] About: {} | Born On: {}",
                    clean(profile.about.as_deref().unwrap_or("Not supplied")),
                    clean(profile.born_on.as_deref().unwrap_or("Not supplied"))
                ),
                Err(error) => println!("[profile {avatar}] {error}"),
            },
            Event::Acknowledged(id) => {
                sent.lock().unwrap().remove(&id);
            }
            Event::Unconfirmed(id) => {
                let text = sent.lock().unwrap().remove(&id).unwrap_or_default();
                println!("Not confirmed, may not have arrived: {}", clean(&text));
            }
            Event::Closed(reason) => {
                match reason {
                    CloseReason::LoggedOut => {
                        println!("Logged out");
                        return Ok(ExitCode::SUCCESS);
                    }
                    CloseReason::Kicked(reason) => {
                        println!("Disconnected by the region: {}", clean(&reason))
                    }
                    CloseReason::Unreachable => println!("The region did not answer."),
                    CloseReason::TimedOut => println!("The connection timed out."),
                    CloseReason::LogoutUnconfirmed => {
                        println!("The region did not confirm logout.")
                    }
                    CloseReason::ClosedBySimulator => println!("The region closed the connection."),
                }
                break;
            }
        }
    }
    Ok(ExitCode::FAILURE)
}

fn read_commands(client: &Client, sent: &Mutex<HashMap<SendId, String>>) {
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let (to, text) = match command(&line) {
            Ok(Command::Quit) => return,
            Ok(Command::Profile(avatar)) => {
                if let Err(error) = client.request_profile(avatar) {
                    println!("Cannot request profile, {error}");
                }
                continue;
            }
            Ok(Command::Typing(to, typing)) => {
                if let Err(error) = client.set_typing(to, typing) {
                    println!("Cannot change typing status, {error}");
                }
                continue;
            }
            Ok(Command::Send(_, "")) => continue,
            Ok(Command::Send(to, text)) => (to, text),
            Err(usage) => {
                println!("{usage}");
                continue;
            }
        };
        let mut sent = sent.lock().unwrap();
        match client.send(to, text) {
            Ok(id) => {
                let line = match to {
                    Conversation::Nearby => format!("[nearby] You: {}", clean(text)),
                    Conversation::Im(peer) => format!("[IM to {peer}] You: {}", clean(text)),
                };
                println!("{line}");
                sent.insert(id, line);
            }
            Err(error) => println!("Not sent, {error}: {}", clean(text)),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Command<'a> {
    Quit,
    Profile(Uuid),
    Typing(Conversation, bool),
    Send(Conversation, &'a str),
}

fn command(line: &str) -> Result<Command<'_>, &'static str> {
    let mut words = line.split_whitespace();
    match words.next() {
        Some("/quit") => Ok(Command::Quit),
        Some("/profile") => match (words.next().and_then(|id| id.parse().ok()), words.next()) {
            (Some(id), None) => Ok(Command::Profile(id)),
            _ => Err("Usage: /profile <avatar ID>"),
        },
        Some("/typing") => {
            const USAGE: &str = "Usage: /typing on|off [avatar ID]";
            let typing = match words.next() {
                Some("on") => true,
                Some("off") => false,
                _ => return Err(USAGE),
            };
            let to = match words.next() {
                Some(id) => Conversation::Im(id.parse().map_err(|_| USAGE)?),
                None => Conversation::Nearby,
            };
            if words.next().is_some() {
                return Err(USAGE);
            }
            Ok(Command::Typing(to, typing))
        }
        Some("/im") => {
            const USAGE: &str = "Usage: /im <avatar ID> <text>";
            let rest = line.trim_start()["/im".len()..].trim_start();
            let (id, text) = rest.split_once(char::is_whitespace).ok_or(USAGE)?;
            let peer = id.parse().map_err(|_| USAGE)?;
            if text.is_empty() {
                return Err(USAGE);
            }
            Ok(Command::Send(Conversation::Im(peer), text))
        }
        _ => Ok(Command::Send(Conversation::Nearby, line)),
    }
}

fn label(conversation: Conversation, from: &Speaker) -> String {
    let place = match conversation {
        Conversation::Nearby => "nearby",
        Conversation::Im(_) => "IM",
    };
    let kind = match from.kind {
        SpeakerKind::Avatar => "",
        SpeakerKind::Object => "object ",
        SpeakerKind::System => "system ",
    };
    format!("[{place}] {kind}{} ({})", clean(&from.name), from.id)
}

/// Text from the network must not control the terminal or pass for another line.
fn clean(text: &str) -> String {
    text.replace('\n', "\n    ")
        .replace(|c: char| c.is_control() && c != '\n', "\u{fffd}")
}

#[test]
fn malformed_private_commands_never_fall_back_to_nearby_chat() {
    for input in [
        "/im",
        "  /im bad private",
        "/im\tbad private",
        "/typing on bad",
    ] {
        assert!(command(input).is_err());
    }
    let id = "11111111-1111-1111-1111-111111111111";
    assert_eq!(
        command(&format!(" /im\t{id} hello world")),
        Ok(Command::Send(
            Conversation::Im(id.parse().unwrap()),
            "hello world"
        ))
    );
}

#[test]
fn terminal_controls_cannot_replace_a_chat_line() {
    assert_eq!(clean("Ada\r\x1b[2J\nBen"), "Ada��[2J\n    Ben");
}
