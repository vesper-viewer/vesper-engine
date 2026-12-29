// SPDX-License-Identifier: MPL-2.0
//! A terminal chat client for one avatar.

#[cfg(target_os = "linux")]
mod prompt;
#[cfg(target_os = "linux")]
mod rehearsal;

use std::{
    collections::HashMap,
    io::{BufRead, IsTerminal, Write},
    process::ExitCode,
    sync::{Arc, Mutex},
    thread,
};
use vesper_engine::{
    Client, CloseReason, Conversation, Credentials, Event, Friend, LoginError, SendId, Speaker,
    SpeakerKind, Uuid, VIEWER_CHANNEL, VIEWER_VERSION,
};

const USAGE: &str = "Usage: vesper <login URL> <first name> <last name>

For disposable accounts on IPv4 loopback only. Use http://127.0.0.1:PORT/
or https://127.0.0.1:PORT/ with a trusted certificate.
Asks for the password, or reads it from the first line of piped input.
Verification codes require an interactive terminal and HTTPS.

Linux only: vesper --rehearse-login <HTTPS port>
Use only synthetic data with the local login fixture. No chat or live access.";
const COMMANDS: &str = "Type a line to say it nearby.
/im <avatar ID> <text>  sends an instant message.
/profile <avatar ID>    asks the region for About and Born On.
/typing on|off [ID]     starts or stops typing nearby or in an IM.
/quit                   logs out, as do Ctrl-C and Ctrl-D.";

fn friend_line(friend: &Friend) -> String {
    let status = if friend.online { "online" } else { "offline" };
    let label = match (&friend.display_name, &friend.account_name) {
        (Some(name), _) => format!(" display {}", clean(name)),
        (_, Some(name)) => format!(" account {}", clean(name)),
        _ => String::new(),
    };
    format!("[friend {}] {status}{label}", friend.id)
}

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("{}", clean(&error.to_string()));
        ExitCode::FAILURE
    })
}

fn verification_code() -> Result<String, LoginError> {
    match rpassword::prompt_password("Verification code (six digits): ") {
        Ok(code) if code.is_empty() => Err(LoginError::Cancelled),
        Ok(code) => Ok(code),
        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => Err(LoginError::Cancelled),
        Err(_) => Err(LoginError::CodeInput),
    }
}

fn run() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--version"] {
        writeln!(std::io::stdout(), "{VIEWER_CHANNEL} {VIEWER_VERSION}")?;
        return Ok(ExitCode::SUCCESS);
    }
    if args == ["--help"] {
        writeln!(std::io::stdout(), "{USAGE}\n\n{COMMANDS}")?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|arg| arg == "--rehearse-login") {
        #[cfg(target_os = "linux")]
        if let [_, port] = args.as_slice() {
            return rehearsal::run(port.parse().map_err(|_| USAGE)?);
        }
        return Err(USAGE.into());
    }
    let [url, first_name, last_name] = args.try_into().map_err(|_| USAGE)?;
    let interactive = std::io::stdin().is_terminal();
    let password = if interactive {
        writeln!(
            std::io::stderr(),
            "{VIEWER_CHANNEL} {VIEWER_VERSION} (loopback only)"
        )?;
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
    let me = client.log_in_with_mfa(
        &url,
        Credentials {
            first_name,
            last_name,
            password,
        },
        || {
            if !interactive {
                return Err(LoginError::MfaRequired);
            }
            verification_code()
        },
    )?;
    let show = |text: &str| {
        if writeln!(std::io::stdout(), "{text}").is_err() {
            client.log_out();
        }
    };
    show(&format!("You are {} ({})", clean(&me.name), me.id));

    let sent = Arc::new(Mutex::new(HashMap::new()));
    for event in &events {
        match event {
            Event::Active { region } => {
                show(&format!("In {}\n{COMMANDS}", clean(&region)));
                if let Err(error) = client.start_inbox() {
                    show(&error.to_string());
                }
                let (client, sent) = (Arc::clone(&client), Arc::clone(&sent));
                thread::spawn(move || {
                    let _ = read_commands(&client, &sent);
                    client.log_out();
                });
            }
            Event::Friends(Some(friends)) => {
                show(&format!("Friends: {}", friends.len()));
                for friend in friends {
                    show(&friend_line(&friend));
                }
            }
            Event::Friends(None) => show("Friend list unavailable"),
            Event::FriendPicture { .. } => {}
            Event::FriendChanged(friend) => show(&friend_line(&friend)),
            Event::OfflineRequestUnconfirmed => show("Offline request not confirmed"),
            Event::OfflineMessage {
                from,
                text,
                timestamp,
            } => show(&format!(
                "[offline {timestamp}] {}: {}",
                label(Conversation::Im(from.id), &from),
                clean(&text)
            )),
            Event::Message {
                conversation,
                from,
                text,
                ..
            } => show(&format!("{}: {}", label(conversation, &from), clean(&text))),
            Event::Typing {
                conversation,
                from,
                typing,
            } => {
                let verb = if typing { "is" } else { "stopped" };
                show(&format!("{} {verb} typing", label(conversation, &from)));
            }
            Event::Profile { avatar, result, .. } => match result {
                Ok(profile) => show(&format!(
                    "[profile {avatar}] About: {} | Born On: {}",
                    clean(profile.about.as_deref().unwrap_or("Not supplied")),
                    clean(profile.born_on.as_deref().unwrap_or("Not supplied"))
                )),
                Err(error) => show(&format!("[profile {avatar}] {error}")),
            },
            Event::Acknowledged(id) => {
                sent.lock().unwrap().remove(&id);
            }
            Event::Unconfirmed(id) => {
                let text = sent.lock().unwrap().remove(&id).unwrap_or_default();
                show(&format!(
                    "Not confirmed, may not have arrived: {}",
                    clean(&text)
                ));
            }
            Event::Closed(reason) => {
                match reason {
                    CloseReason::LoggedOut => {
                        writeln!(std::io::stdout(), "Logged out")?;
                        return Ok(ExitCode::SUCCESS);
                    }
                    CloseReason::Kicked(reason) => {
                        show(&format!("Disconnected by the region: {}", clean(&reason)))
                    }
                    CloseReason::Unreachable => show("The region did not answer."),
                    CloseReason::TimedOut => show("The connection timed out."),
                    CloseReason::LogoutUnconfirmed => show("The region did not confirm logout."),
                    CloseReason::ClosedBySimulator => show("The region closed the connection."),
                }
                break;
            }
        }
    }
    Ok(ExitCode::FAILURE)
}

