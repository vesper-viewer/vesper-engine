// SPDX-License-Identifier: MPL-2.0
//! Signs in, compares the saved outfit with what the region shows on the avatar and signs out.
//! With `--wear` it also asks for what is missing. It prints counts and one numbered line for each
//! piece, never a name or an ID.

#[cfg(target_os = "linux")]
use vesper_engine::{
    Client, CloseReason, Event,
    unattended::{Destination, Login, PasswordHash},
};

#[cfg(target_os = "linux")]
const USAGE: &str =
    "Usage: outfit <loopback URL or second-life> <first> <last> <hash file> [--wear]
second-life connects to the live service with a real account. It accepts new terms for the owner.";

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (server, first_name, last_name, file, wear) = match args[..] {
        [server, first, last, file] => (server, first, last, file, false),
        [server, first, last, file, "--wear"] => (server, first, last, file, true),
        _ => return Err(USAGE.into()),
    };
    let destination = match server {
        "second-life" => Destination::SecondLife,
        url => Destination::Local(url),
    };
    let password = PasswordHash::from_stored(std::fs::read_to_string(file)?.trim_end())
        .ok_or("The file does not hold a stored password hash.")?;
    let login = Login {
        first_name: first_name.into(),
        last_name: last_name.into(),
        password,
        version: [0, 1, 0, 1],
    };

    let (client, events) = Client::new();
    client.listen_for_region_events();
    let signed_in = client.log_in_unattended(destination, &login)?;
    println!("Signed in. {:?}", signed_in.accepted);
    let started = std::time::Instant::now();
    let mut repair = wear;
    for event in events {
        match event {
            Event::Active { .. } => {
                client.check_outfit()?;
            }
            Event::Outfit { outfit, .. } => {
                println!("After {} seconds:\n{outfit}", started.elapsed().as_secs());
                if let Some(reports) = client.avatar_reports() {
                    println!("{reports}");
                }
                let evidence = &outfit.evidence;
                let is_doubtful = evidence.listed > Some(evidence.listed_and_worn);
                if repair && is_doubtful {
                    println!("The region lists more than it shows. Nothing is asked for.");
                }
                if std::mem::take(&mut repair) && !is_doubtful && !outfit.interrupted {
                    println!("Asking for what is missing.");
                    client.wear_missing()?;
                } else {
                    client.log_out();
                }
            }
            Event::Closed(reason) => {
                println!("Closed: {reason:?}");
                return match reason {
                    CloseReason::LoggedOut | CloseReason::LogoutUnconfirmed => Ok(()),
                    _ => Err("The session ended early.".into()),
                };
            }
            _ => {}
        }
    }
    Err("The client stopped.".into())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Unattended sign-in requires Linux.");
    std::process::exit(1);
}
