// SPDX-License-Identifier: MPL-2.0
//! Sign-in for a Linux program that runs an avatar with nobody at the keyboard.
//!
//! Terms and required notices are accepted for the account's owner, who chose that by using this
//! module.

use crate::{
    LoginError, Person, device, grid,
    login::{self, Denial, Failure, Grant},
};

/// The channel that every unattended login sends.
pub const CHANNEL: &str = "Vesper Linux Bot";

/// Asks Second Life for a `message_id` in each refusal.
const EXTENDED_ERRORS: &str =
    "<member><name>extended_errors</name><value><int>1</int></value></member>";

const _: () = assert!(
    log::STATIC_MAX_LEVEL as usize <= log::LevelFilter::Info as usize,
    "debug and trace logging in the HTTP client would expose addresses, the session ID and seed"
);

/// The only form of the password that a login needs. Store it as a secret, because it is enough
/// to sign in.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordHash(String);

impl PasswordHash {
    /// Hashes the whole text. Shorten a longer password first if the grid stored a shorter one.
    pub fn of(password: &str) -> Self {
        Self(format!("$1${:x}", md5::compute(password)))
    }

    /// Reads the output of [`Self::to_stored`], which is `$1$` and 32 lowercase hexadecimal digits.
    pub fn from_stored(text: &str) -> Option<Self> {
        let digits = text.strip_prefix("$1$")?;
        (digits.len() == 32
            && digits
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| Self(text.to_owned()))
    }

    pub fn to_stored(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for PasswordHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PasswordHash(hidden)")
    }
}

#[derive(Clone, Debug)]
pub struct Login {
    pub first_name: String,
    /// `Resident` for an account with a single username.
    pub last_name: String,
    pub password: PasswordHash,
    /// The calling program's own version, not the engine's.
    pub version: [u16; 4],
}

#[derive(Clone, Copy, Debug)]
pub enum Destination<'a> {
    /// The live grid. Sends this computer's hashed network and disk identifiers.
    SecondLife,
    /// A test server at an IPv4 loopback address such as `http://127.0.0.1:9000/`.
    Local(&'a str),
}

/// What a login agreed to on the owner's behalf. Report it even if the login then failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Accepted {
    pub terms: bool,
    pub notice: bool,
}

#[derive(Clone, Debug)]
pub struct SignedIn {
    pub person: Person,
    pub accepted: Accepted,
}

#[derive(Debug)]
pub struct Refused {
    pub reason: Refusal,
    pub accepted: Accepted,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.reason.fmt(f)
    }
}

impl std::error::Error for Refused {}

