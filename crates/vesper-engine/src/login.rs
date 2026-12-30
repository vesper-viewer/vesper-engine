// SPDX-License-Identifier: MPL-2.0
use std::{collections::HashMap, net::SocketAddrV4};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use uuid::Uuid;
use vesper_proto::{AgentData, CloseReason, SessionPass};

/// Identity for local test logins only. The supervised binary uses a separate channel.
pub const VIEWER_CHANNEL: &str = "Vesper Offline Test";
pub const VIEWER_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".1");

/// Asks the server for the friends, and for the outfit feature also where the inventory starts.
pub(crate) const OPTIONS: &str = if cfg!(feature = "outfit") {
    "<member><name>options</name><value><array><data><value><string>buddy-list</string></value><value><string>inventory-root</string></value></data></array></value></member>"
} else {
    "<member><name>options</name><value><array><data><value><string>buddy-list</string></value></data></array></value></member>"
};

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
    pub new_trust: Option<String>,
    pub name: String,
    pub simulator: SocketAddrV4,
    pub inbox: crate::inbox::Inbox,
}

pub(crate) fn request(
    url: &str,
    credentials: &Credentials,
    prompt: impl FnOnce() -> Result<String, LoginError>,
) -> Result<Grant, LoginError> {
    let (scheme, endpoint) = local_endpoint(url)?;
    let agent = agent(scheme)?;
    let mut grant = authenticate(scheme, prompt, |token| {
        let body = request_body(credentials, token, "", VIEWER_CHANNEL, OPTIONS);
        post(&agent, &endpoint, body)
    })?;
    if !grant.simulator.ip().is_loopback() {
        return Err(LoginError::LocalOnly);
    }
    grant.inbox.origin = Some(format!("{scheme}://{}", grant.simulator));
    Ok(grant)
}

pub(crate) fn local_endpoint(url: &str) -> Result<(&str, String), LoginError> {
    let (scheme, host) = url.split_once("://").ok_or(LoginError::LocalOnly)?;
    let address = host
        .trim_end_matches('/')
        .parse::<SocketAddrV4>()
        .ok()
        .filter(|address| address.ip().is_loopback())
        .ok_or(LoginError::LocalOnly)?;
    Ok((scheme, format!("{scheme}://{address}/")))
}

/// Rehearse one login on a disposable HTTPS server at 127.0.0.1 using
/// synthetic credentials and device fields. Each invocation owns its session
/// and returns its own logout result. A late grant still triggers logout.
pub fn rehearse_login(
    port: std::num::NonZeroU16,
    credentials: Credentials,
    cancelled: impl Fn() -> bool,
    prompt: impl FnOnce() -> Result<String, LoginError>,
) -> Result<CloseReason, LoginError> {
    let grant = fixture_login(Fixture::Https(port), credentials, cancelled, prompt)?;
    Ok(if crate::logout::immediate_logout(grant).unwrap_or(false) {
        CloseReason::LoggedOut
    } else {
        CloseReason::LogoutUnconfirmed
    })
}

/// Only local test services. Neither route reads device identifiers.
#[derive(Clone, Copy)]
pub enum Fixture {
    Https(std::num::NonZeroU16),
    #[cfg(feature = "chat-rehearsal")]
    OpenSim,
}

impl Fixture {
    pub fn endpoint(self) -> String {
        match self {
            Self::Https(port) => format!("https://127.0.0.1:{port}/cgi-bin/login.cgi"),
            #[cfg(feature = "chat-rehearsal")]
            Self::OpenSim => "http://127.0.0.1:9000/".into(),
        }
    }
}

