// SPDX-License-Identifier: MPL-2.0
#[cfg(target_os = "linux")]
#[path = "../src/consent.rs"]
mod consent;
#[cfg(target_os = "linux")]
#[path = "../src/prompt.rs"]
pub mod prompt;

fn main() {
    #[cfg(target_os = "linux")]
    if let Some(mode @ ("sign-in" | "chat")) = std::env::args().nth(1).as_deref()
        && let Err(error) = probe(mode)
    {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn probe(mode: &str) -> Result<(), &'static str> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use vesper_engine::{Uuid, supervised};
    static CANCELLED: AtomicBool = AtomicBool::new(false);

    consent::no_arguments(std::env::args_os().skip(2))?;
    supervised::check_terminal()?;
    ctrlc::set_handler(|| CANCELLED.store(true, Ordering::SeqCst)).unwrap();
    let peer = (mode == "chat").then(|| Uuid::from_bytes([0x33; 16]));
    if !consent::confirm(peer, |field| {
        field.read(|| CANCELLED.load(Ordering::SeqCst))
    }) {
        return Err("Cancelled before sign-in.");
    }
    Ok(())
}