#[derive(Debug)]
pub enum Refusal {
    /// The grid still counts the avatar as online. Wait, then retry.
    StillOnline,
    /// The grid or the region is not taking this login now. Retry later.
    Unavailable,
    /// No usable HTTP answer, a certificate that failed verification, or no connection to the
    /// region after the grid accepted the login. Retry later. The avatar may be online, so the
    /// next attempt can return [`Self::StillOnline`].
    Unreachable,
    /// The name or password is wrong. Stop.
    WrongPassword,
    /// The owner must choose a new password on the website. Stop.
    PasswordReset,
    /// The account or computer is suspended or barred. Stop.
    AccountBlocked,
    /// The grid no longer admits this program or version. Stop.
    ProgramBlocked,
    /// The account uses verification codes, which an unattended program cannot answer. Stop.
    CodeRequired,
    /// The server asked again for something this login had already accepted. Stop.
    AcceptanceIgnored,
    /// The answer broke the protocol or named an unsafe simulator. The avatar may be online.
    InvalidResponse(&'static str),
    /// A refusal the engine does not know, with the server's code if it is safe to show.
    Unrecognized(Option<String>),
    /// [`crate::Client::log_out`] was called.
    Cancelled,
    Busy,
    /// The engine itself failed. Only a new [`crate::Client`] can log in.
    ClientFailed,
    /// The test address is not IPv4 loopback with a port.
    LocalOnly,
    /// The environment replaces the certificates or TLS settings. Nothing was sent.
    CustomTls,
    /// The network address, disk or system version could not be read. Nothing was sent.
    ComputerUnidentified,
    Socket(std::io::Error),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::StillOnline => "the grid still counts the avatar as online",
            Self::Unavailable => "the grid or region is not accepting this login now",
            Self::Unreachable => "no usable answer from the server, or an untrusted certificate",
            Self::WrongPassword => "the account name or password is wrong",
            Self::PasswordReset => "the account needs a new password",
            Self::AccountBlocked => "the account or computer is blocked",
            Self::ProgramBlocked => "the grid does not admit this program or version",
            Self::CodeRequired => "the account requires a verification code",
            Self::AcceptanceIgnored => "the server asked again for terms or a notice",
            Self::InvalidResponse(what) => return write!(f, "invalid login response: {what}"),
            Self::Unrecognized(Some(code)) => return write!(f, "login refused: {code}"),
            Self::Unrecognized(None) => "login refused for an unknown reason",
            Self::Cancelled => "login canceled",
            Self::Busy => "already logging in or online",
            Self::ClientFailed => "the last session failed, use a new client",
            Self::LocalOnly => "use HTTP or HTTPS on an IPv4 loopback address with a port",
            Self::CustomTls => "custom TLS settings are unsupported",
            Self::ComputerUnidentified => "required Linux identifiers are unavailable",
            Self::Socket(error) => return write!(f, "could not open a UDP socket: {error}"),
        })
    }
}

impl std::error::Error for Refusal {}

impl From<LoginError> for Refusal {
    fn from(error: LoginError) -> Self {
        match error {
            LoginError::Busy => Self::Busy,
            LoginError::LocalOnly => Self::LocalOnly,
            LoginError::Cancelled => Self::Cancelled,
            LoginError::InvalidResponse(what) => Self::InvalidResponse(what),
            LoginError::Socket(error) => Self::Socket(error),
            LoginError::Request(_) => Self::Unreachable,
            LoginError::MfaRequired
            | LoginError::MfaRequiresHttps
            | LoginError::InvalidCode
            | LoginError::CodeInput => Self::CodeRequired,
            LoginError::Rejected { .. } => Self::Unrecognized(None),
        }
    }
}

pub(crate) struct Route {
    scheme: String,
    endpoint: String,
    device: String,
    live: bool,
}

impl Route {
    pub(crate) fn to(destination: Destination<'_>) -> Result<Self, Refusal> {
        match destination {
            Destination::SecondLife => {
                if device::custom_tls() {
                    return Err(Refusal::CustomTls);
                }
                device::fields(&device::Linux)
                    .map(Self::second_life)
                    .ok_or(Refusal::ComputerUnidentified)
            }
            Destination::Local(url) => {
                let (scheme, endpoint) = login::local_endpoint(url)?;
                Ok(Self {
                    scheme: scheme.into(),
                    endpoint,
                    device: String::new(),
                    live: false,
                })
            }
        }
    }

    fn second_life(device: String) -> Self {
        Self {
            scheme: "https".into(),
            endpoint: grid::ENDPOINT.into(),
            device,
            live: true,
        }
    }

    fn admit(&self, mut grant: Grant) -> Result<Grant, Refusal> {
        if self.live {
            if !grid::valid(&grant) {
                return Err(Refusal::InvalidResponse("unsafe simulator grant"));
            }
            grant.inbox.use_agni_directory();
        } else {
            if !grant.simulator.ip().is_loopback() {
                return Err(Refusal::InvalidResponse("simulator is not local"));
            }
            grant.inbox.origin = Some(format!("{}://{}", self.scheme, grant.simulator));
        }
        Ok(grant)
    }