pub(crate) fn fixture_login(
    fixture: Fixture,
    credentials: Credentials,
    cancelled: impl Fn() -> bool,
    prompt: impl FnOnce() -> Result<String, LoginError>,
) -> Result<Grant, LoginError> {
    let endpoint = fixture.endpoint();
    let (scheme, extra) = match fixture {
        Fixture::Https(_) => ("https", linux_fixture()),
        #[cfg(feature = "chat-rehearsal")]
        Fixture::OpenSim => ("http", String::new()),
    };
    let agent = agent(scheme)?;
    let check = || {
        if cancelled() {
            Err(LoginError::Cancelled)
        } else {
            Ok(())
        }
    };
    let grant = authenticate(
        scheme,
        || {
            check()?;
            prompt()
        },
        |token| {
            let body = request_body(&credentials, token, "", VIEWER_CHANNEL, &extra);
            check()?;
            post(&agent, &endpoint, body)
        },
    )?;
    drop(credentials);
    if *grant.simulator.ip() != std::net::Ipv4Addr::LOCALHOST {
        return Err(LoginError::LocalOnly);
    }
    Ok(grant)
}

pub(crate) fn agent(scheme: &str) -> Result<ureq::Agent, LoginError> {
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
    Ok(config.build().new_agent())
}

pub(crate) fn post(
    agent: &ureq::Agent,
    endpoint: &str,
    request: String,
) -> Result<Grant, LoginError> {
    submit(agent, endpoint, request, false)
}

pub(crate) fn submit(
    agent: &ureq::Agent,
    endpoint: &str,
    request: String,
    request_trust: bool,
) -> Result<Grant, LoginError> {
    parse_response(&exchange(agent, endpoint, request)?, request_trust)
}

pub(crate) fn exchange(
    agent: &ureq::Agent,
    endpoint: &str,
    request: String,
) -> Result<String, LoginError> {
    let mut response = agent
        .post(endpoint)
        .content_type("text/xml")
        .send(request)
        .map_err(|_| LoginError::Request("check the server and its certificate".into()))?;
    if response.status() != 200 {
        return Err(LoginError::Request("unexpected HTTP status".into()));
    }
    response
        .body_mut()
        .read_to_string()
        .map_err(|_| LoginError::Request("could not read the response".into()))
}

pub(crate) fn authenticate(
    scheme: &str,
    prompt: impl FnOnce() -> Result<String, LoginError>,
    mut submit: impl FnMut(&str) -> Result<Grant, LoginError>,
) -> Result<Grant, LoginError> {
    match submit("") {
        Err(LoginError::MfaRequired) => {
            if scheme != "https" {
                return Err(LoginError::MfaRequiresHttps);
            }
            let code = prompt()?;
            if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
                return Err(LoginError::InvalidCode);
            }
            submit(&code)
        }
        result => result,
    }
}

// Treat the service value as opaque. A six-digit code is never a device grant.
pub(crate) fn valid_trust(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && value.bytes().all(|c| c.is_ascii_graphic())
        && !(value.len() == 6 && value.bytes().all(|c| c.is_ascii_digit()))
}

pub(crate) fn request_body(
    credentials: &Credentials,
    token: &str,
    remembered: &str,
    channel: &str,
    extra: &str,
) -> String {
    let password = format!("$1${:x}", md5::compute(&credentials.password));
    method_call(
        [
            ("first", credentials.first_name.as_str()),
            ("last", &credentials.last_name),
            ("passwd", &password),
            ("start", "last"),
            ("channel", channel),
            ("version", VIEWER_VERSION),
            ("token", token),
            ("mfa_hash", remembered),
        ],
        extra,
    )
}