fn read_commands(client: &Client, sent: &Mutex<HashMap<SendId, String>>) -> std::io::Result<()> {
    let mut stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let (to, text) = match command(&line) {
            Ok(Command::Quit) => break,
            Ok(Command::Profile(avatar)) => {
                if let Err(error) = client.request_profile(avatar) {
                    writeln!(stdout, "Cannot request profile, {error}")?;
                }
                continue;
            }
            Ok(Command::Typing(to, typing)) => {
                if let Err(error) = client.set_typing(to, typing) {
                    writeln!(stdout, "Cannot change typing status, {error}")?;
                }
                continue;
            }
            Ok(Command::Send(_, "")) => continue,
            Ok(Command::Send(to, text)) => (to, text),
            Err(usage) => {
                writeln!(stdout, "{usage}")?;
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
                writeln!(stdout, "{line}")?;
                sent.insert(id, line);
            }
            Err(error) => writeln!(stdout, "Not sent, {error}: {}", clean(text))?,
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Command<'a> {
    Quit,
    Profile(Uuid),
    Typing(Conversation, bool),
    Send(Conversation, &'a str),
}

fn command(line: &str) -> Result<Command<'_>, &'static str> {
    const IM_USAGE: &str = "Usage: /im <avatar ID> <text>";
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
            let rest = line.trim_start()["/im".len()..].trim_start();
            let (id, text) = rest.split_once(char::is_whitespace).ok_or(IM_USAGE)?;
            let peer = id.parse().map_err(|_| IM_USAGE)?;
            if text.is_empty() {
                return Err(IM_USAGE);
            }
            Ok(Command::Send(Conversation::Im(peer), text))
        }
        Some(name) if resembles_im(name) => Err(IM_USAGE),
        _ => Ok(Command::Send(Conversation::Nearby, line)),
    }
}

fn resembles_im(name: &str) -> bool {
    ["/im", "/msg"].into_iter().any(|command| {
        name.split_at_checked(command.len())
            .is_some_and(|(prefix, id)| {
                prefix.eq_ignore_ascii_case(command)
                    && (id.is_empty() || id.parse::<Uuid>().is_ok())
            })
    })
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
        "/IM 11111111-1111-1111-1111-111111111111 private",
        "/msg 11111111-1111-1111-1111-111111111111 private",
        "/typing on bad",
    ] {
        assert!(command(input).is_err());
    }
    let id = "11111111-1111-1111-1111-111111111111";
    for prefix in ["/im", "/IM", "/msg", "/MSG"] {
        assert!(
            command(&format!("{prefix}{id} private")).is_err(),
            "{prefix}"
        );
    }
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
