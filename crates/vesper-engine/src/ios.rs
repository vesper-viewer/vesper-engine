// SPDX-License-Identifier: MPL-2.0
use crate::login::{self, Credentials};

pub const IOS_CHANNEL: &str = "Vesper Viewer iOS";

fn body(credentials: &Credentials, id0: [u8; 16], token: &str) -> String {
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
    login::request_body(credentials, token, IOS_CHANNEL, &fields)
}

#[cfg(feature = "ios-login")]
pub(crate) fn authenticate(
    credentials: Credentials,
    id0: [u8; 16],
    pending: impl Fn() -> bool,
    prompt: impl FnOnce() -> Result<String, login::LoginError>,
    mut post: impl FnMut(&str, String) -> Result<login::Grant, login::LoginError>,
) -> Result<login::Grant, login::LoginError> {
    use crate::{LoginError, grid};
    if id0 == [0; 16] {
        return Err(LoginError::Request(
            "device identifier unavailable, try again after unlocking".into(),
        ));
    }
    let check = || {
        if pending() {
            Ok(())
        } else {
            Err(LoginError::Cancelled)
        }
    };
    let mut grant = login::authenticate(
        "https",
        || {
            check()?;
            let code = prompt()?;
            check()?;
            Ok(code)
        },
        |token| {
            let request = body(&credentials, id0, token);
            check()?;
            post(grid::ENDPOINT, request)
        },
    )?;
    if !grid::valid(&grant) {
        return Err(LoginError::InvalidResponse(
            "invalid simulator grant, logout unconfirmed",
        ));
    }
    // The iOS client uses UDP for account names. Discard capability URLs at login.
    grant.inbox.seed = None;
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
        let request = body(&credentials, id0, code);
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