pub(crate) fn method_call(members: [(&str, &str); 8], extra: &str) -> String {
    let members: String = members
        .into_iter()
        .map(|(name, value)| {
            let value = value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            format!("<member><name>{name}</name><value><string>{value}</string></value></member>")
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?><methodCall><methodName>login_to_simulator</methodName>\
         <params><param><value><struct>{members}{extra}</struct></value></param></params></methodCall>"
    )
}

// Synthetic inputs for the loopback fixture. Never inspect the host's network or disks.
fn linux_fixture() -> String {
    linux_fields(
        "6.8",
        "2.39.0",
        64,
        [0x02, 0, 0, 0, 0, 1],
        "57f0033c-a110-48cd-813c-9bd6916f7551",
    ) + &consent(false, false)
}

pub(crate) fn consent(terms: bool, notice: bool) -> String {
    format!(
        "<member><name>agree_to_tos</name><value><int>{}</int></value></member>\
         <member><name>read_critical</name><value><int>{}</int></value></member>",
        u8::from(terms),
        u8::from(notice)
    )
}

pub(crate) fn linux_fields(
    kernel: &str,
    libc: &str,
    bits: u32,
    address: [u8; 6],
    disk: &str,
) -> String {
    let mac = md5::compute(address);
    let id0 = md5::compute(disk);
    format!(
        "<member><name>platform</name><value><string>lnx</string></value></member>\
         <member><name>platform_string</name><value><string>Linux {kernel}</string></value></member>\
         <member><name>platform_version</name><value><string>{libc}</string></value></member>\
         <member><name>address_size</name><value><int>{bits}</int></value></member>\
         <member><name>mac</name><value><string>{mac:x}</string></value></member>\
         <member><name>id0</name><value><string>{id0:x}</string></value></member>\
         <member><name>host_id</name><value><string></string></value></member>"
    )
}

#[cfg_attr(
    not(all(feature = "unattended-login", target_os = "linux")),
    expect(dead_code)
)]
pub(crate) struct Denial {
    pub reason: String,
    pub message_id: String,
    pub message: String,
}

pub(crate) enum Failure {
    Denied(Denial),
    Login(LoginError),
}

impl From<LoginError> for Failure {
    fn from(error: LoginError) -> Self {
        Self::Login(error)
    }
}

impl From<Failure> for LoginError {
    fn from(failure: Failure) -> Self {
        let (reason, message) = match failure {
            Failure::Login(error) => return error,
            Failure::Denied(denial) => match denial.reason.as_str() {
                "mfa_challenge" => return Self::MfaRequired,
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
            },
        };
        Self::Rejected {
            reason: reason.into(),
            message: message.into(),
        }
    }
}

pub(crate) fn parse_response(body: &str, request_trust: bool) -> Result<Grant, LoginError> {
    read_response(body, request_trust).map_err(Into::into)
}

pub(crate) fn read_response(body: &str, request_trust: bool) -> Result<Grant, Failure> {
    let document =
        roxmltree::Document::parse(body).map_err(|_| LoginError::InvalidResponse("not XML"))?;
    let mut result = document.root_element();
    for name in ["methodResponse", "params", "param", "value", "struct"] {
        if !result.has_tag_name(name) || result.next_sibling_element().is_some() {
            return Err(LoginError::InvalidResponse("unexpected login envelope").into());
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
            return Err(LoginError::InvalidResponse("expected a struct member").into());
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
            return Err(LoginError::InvalidResponse("duplicate member").into());
        }
    }
    if members.contains_key("next_url") || members.contains_key("next_method") {
        return Err(LoginError::InvalidResponse("login handoff blocked").into());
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
        "false" => {
            return Err(Failure::Denied(Denial {
                reason: text("reason")?.to_owned(),
                message_id: text("message_id").unwrap_or_default().to_owned(),
                message: text("message").unwrap_or_default().to_owned(),
            }));
        }
        "indeterminate" => {
            return Err(LoginError::InvalidResponse("login handoff blocked").into());
        }
        _ => return Err(LoginError::InvalidResponse("unsupported login result").into()),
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
    let agent_id = id("agent_id")?;
    let new_trust = if request_trust {
        text("mfa_hash")
            .ok()
            .filter(|s| valid_trust(s))
            .map(str::to_owned)
    } else {
        None
    };
    let inbox = crate::inbox::Inbox::new(
        Uuid::from_bytes(agent_id),
        members.get("buddy-list").copied(),
        text("seed_capability").ok(),
    );
    #[cfg(feature = "outfit")]
    let inbox = inbox.with_inventory(members.get("inventory-root").copied());
    Ok(Grant {
        new_trust,
        inbox,
        pass: SessionPass {
            agent: AgentData {
                agent_id,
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
