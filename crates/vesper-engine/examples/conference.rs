// SPDX-License-Identifier: MPL-2.0
//! Joins every conference it is invited to on a local test server and answers what it hears. It
//! leaves when someone says "leave" and signs out when someone says "sign out".

#[cfg(target_os = "linux")]
use vesper_engine::{
    Client, ConferenceNews, Event,
    unattended::{Destination, Login, PasswordHash},
};

#[cfg(target_os = "linux")]
struct Stderr;

#[cfg(target_os = "linux")]
impl log::Log for Stderr {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        eprintln!("{} {}", record.level(), record.args());
    }
    fn flush(&self) {}
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    log::set_logger(&Stderr).expect("no other logger");
    log::set_max_level(log::LevelFilter::Trace);
    log::info!("The logger works.");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [url, first_name, last_name, file] = args.as_slice() else {
        return Err("Usage: conference <loopback URL> <first> <last> <hash file>".into());
    };
    let password = PasswordHash::from_stored(std::fs::read_to_string(file)?.trim_end())
        .ok_or("The file does not hold a stored password hash.")?;
    let login = Login {
        first_name: first_name.clone(),
        last_name: last_name.clone(),
        password,
        version: [0, 1, 0, 1],
    };

    let (client, events) = Client::new();
    client.listen_for_region_events();
    client.log_in_unattended(Destination::Local(url), &login)?;
    let mut listeners = std::collections::BTreeMap::new();
    for event in events {
        println!("{event:?}");
        match event {
            Event::Conference(event) => match event.news {
                ConferenceNews::Invited { .. } => {
                    _ = client.accept_conference(event.conference);
                }
                ConferenceNews::Listeners(count) => {
                    listeners.insert(event.conference, count);
                }
                ConferenceNews::Message { text, .. } if text == "leave" => {
                    _ = client.leave_conference(event.conference);
                }
                ConferenceNews::Message { text, .. } if text == "sign out" => client.log_out(),
                ConferenceNews::Message { from, text } => {
                    let count = listeners.get(&event.conference).copied().flatten();
                    let count = count.map_or("unknown".into(), |count| count.to_string());
                    let answer = format!("{} said {text} to {count}", from.name);
                    if let Err(error) = client.send_to_conference(event.conference, &answer) {
                        eprintln!("Not answered: {error}");
                    }
                }
                _ => {}
            },
            Event::Closed(_) => break,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Unattended sign-in requires Linux.");
    std::process::exit(1);
}
