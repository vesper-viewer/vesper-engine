// SPDX-License-Identifier: MPL-2.0
//! Signs in to a local test server without a terminal, then signs out.

#[cfg(target_os = "linux")]
use vesper_engine::{
    Client, Event,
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
        return Err("Usage: unattended <loopback URL> <first> <last> <hash file>".into());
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
    let signed_in = match client.log_in_unattended(Destination::Local(url), &login) {
        Ok(signed_in) => signed_in,
        Err(refused) => {
            println!("Refused: {:?}. {:?}", refused.reason, refused.accepted);
            return Err(refused.into());
        }
    };
    println!(
        "Signed in as {}. {:?}",
        signed_in.person.name, signed_in.accepted
    );
    let mut entered = false;
    for event in events {
        match event {
            Event::Active { region } => {
                entered = true;
                println!("In {region}");
                client.log_out();
            }
            Event::Closed(reason) => {
                println!("Closed: {reason:?}");
                break;
            }
            _ => {}
        }
    }
    if !entered {
        return Err("The avatar never entered the region.".into());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Unattended sign-in requires Linux.");
    std::process::exit(1);
}
