// SPDX-License-Identifier: MPL-2.0
use crate::login::{self, Credentials};

pub const IOS_CHANNEL: &str = "Vesper Viewer iOS";

fn body(credentials: &Credentials, id0: [u8; 16], token: &str, remembered: &str) -> String {
    let digest = u128::from_be_bytes(id0);
    let fields = format!(
        "<member><name>platform</name><value><string>ios</string></value></member>\
         <member><name>platform_string</name><value><string>iOS</string></value></member>\
         <member><name>address_size</name><value><int>64</int></value></member>\
         <member><name>id0</name><value><string>{digest:032x}</string></value></member>\
         <member><name>agree_to_tos</name><value><int>0</int></value></member>\
         <member><name>read_critical</name><value><int>0</int></value></member>\
         <member><name>options</name><value><array><data><value><string>buddy-list</string></value></data></array></value></member>"
    );
    login::request_body(credentials, token, remembered, IOS_CHANNEL, &fields)
}

/// A successful login may supply a new, opaque device grant. Keep it out of diagnostics.
/// The app owns consent and secure storage after activation.
#[cfg(feature = "ios-login")]
pub struct IosLogin {
    pub person: crate::Person,
    pub new_trust: Option<String>,
}

#[cfg(feature = "ios-login")]
pub(crate) enum Route {
    Device([u8; 16]),
    #[cfg(all(
        feature = "ios-login-fixture",
        any(
            target_os = "linux",
            target_os = "macos",
            all(target_os = "ios", target_abi = "sim")
        )
    ))]
    Fixture(u16),
}

#[cfg(feature = "ios-login")]
pub(crate) fn authenticate(
    credentials: Credentials,
    route: Route,
    remembered: Option<&str>,
    pending: impl Fn() -> bool,
    prompt: impl FnOnce() -> Result<String, login::LoginError>,
    mut post: impl FnMut(&str, String) -> Result<login::Grant, login::LoginError>,
) -> Result<login::Grant, login::LoginError> {
    use crate::{LoginError, grid};
    let endpoint = match route {
        Route::Device(id0) => {
            if id0 == [0; 16] {
                return Err(LoginError::Request(
                    "device identifier unavailable, try again after unlocking".into(),
                ));
            }
            grid::ENDPOINT.to_owned()
        }
        #[cfg(all(
            feature = "ios-login-fixture",
            any(
                target_os = "linux",
                target_os = "macos",
                all(target_os = "ios", target_abi = "sim")
            )
        ))]
        Route::Fixture(port) => {
            if port == 0 {
                return Err(LoginError::LocalOnly);
            }
            format!("https://127.0.0.1:{port}/")
        }
    };
    let check = || pending().then_some(()).ok_or(LoginError::Cancelled);
    let mut grant = login::authenticate(
        "https",
        || {
            check()?;
            let code = prompt()?;
            check()?;
            Ok(code)
        },
        |token| {
            let saved = remembered
                .filter(|s| token.is_empty() && login::valid_trust(s))
                .unwrap_or("");
            let request = match route {
                Route::Device(id0) => body(&credentials, id0, token, saved),
                #[cfg(all(
                    feature = "ios-login-fixture",
                    any(
                        target_os = "linux",
                        target_os = "macos",
                        all(target_os = "ios", target_abi = "sim")
                    )
                ))]
                Route::Fixture(_) => login::request_body(
                    &credentials,
                    token,
                    saved,
                    login::VIEWER_CHANNEL,
                    "<member><name>options</name><value><array><data><value><string>buddy-list</string></value></data></array></value></member>",
                ),
            };
            check()?;
            let mut grant = post(&endpoint, request)?;
            // Only a successful challenge issues new trust. Reuse cannot extend its lifetime.
            if token.is_empty() || !pending() {
                grant.new_trust = None;
            }
            Ok(grant)
        },
    )?;
    match route {
        Route::Device(_) => {
            if !grid::valid(&grant) {
                return Err(LoginError::InvalidResponse(
                    "invalid simulator grant, logout unconfirmed",
                ));
            }
            grant.inbox.use_agni_directory();
        }
        #[cfg(all(
            feature = "ios-login-fixture",
            any(
                target_os = "linux",
                target_os = "macos",
                all(target_os = "ios", target_abi = "sim")
            )
        ))]
        Route::Fixture(_) => {
            if *grant.simulator.ip() != std::net::Ipv4Addr::LOCALHOST {
                return Err(LoginError::LocalOnly);
            }
            grant.inbox.display_only = true;
            grant.inbox.origin = Some(endpoint.trim_end_matches('/').to_owned());
        }
    }
    Ok(grant)
}

/// Check both requests against a synthetic digest without any network or account input.
#[cfg(all(
    feature = "ios-login-proof",
    any(target_os = "linux", target_os = "macos")
))]
pub fn ios_login_proof(id0: [u8; 16], expected_hex: &str) -> bool {
    let credentials = Credentials {
        first_name: "Test".into(),
        last_name: "Resident".into(),
        password: "synthetic".into(),
    };
    ["", "012345"].into_iter().all(|code| {
        let request = body(&credentials, id0, code, "");
        let Ok(document) = roxmltree::Document::parse(&request) else {
            return false;
        };
        let mut values = document
            .descendants()
            .filter(|node| node.has_tag_name("name") && node.text() == Some("id0"));
        values
            .next()
            .and_then(|node| node.next_sibling_element()?.first_element_child()?.text())
            == Some(expected_hex)
            && values.next().is_none()
    })
}
