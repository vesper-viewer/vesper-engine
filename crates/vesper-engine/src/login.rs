// SPDX-License-Identifier: MPL-2.0
use std::{collections::HashMap, net::SocketAddrV4};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use uuid::Uuid;
use vesper_proto::{AgentData, SessionPass};

/// Identity for local test logins only. No live viewer channel is configured.
pub const VIEWER_CHANNEL: &str = "Vesper Offline Test";
pub const VIEWER_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".1");

/// Used for one login attempt, including its challenge. Never passed to the session.
pub struct Credentials {
    pub first_name: String,
    pub last_name: String,
    pub password: String,
}

#[derive(Debug)]
pub enum LoginError {
    /// This client is already logging in or online.
    Busy,
    LocalOnly,
    MfaRequired,
    MfaRequiresHttps,
    InvalidCode,
    CodeInput,
    Cancelled,
    /// Locally worded so the server cannot echo authentication data in an error.
    Rejected {
        reason: String,
        message: String,
    },
    Request(Box<dyn std::error::Error + Send + Sync>),
    InvalidResponse(&'static str),
    /// The system could not provide a UDP socket.
    Socket(std::io::Error),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LocalOnly => {
                f.write_str("use HTTP or HTTPS on an IPv4 loopback address with a port")
            }
            Self::Busy => f.write_str("already logging in or online"),
            Self::Rejected { reason, message } => write!(f, "login refused ({reason}): {message}"),
            Self::MfaRequired => f.write_str("login requires a new verification code"),
            Self::MfaRequiresHttps => f.write_str("verification codes require HTTPS"),
            Self::CodeInput => f.write_str("could not read the verification code"),
            Self::InvalidCode => f.write_str("enter six digits for the verification code"),
            Self::Cancelled => f.write_str("login canceled"),
            Self::Request(error) => write!(f, "login request failed: {error}"),
            Self::InvalidResponse(what) => write!(f, "invalid login response: {what}"),
            Self::Socket(error) => write!(f, "could not open a UDP socket: {error}"),
        }
    }
}

impl std::error::Error for LoginError {}

pub(crate) struct Grant {
    pub pass: SessionPass,
    pub name: String,
    pub simulator: SocketAddrV4,
}

#[derive(Clone, Copy)]
pub(crate) enum Target<'a> {
    Chat(&'a str),
    Rehearsal(std::num::NonZeroU16),
}

pub(crate) fn request(
    target: Target<'_>,
    credentials: &Credentials,
    prompt: impl FnOnce() -> Result<String, LoginError>,
) -> Result<Grant, LoginError> {
    let (scheme, endpoint) = match target {
        Target::Chat(url) => {
            let (scheme, host) = url.split_once("://").ok_or(LoginError::LocalOnly)?;
            let address = host
                .trim_end_matches('/')
                .parse::<SocketAddrV4>()
                .ok()
                .filter(|address| address.ip().is_loopback())
                .ok_or(LoginError::LocalOnly)?;
            (scheme, format!("{scheme}://{address}/"))
        }
        Target::Rehearsal(port) => (
            "https",
            format!("https://127.0.0.1:{port}/cgi-bin/login.cgi"),
        ),
    };
    let mut config = ureq::Agent::config_builder()
        .timeout_global(Some(crate::REQUEST_TIMEOUT))
        .max_redirects(0)
        .proxy(None);
    match scheme {
        "http" => {}
        "https" => {
            let tls = TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build();
            config = config.https_only(true).tls_config(tls);
        }
        _ => return Err(LoginError::LocalOnly),
    }
    let agent = config.build().new_agent();
    let submit = |token: &str| {
        let mut response = agent
            .post(&endpoint)
            .content_type("text/xml")
            .send(request_body(target, credentials, token))
            .map_err(|_| LoginError::Request("check the server and its certificate".into()))?;
        if response.status() != 200 {
            return Err(LoginError::Request("unexpected HTTP status".into()));
        }
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|_| LoginError::Request("could not read the response".into()))?;
        parse_response(&body)
    };
    let grant = match submit("") {
        Err(LoginError::MfaRequired) => {
            if scheme != "https" {
                return Err(LoginError::MfaRequiresHttps);
            }
            let code = prompt()?;
            if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
                return Err(LoginError::InvalidCode);
            }
            submit(&code)?
        }
        result => result?,
    };
    if !grant.simulator.ip().is_loopback()
        || (matches!(target, Target::Rehearsal(_))
            && *grant.simulator.ip() != std::net::Ipv4Addr::LOCALHOST)
    {
        return Err(LoginError::LocalOnly);
    }
    Ok(grant)
}

fn request_body(target: Target<'_>, credentials: &Credentials, token: &str) -> String {
    let password = format!("$1${:x}", md5::compute(&credentials.password));
    let mut members: String = [
        ("first", credentials.first_name.as_str()),
        ("last", &credentials.last_name),
        ("passwd", &password),
        ("start", "last"),
        ("channel", VIEWER_CHANNEL),
        ("version", VIEWER_VERSION),
        ("token", token),
        ("mfa_hash", ""),
    ]
    .into_iter()
    .map(|(name, value)| {
        let value = value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!("<member><name>{name}</name><value><string>{value}</string></value></member>")
    })
    .collect();
    if matches!(target, Target::Rehearsal(_)) {
        members.push_str(&linux_fixture());
    }
    format!(
        "<?xml version=\"1.0\"?><methodCall><methodName>login_to_simulator</methodName>\
         <params><param><value><struct>{members}</struct></value></param></params></methodCall>"
    )
}