    fn refusal(&self, denial: &Denial) -> Refusal {
        if denial.reason == "mfa_challenge" {
            return Refusal::CodeRequired;
        }
        match denial.message_id.as_str() {
            "LoginFailedAuthenticationFailed" => return Refusal::WrongPassword,
            "LoginFailedAuthenticationMFARequired" => return Refusal::CodeRequired,
            "LoginFailedPasswordChanged" | "LoginFailedPasswordReset" => {
                return Refusal::PasswordReset;
            }
            "LoginFailedAlreadyLoggedIn"
            | "LoginFailedPendingLogout"
            | "LoginFailedLoggingOutSession"
            | "LoginFailedPendingLogoutFault"
            // The grid sends these, even `LogoutSucceeded`, while an earlier session closes.
            | "LogoutFailedAgentNotInRegion"
            | "LogoutFailedLoggingOut"
            | "LogoutFailedLogoutBegun"
            | "LogoutFailedPendingLogin"
            | "LogoutFailedRegionGoingOffline"
            | "LogoutFailedStillLoggingOut"
            | "LogoutSucceeded" => return Refusal::StillOnline,
            "LoginFailedAcountSuspended"
            | "LoginFailedAccountDisabled"
            | "LoginFailedComputerProhibited" => return Refusal::AccountBlocked,
            "LoginFailedViewerNotPermitted" | "LoginFailedRequiredUpdate" => {
                return Refusal::ProgramBlocked;
            }
            "LoginFailed"
            | "LoginFailedAccountMaintenance"
            | "LoginFailedEmployeesOnly"
            | "LoginFailedNoNetwork"
            | "LoginFailedPremiumOnly"
            | "LoginFailedRestrictedHours"
            | "LoginFailedUnableToConnectToSimulator"
            | "LoginFailedUnableToCreateSession" => return Refusal::Unavailable,
            _ => {}
        }
        // OpenSimulator reuses both codes for logins that it cannot take now.
        let other_than =
            |usual| !self.live && !denial.message.is_empty() && !denial.message.contains(usual);
        match denial.reason.as_str() {
            "presence" if other_than("already logged in") => Refusal::Unavailable,
            "key" if other_than("Could not authenticate") => Refusal::Unavailable,
            "presence" => Refusal::StillOnline,
            "key" if denial.message_id.is_empty() => Refusal::WrongPassword,
            "update" | "optional" => Refusal::ProgramBlocked,
            "connect" | "Internal Error" => Refusal::Unavailable,
            _ => Refusal::Unrecognized(
                [&denial.message_id, &denial.reason]
                    .into_iter()
                    .find(|code| letters_only(code))
                    .cloned(),
            ),
        }
    }
}

fn letters_only(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b' '))
}

pub(crate) fn authenticate(
    route: &Route,
    login: &Login,
    pending: impl Fn() -> bool,
    mut exchange: impl FnMut(&ureq::Agent, &str, String) -> Result<String, LoginError>,
    accepted: &mut Accepted,
) -> Result<Grant, Refusal> {
    let agent = login::agent(&route.scheme)?;
    let version = login.version.map(|part| part.to_string()).join(".");
    let mut agree = Accepted::default();
    loop {
        if !pending() {
            return Err(Refusal::Cancelled);
        }
        let request = login::method_call(
            [
                ("first", &login.first_name),
                ("last", &login.last_name),
                ("passwd", login.password.to_stored()),
                ("start", "last"),
                ("channel", CHANNEL),
                ("version", &version),
                ("token", ""),
                ("mfa_hash", ""),
            ],
            &format!(
                "{}{EXTENDED_ERRORS}{}{}",
                route.device,
                login::consent(agree.terms, agree.notice),
                login::BUDDY_LIST
            ),
        );
        *accepted = agree;
        let answer = exchange(&agent, &route.endpoint, request)?;
        let denial = match login::read_response(&answer, false) {
            Ok(grant) => return route.admit(grant),
            Err(Failure::Login(error)) => return Err(error.into()),
            Err(Failure::Denied(denial)) => denial,
        };
        let asked = match denial.reason.as_str() {
            "tos" => &mut agree.terms,
            "critical" => &mut agree.notice,
            _ => return Err(route.refusal(&denial)),
        };
        if std::mem::replace(asked, true) {
            return Err(Refusal::AcceptanceIgnored);
        }
    }
}

#[cfg(test)]
mod tests;
