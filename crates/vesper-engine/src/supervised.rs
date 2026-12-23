// SPDX-License-Identifier: MPL-2.0
//! Private Linux sign-in. Immediate logout and interactive chat have separate entry points.

mod device;

use crate::{
    Credentials, LoginError,
    login::{self, Grant},
    logout::immediate_logout,
};
use std::io::{self, IsTerminal};

pub const CHANNEL: &str = "Vesper Linux Terminal";
pub use crate::grid::ENDPOINT;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Confirmed { challenged: bool },
    Unconfirmed,
}

/// The terminal must disclose the destination and data before asking for approval.
pub trait Prompts {
    fn confirm(&self) -> bool;
    fn credentials(&self) -> Result<Credentials, LoginError>;
    fn code(&self) -> Result<String, LoginError>;
    fn cancelled(&self) -> bool;
}

/// No Linux fields or credentials are read before approval. A grant arriving
/// after cancellation still goes through immediate logout.
pub fn sign_in_and_out(prompts: &impl Prompts) -> Result<Outcome, &'static str> {
    check_terminal()?;
    attempt(&device::Linux, prompts, submit, |grant| {
        immediate_logout(grant).unwrap_or(false)
    })
}

/// Check the terminal and TLS environment without reading device or account data.
pub fn check_terminal() -> Result<(), &'static str> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()) {
        return Err("An interactive terminal is required.");
    }
    if [
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "OPENSSL_CONF",
        "OPENSSL_MODULES",
        "SSLKEYLOGFILE",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        return Err("Custom TLS settings are unsupported.");
    }
    Ok(())
}

fn submit(url: &str, body: String) -> Result<Grant, LoginError> {
    login::post(&login::agent("https")?, url, body)
}

fn attempt(
    source: &impl device::Source,
    prompts: &impl Prompts,
    post: impl FnMut(&str, String) -> Result<Grant, LoginError>,
    logout: impl FnOnce(Grant) -> bool,
) -> Result<Outcome, &'static str> {
    let (grant, challenged) = authorize(source, prompts, post)?;
    Ok(if logout(grant) {
        Outcome::Confirmed { challenged }
    } else {
        Outcome::Unconfirmed
    })
}

fn authorize(
    source: &impl device::Source,
    prompts: &impl Prompts,
    mut post: impl FnMut(&str, String) -> Result<Grant, LoginError>,
) -> Result<(Grant, bool), &'static str> {
    if !prompts.confirm() || prompts.cancelled() {
        return Err("Cancelled before sign-in.");
    }
    let fields =
        device::fields(source).ok_or("Required Linux fields unavailable. Nothing sent.")?;
    if prompts.cancelled() {
        return Err("Cancelled before sign-in.");
    }
    let credentials = prompts
        .credentials()
        .map_err(|_| "Cancelled before sign-in.")?;
    let mut challenged = false;
    let result = login::authenticate(
        "https",
        || {
            if prompts.cancelled() {
                return Err(LoginError::Cancelled);
            }
            challenged = true;
            prompts.code()
        },
        |token| {
            if prompts.cancelled() {
                return Err(LoginError::Cancelled);
            }
            post(
                ENDPOINT,
                login::request_body(&credentials, token, "", CHANNEL, &fields),
            )
        },
    );
    drop(credentials);
    drop(fields);
    let grant = result.map_err(|error| match error {
        LoginError::Cancelled | LoginError::CodeInput => "Sign-in cancelled.",
        LoginError::InvalidCode => "Invalid code format. Stopped.",
        LoginError::MfaRequired => "Another code was requested. Stopped.",
        LoginError::Rejected { reason, .. } if reason == "tos" || reason == "critical" => {
            "Terms or a required notice need review. Nothing accepted."
        }
        LoginError::Rejected { .. } => "Sign-in refused.",
        _ => "Sign-in outcome unknown. Check account status before any further attempt.",
    })?;
    if !crate::grid::valid(&grant) {
        return Err(
            "Login accepted. Unsafe or incomplete simulator grant. No logout sent. Check account status before any further attempt.",
        );
    }
    Ok((grant, challenged))
}

#[cfg(feature = "supervised-chat")]
mod chat;
#[cfg(feature = "supervised-chat")]
pub use chat::{Chat, ChatPrompts};

#[cfg(test)]
mod tests;