// Synthetic inputs for the loopback fixture. Never inspect the host's network or disks.
fn linux_fixture() -> String {
    let mac = md5::compute([0x02, 0, 0, 0, 0, 1]);
    let id0 = md5::compute("57f0033c-a110-48cd-813c-9bd6916f7551");
    format!(
        "<member><name>platform</name><value><string>lnx</string></value></member>\
         <member><name>platform_string</name><value><string>Linux 6.8</string></value></member>\
         <member><name>platform_version</name><value><string>2.39.0</string></value></member>\
         <member><name>address_size</name><value><int>64</int></value></member>\
         <member><name>mac</name><value><string>{mac:x}</string></value></member>\
         <member><name>id0</name><value><string>{id0:x}</string></value></member>\
         <member><name>host_id</name><value><string></string></value></member>\
         <member><name>agree_to_tos</name><value><int>0</int></value></member>\
         <member><name>read_critical</name><value><int>0</int></value></member>"
    )
}

fn parse_response(body: &str) -> Result<Grant, LoginError> {
    let document =
        roxmltree::Document::parse(body).map_err(|_| LoginError::InvalidResponse("not XML"))?;
    let mut result = document.root_element();
    for name in ["methodResponse", "params", "param", "value", "struct"] {
        if !result.has_tag_name(name) || result.next_sibling_element().is_some() {
            return Err(LoginError::InvalidResponse("unexpected login envelope"));
        }
        if name != "struct" {
            result = result
                .first_element_child()
                .ok_or(LoginError::InvalidResponse("no result"))?;
        }
    }
    let mut members = HashMap::new();
    for member in result.children().filter(|n| n.is_element()) {
        if !member.has_tag_name("member") {
            return Err(LoginError::InvalidResponse("expected a struct member"));
        }
        let child = |name: &'static str| {
            let mut children = member.children().filter(|node| node.has_tag_name(name));
            let only = children.next().ok_or(LoginError::InvalidResponse(name))?;
            if children.next().is_some() {
                return Err(LoginError::InvalidResponse("duplicate field"));
            }
            Ok(only)
        };
        let name = child("name")?
            .text()
            .ok_or(LoginError::InvalidResponse("empty name"))?;
        let value = child("value")?;
        if members.insert(name, value).is_some() {
            return Err(LoginError::InvalidResponse("duplicate member"));
        }
    }
    let text = |name: &'static str| {
        let value = members.get(name).ok_or(LoginError::InvalidResponse(name))?;
        let scalar = value.first_element_child().unwrap_or(*value);
        if scalar.first_element_child().is_some() || scalar.next_sibling_element().is_some() {
            return Err(LoginError::InvalidResponse(name));
        }
        scalar.text().ok_or(LoginError::InvalidResponse(name))
    };
    match text("login")? {
        "true" => {}
        "false" if text("reason")? == "mfa_challenge" => return Err(LoginError::MfaRequired),
        "false" => {
            let (reason, message) = match text("reason")? {
                "key" => (
                    "key",
                    "check the account name, password and verification code",
                ),
                "tos" => (
                    "tos",
                    "review the terms in an official viewer before trying again",
                ),
                "critical" => (
                    "critical",
                    "review the required notice in an official viewer before trying again",
                ),
                _ => ("rejected", "the server declined this login"),
            };
            return Err(LoginError::Rejected {
                reason: reason.into(),
                message: message.into(),
            });
        }
        "indeterminate" => return Err(LoginError::InvalidResponse("login handoff blocked")),
        _ => return Err(LoginError::InvalidResponse("unsupported login result")),
    }
    let id = |name| {
        Uuid::parse_str(text(name)?)
            .map(Uuid::into_bytes)
            .map_err(|_| LoginError::InvalidResponse(name))
    };
    // XML-RPC integers are signed, so the upper half of the circuit codes arrives as negative.
    let circuit_code: i32 = number(text("circuit_code")?, "circuit_code")?;
    // Second Life puts quotes around the first name.
    let first_name = text("first_name")?.trim_matches('"');
    Ok(Grant {
        pass: SessionPass {
            agent: AgentData {
                agent_id: id("agent_id")?,
                session_id: id("session_id")?,
            },
            circuit_code: circuit_code.cast_unsigned(),
        },
        name: format!("{first_name} {}", text("last_name")?),
        simulator: SocketAddrV4::new(
            number(text("sim_ip")?, "sim_ip")?,
            number(text("sim_port")?, "sim_port")?,
        ),
    })
}

fn number<T: std::str::FromStr>(text: &str, name: &'static str) -> Result<T, LoginError> {
    text.parse().map_err(|_| LoginError::InvalidResponse(name))
}
