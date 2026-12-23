// SPDX-License-Identifier: MPL-2.0
use std::{collections::HashMap, net::SocketAddrV4};
use uuid::Uuid;
use vesper_proto::{AgentData, SessionPass};

/// Used for one login request. The session that follows never sees it.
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
    /// The grid refused the login. `reason` is its code, such as `key` for a wrong password, and
    /// `message` is its text for the user.
    Rejected {
        reason: String,
        message: String,
    },
    /// The login server could not be reached or answered with an HTTP error.
    Request(Box<dyn std::error::Error + Send + Sync>),
    InvalidResponse(&'static str),
    /// The system could not provide a UDP socket.
    Socket(std::io::Error),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LocalOnly => f.write_str("use a local OpenSimulator at http://127.0.0.1:PORT/"),
            Self::Busy => f.write_str("already logging in or online"),
            Self::Rejected { reason, message } => write!(f, "login refused ({reason}): {message}"),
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

pub(crate) fn request(url: &str, credentials: &Credentials) -> Result<Grant, LoginError> {
    let address = url
        .strip_prefix("http://")
        .and_then(|value| value.trim_end_matches('/').parse::<SocketAddrV4>().ok())
        .filter(|address| address.ip().is_loopback())
        .ok_or(LoginError::LocalOnly)?;
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(crate::REQUEST_TIMEOUT))
        .max_redirects(0)
        .proxy(None)
        .build()
        .new_agent();
    let body = agent
        .post(format!("http://{address}/"))
        .content_type("text/xml")
        .send(request_body(credentials))
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|error| LoginError::Request(error.into()))?;
    let grant = parse_response(&body)?;
    if !grant.simulator.ip().is_loopback() {
        return Err(LoginError::LocalOnly);
    }
    Ok(grant)
}

fn request_body(credentials: &Credentials) -> String {
    let password = format!("$1${:x}", md5::compute(&credentials.password));
    let members: String = [
        ("first", credentials.first_name.as_str()),
        ("last", &credentials.last_name),
        ("passwd", &password),
        ("start", "last"),
        ("channel", "Vesper"),
        ("version", env!("CARGO_PKG_VERSION")),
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
    format!(
        "<?xml version=\"1.0\"?><methodCall><methodName>login_to_simulator</methodName>\
         <params><param><value><struct>{members}</struct></value></param></params></methodCall>"
    )
}

fn parse_response(body: &str) -> Result<Grant, LoginError> {
    let document =
        roxmltree::Document::parse(body).map_err(|_| LoginError::InvalidResponse("not XML"))?;
    let members: HashMap<&str, &str> = document
        .descendants()
        .find(|node| node.has_tag_name("struct"))
        .ok_or(LoginError::InvalidResponse("no result"))?
        .children()
        .filter_map(|member| {
            let child = |name| member.children().find(|node| node.has_tag_name(name));
            let value = child("value")?;
            let value = value.first_element_child().unwrap_or(value);
            Some((child("name")?.text()?, value.text().unwrap_or_default()))
        })
        .collect();
    let text = |name: &'static str| {
        members
            .get(name)
            .copied()
            .ok_or(LoginError::InvalidResponse(name))
    };
    if text("login")? != "true" {
        return Err(LoginError::Rejected {
            reason: text("reason")?.to_owned(),
            message: text("message")?.to_owned(),
        });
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
