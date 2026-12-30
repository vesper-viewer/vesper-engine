// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    Client, CloseReason, Conversation, Event,
    client::support::{
        AGENT, WAIT, activate, grant, logout_reply, receive_reliable, region_password, reply,
    },
};
use std::{
    cell::RefCell,
    collections::HashMap,
    net::UdpSocket,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use tiny_http::{Response, Server};
use vesper_proto::Message;

const PASSWORD: &str = "only for this test";
const HASH: &str = "$1$67c210359751dc0a0f28eb0a0e14685c";
const SESSION: &str = "22222222-2222-2222-2222-222222222222";
const SEED_PATH: &str = "seed-0a1b2c3d";
#[cfg(feature = "region-events")]
const QUEUE_PATH: &str = "queue-4e5f6a7b";
#[cfg(feature = "region-events")]
const NEXT_SEED_PATH: &str = "seed-8c9d0e1f";
#[cfg(all(feature = "display-names", feature = "region-events"))]
const NAMES_PATH: &str = "names-secret";
#[cfg(all(feature = "display-names", feature = "region-events"))]
const PRIVATE_NAME: &str = "Mystery Guest";
#[cfg(all(feature = "display-names", feature = "region-events"))]
const PRIVATE_USERNAME: &str = "hidden.login";
#[cfg(all(feature = "display-names", feature = "region-events"))]
const PRIVATE_AVATAR: &str = "5c1e7f0a-93d2-4b6e-8a47-1f2d3c4b5a69";
#[cfg(feature = "region-events")]
const PRIVATE_TEXT: &str = "between the two of us";
const CIRCUIT_CODE: &str = "4294967295";
const LOGIN_URL: &str = "https://login.agni.lindenlab.com/cgi-bin/login.cgi";

fn login() -> Login {
    Login {
        first_name: "A&B".into(),
        last_name: "Resident".into(),
        password: PasswordHash::of(PASSWORD),
        version: [3, 1, 4, 15],
    }
}

fn denied(reason: &str, message_id: &str, message: &str) -> String {
    let member = |name, value| {
        format!("<member><name>{name}</name><value><string>{value}</string></value></member>")
    };
    format!(
        "<methodResponse><params><param><value><struct>{}{}{}{}</struct></value></param></params></methodResponse>",
        member("login", "false"),
        member("reason", reason),
        member("message_id", message_id),
        member("message", message),
    )
}

fn fields(request: &str) -> HashMap<String, String> {
    let xml = roxmltree::Document::parse(request).unwrap();
    let mut fields = HashMap::new();
    for name in xml.descendants().filter(|n| n.has_tag_name("name")) {
        let value = name.next_sibling_element().unwrap();
        let value = value.first_element_child().unwrap();
        let (name, value) = (name.text().unwrap(), value.text().unwrap_or_default());
        let repeated = fields.insert(name.into(), value.into());
        assert!(repeated.is_none(), "{name} was sent twice");
    }
    fields
}

fn live() -> Route {
    Route::second_life(login::linux_fields(
        "6.8",
        "2.39.0",
        64,
        [2, 0, 0, 0, 0, 1],
        "synthetic disk",
    ))
}

fn local() -> Route {
    Route::to(Destination::Local("http://127.0.0.1:1/")).unwrap()
}

fn attempt(
    route: &Route,
    answers: &[String],
) -> (Result<Grant, Refused>, Vec<HashMap<String, String>>) {
    let seen = RefCell::new(Vec::new());
    let mut accepted = Accepted::default();
    let result = authenticate(
        route,
        &login(),
        || true,
        |_, endpoint, body| {
            if route.live {
                assert_eq!(endpoint, LOGIN_URL);
            }
            assert!(!body.contains(PASSWORD));
            let mut seen = seen.borrow_mut();
            seen.push(fields(&body));
            Ok(answers[seen.len() - 1].clone())
        },
        &mut accepted,
    )
    .map_err(|reason| Refused { reason, accepted });
    (result, seen.into_inner())
}

fn refusal(route: &Route, reason: &str, message_id: &str, message: &str) -> Refusal {
    let (result, seen) = attempt(route, &[denied(reason, message_id, message)]);
    assert_eq!(seen.len(), 1, "{reason} {message_id}");
    let refused = result.err().unwrap();
    assert_eq!(refused.accepted, Accepted::default());
    refused.reason
}

#[test]
fn a_stored_hash_replaces_the_password() {
    let hash = PasswordHash::of(PASSWORD);
    assert_eq!(hash.to_stored(), HASH);
    assert!(PasswordHash::from_stored(HASH) == Some(hash));
    for bad in [
        PASSWORD,
        "",
        "$1$",
        &HASH[3..],
        &HASH[..34],
        &format!("{HASH}0"),
        &format!("{HASH}\n"),
        &HASH.to_uppercase(),
        "$1$+7c210359751dc0a0f28eb0a0e14685c",
    ] {
        assert!(PasswordHash::from_stored(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn second_life_receives_the_bot_identity_and_consent_only_when_it_asks() {
    let (result, seen) = attempt(
        &live(),
        &[
            denied("tos", "", ""),
            denied("critical", "", ""),
            grant("8.8.8.8", 13000),
        ],
    );
    assert!(result.is_ok());
    let consent: Vec<_> = seen
        .iter()
        .map(|f| (f["agree_to_tos"].as_str(), f["read_critical"].as_str()))
        .collect();
    assert_eq!(consent, [("0", "0"), ("1", "0"), ("1", "1")]);
    for request in seen {
        assert_eq!(request["channel"], "Vesper Linux Bot");
        assert_eq!(request["version"], "3.1.4.15");
        assert_eq!(request["platform"], "lnx");
        assert_eq!(request["first"], "A&B");
        assert_eq!(request["passwd"], HASH);
        assert_eq!(request["token"], "");
        assert_eq!(request["extended_errors"], "1");
        assert!(!request["mac"].is_empty() && !request["id0"].is_empty());
    }
}

#[test]
fn a_repeated_demand_ends_the_login_and_still_reports_the_acceptance() {
    let (result, seen) = attempt(&live(), &[denied("tos", "", ""), denied("tos", "", "")]);
    let refused = result.err().unwrap();
    assert!(matches!(refused.reason, Refusal::AcceptanceIgnored));
    assert_eq!(
        refused.accepted,
        Accepted {
            terms: true,
            notice: false
        }
    );
    assert_eq!(seen.len(), 2);

    let (result, _) = attempt(
        &live(),
        &[denied("critical", "", ""), denied("presence", "", "")],
    );
    let refused = result.err().unwrap();
    assert!(matches!(refused.reason, Refusal::StillOnline));
    assert!(refused.accepted.notice && !refused.accepted.terms);
}

#[test]
fn cancelling_after_a_demand_accepts_nothing() {
    let asked = RefCell::new(false);
    let mut accepted = Accepted::default();
    let result = authenticate(
        &live(),
        &login(),
        || !*asked.borrow(),
        |_, _, _| {
            assert!(!asked.replace(true));
            Ok(denied("tos", "", ""))
        },
        &mut accepted,
    );
    assert!(matches!(result, Err(Refusal::Cancelled)));
    assert_eq!(accepted, Accepted::default());
}

#[test]
fn each_refusal_has_its_own_reason() {
    use Refusal::*;
    macro_rules! expect {
        ($($reason:literal, $id:literal => $refusal:pat),* $(,)?) => {$(
            let got = refusal(&live(), $reason, $id, "");
            assert!(matches!(got, $refusal), "{} {}: {got:?}", $reason, $id);
        )*};
    }
    expect! {
        "presence", "" => StillOnline,
        "presence", "LoginFailedAlreadyLoggedIn" => StillOnline,
        "key", "LoginFailedPendingLogout" => StillOnline,
        "key", "LogoutFailedStillLoggingOut" => StillOnline,
        "key", "LogoutSucceeded" => StillOnline,
        "key", "" => WrongPassword,
        "key", "LoginFailedAuthenticationFailed" => WrongPassword,
        "key", "LoginFailedPasswordReset" => PasswordReset,
        "key", "LoginFailedAcountSuspended" => AccountBlocked,
        "key", "LoginFailedAccountDisabled" => AccountBlocked,
        "presence", "LoginFailedEmployeesOnly" => Unavailable,
        "key", "LoginFailedUnableToConnectToSimulator" => Unavailable,
        "connect", "" => Unavailable,
        "update", "" => ProgramBlocked,
        "key", "LoginFailedViewerNotPermitted" => ProgramBlocked,
        "mfa_challenge", "LoginFailedAuthenticationMFARequired" => CodeRequired,
    }
    for (reason, id, code) in [
        ("brand_new", "", Some("brand_new")),
        ("key", "LoginFailedBrandNew", Some("LoginFailedBrandNew")),
        ("other", "LogoutBrandNew", Some("LogoutBrandNew")),
        (HASH, SESSION, None),
    ] {
        let Unrecognized(got) = refusal(&live(), reason, id, "") else {
            panic!("{reason}")
        };
        assert_eq!(got.as_deref(), code);
    }
    let handoff = "<methodResponse><params><param><value><struct><member><name>login</name><value>indeterminate</value></member></struct></value></param></params></methodResponse>";
    for (answer, what) in [
        (handoff.to_owned(), "login handoff blocked"),
        (grant("127.0.0.1", 13000), "unsafe simulator grant"),
        ("<html/>".into(), "unexpected login envelope"),
    ] {
        let (result, _) = attempt(&live(), &[answer]);
        assert!(matches!(result.err().unwrap().reason, InvalidResponse(got) if got == what));
    }
}

#[test]
fn a_local_region_problem_is_not_a_wrong_password_or_an_online_avatar() {
    let wrong = "Could not authenticate your avatar. Please check your username and password";
    for message in [wrong, ""] {
        assert!(matches!(
            refusal(&local(), "key", "", message),
            Refusal::WrongPassword
        ));
    }
    assert!(matches!(
        refusal(&local(), "key", "", "The region is not responding."),
        Refusal::Unavailable
    ));
    let online = "You appear to be already logged in. Please wait a minute or two and retry.";
    assert!(matches!(
        refusal(&local(), "presence", "", online),
        Refusal::StillOnline
    ));
    assert!(matches!(
        refusal(&local(), "presence", "", "Logins are currently restricted."),
        Refusal::Unavailable
    ));
    assert!(matches!(
        refusal(&local(), "key", "LoginFailedAuthenticationFailed", ""),
        Refusal::WrongPassword
    ));
}

static LOG: Mutex<String> = Mutex::new(String::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        use std::fmt::Write;
        writeln!(LOG.lock().unwrap(), "{}", record.args()).unwrap();
    }
    fn flush(&self) {}
}

/// ureq logs each 16 bytes as eight four-digit hexadecimal groups, then as text.
fn dumped(log: &str) -> String {
    let bytes: Vec<u8> = log
        .lines()
        .filter(|line| line.len() == 57 && line.is_ascii())
        .flat_map(|line| line[..40].split_ascii_whitespace())
        .flat_map(|pair| [&pair[..2], &pair[2..]])
        .filter_map(|digits| u8::from_str_radix(digits, 16).ok())
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn assert_no_secret(text: &str) {
    for secret in [PASSWORD, HASH, &HASH[3..], SESSION, SEED_PATH, CIRCUIT_CODE] {
        assert!(!text.contains(secret), "found {secret}");
    }
    #[cfg(feature = "region-events")]
    for secret in [QUEUE_PATH, NEXT_SEED_PATH, PRIVATE_TEXT] {
        assert!(!text.contains(secret), "found {secret}");
    }
    #[cfg(all(feature = "display-names", feature = "region-events"))]
    for secret in [NAMES_PATH, PRIVATE_NAME, PRIVATE_USERNAME, PRIVATE_AVATAR] {
        assert!(!text.contains(secret), "found {secret}");
    }
    #[cfg(all(feature = "outfit", feature = "region-events"))]
    for secret in crate::client::outfit_tests::SECRETS {
        assert!(!text.contains(secret), "found {secret}");
    }
}

#[cfg(all(feature = "display-names", feature = "region-events"))]
fn debug_output_of_name_lookups(
    client: &Client,
    events: &std::sync::mpsc::Receiver<Event>,
    http: &Server,
) -> String {
    use crate::client::name_tests::{row, username};
    let avatar = PRIVATE_AVATAR.parse().unwrap();
    let mut shown = String::new();
    for status in [200, 500] {
        client.request_display_name(avatar).unwrap();
        loop {
            let mut request = http.recv_timeout(WAIT).unwrap().unwrap();
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            let (answer, status) = if request.url().contains(NAMES_PATH) {
                let username = username(PRIVATE_USERNAME);
                let row = row(avatar, PRIVATE_NAME, &username);
                let page = format!("<llsd><map><key>agents</key><array>{row}</array></map></llsd>");
                (page, status)
            } else if body.contains("GetDisplayNames") {
                let url = format!("http://{}/{NAMES_PATH}", http.server_addr());
                let map = format!("<key>GetDisplayNames</key><string>{url}</string>");
                (format!("<llsd><map>{map}</map></llsd>"), 200)
            } else {
                (String::new(), 500)
            };
            let done = request.url().contains(NAMES_PATH);
            let answer = Response::from_string(answer).with_status_code(status);
            request.respond(answer).unwrap();
            if done {
                break;
            }
        }
        let event = events.recv_timeout(WAIT).unwrap();
        let Event::DisplayName { result, .. } = &event else {
            panic!("{event:?}");
        };
        let username = result
            .as_ref()
            .ok()
            .and_then(|name| name.username.as_deref());
        assert_eq!(username, (status == 200).then_some(PRIVATE_USERNAME));
        shown += &format!("{event:?}");
        if let Err(error) = result {
            shown += &format!("{error} {error:?}");
        }
    }
    shown
}

#[cfg(feature = "region-events")]
fn answer_event_queue(http: Server) -> thread::JoinHandle<tiny_http::Request> {
    let port = http.server_addr().to_ip().unwrap().port();
    thread::spawn(move || {
        let queue = format!("http://127.0.0.1:{port}/{QUEUE_PATH}");
        let event = format!(
            "<map><key>message</key><string>Test</string>\
             <key>body</key><map><key>text</key><string>{PRIVATE_TEXT}</string></map></map>"
        );
        for (path, status, answer) in [
            (
                SEED_PATH,
                200,
                format!("<llsd><map><key>EventQueueGet</key><string>{queue}</string></map></llsd>"),
            ),
            (
                QUEUE_PATH,
                200,
                format!(
                    "<llsd><map><key>events</key><array>{event}</array>\
                     <key>id</key><integer>1</integer></map></llsd>"
                ),
            ),
            (QUEUE_PATH, 500, format!("{QUEUE_PATH} {PRIVATE_TEXT}")),
        ] {
            let request = http.recv_timeout(WAIT).unwrap().unwrap();
            assert_eq!(request.url(), format!("/{path}"));
            request
                .respond(Response::from_string(answer).with_status_code(status))
                .unwrap();
        }
        http.recv_timeout(WAIT).unwrap().unwrap()
    })
}

#[test]
fn a_whole_session_keeps_secrets_out_of_logs_errors_and_debug_output() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.server_addr());
    #[cfg(feature = "region-events")]
    let (region, http) = crate::events::tests::region_sockets();
    #[cfg(not(feature = "region-events"))]
    let region = UdpSocket::bind("127.0.0.1:0").unwrap();
    region.set_read_timeout(Some(WAIT)).unwrap();
    let port = region.local_addr().unwrap().port();
    #[cfg(feature = "region-events")]
    let event_queue = answer_event_queue(http);
    let (client, events) = Client::new();
    #[cfg(feature = "region-events")]
    client.listen_for_region_events();
    let login = login();
    let mut shown = format!("{login:?} {:?}", login.password);

    let signed_in = thread::scope(|threads| {
        let attempt = threads.spawn(|| client.log_in_unattended(Destination::Local(&url), &login));
        for answer in [
            denied("tos", "", HASH),
            denied("critical", "", HASH),
            grant("127.0.0.1", port).replace(
                "</struct>",
                &format!("<member><name>seed_capability</name><value>http://127.0.0.1:{port}/{SEED_PATH}</value></member></struct>"),
            ),
        ] {
            let mut request = server.recv_timeout(WAIT).unwrap().unwrap();
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            let sent = fields(&body);
            assert_eq!(sent["passwd"], HASH);
            assert_eq!(sent["channel"], "Vesper Linux Bot");
            assert!(!sent.contains_key("mac") && !sent.contains_key("id0"));
            request.respond(Response::from_string(answer)).unwrap();
        }
        attempt.join().unwrap().unwrap()
    });
    assert_eq!(signed_in.person.name, "A&B Resident");
    assert!(signed_in.accepted.terms && signed_in.accepted.notice);
    shown += &format!("{signed_in:?}");

    let region = activate(region, &events);
    #[cfg(feature = "region-events")]
    let (region, new_queue) = {
        let held = event_queue.join().unwrap();
        crate::client::teleport_tests::travel(&client, &events, &region, held, NEXT_SEED_PATH)
    };
    #[cfg(all(feature = "display-names", feature = "region-events"))]
    {
        shown += &debug_output_of_name_lookups(&client, &events, &new_queue);
    }
    #[cfg(feature = "region-events")]
    let service_port = new_queue.server_addr().to_ip().unwrap().port();
    #[cfg(not(feature = "region-events"))]
    let service_port = port;
    let ports = [port, region.local_addr().unwrap().port(), service_port];
    #[cfg(all(feature = "nearby-avatars", feature = "region-events"))]
    {
        shown += &crate::client::nearby_tests::debug_output(&client, &events, &region);
    }
    #[cfg(feature = "sitting")]
    {
        shown += &crate::client::sit_tests::debug_output(&client, &events, &region);
    }
    #[cfg(all(feature = "outfit", feature = "region-events"))]
    {
        shown += &crate::client::outfit_tests::debug_output(&client, &events, &region, &new_queue);
    }
    let id = client.send(Conversation::Nearby, "hello").unwrap();
    let sent = receive_reliable(&region);
    assert!(matches!(sent.message, Message::ChatFromViewer { .. }));
    reply(&region, 6, Message::PacketAck(vec![sent.sequence]));
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Acknowledged(id));
    client.log_out();
    assert_eq!(
        receive_reliable(&region).message,
        Message::LogoutRequest { agent: AGENT }
    );
    logout_reply(&region);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::LoggedOut)
    );

    for (reason, id) in [(HASH, SESSION), ("key", HASH), ("presence", HASH)] {
        let answer = denied(reason, id, &format!("{HASH} {SESSION} {SEED_PATH}"));
        let (client, _) = Client::new();
        let refused = thread::scope(|threads| {
            let attempt =
                threads.spawn(|| client.log_in_unattended(Destination::Local(&url), &login));
            let request = server.recv_timeout(WAIT).unwrap().unwrap();
            request.respond(Response::from_string(answer)).unwrap();
            attempt.join().unwrap().unwrap_err()
        });
        shown += &format!(
            "{refused} {refused:?} {} {:?}",
            refused.reason, refused.reason
        );
    }

    log::info!("the logger works");
    let log = LOG.lock().unwrap().clone();
    assert!(log.contains("the logger works"));
    for text in [&log, &dumped(&log), &shown] {
        assert_no_secret(text);
        for port in &ports {
            assert!(!text.contains(&format!(":{port}")), "found a region's port");
        }
    }
}

#[test]
fn local_mistakes_and_a_missing_server_have_their_own_reasons() {
    let (client, _) = Client::new();
    let attempt = |url: &str| {
        let refused = client.log_in_unattended(Destination::Local(url), &login());
        refused.unwrap_err().reason
    };
    assert!(matches!(
        attempt("https://login.agni.lindenlab.com/cgi-bin/login.cgi"),
        Refusal::LocalOnly
    ));
    assert!(matches!(
        attempt("http://10.0.0.1:9000/"),
        Refusal::LocalOnly
    ));
    let free = UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(matches!(
        attempt(&format!("http://{free}/")),
        Refusal::Unreachable
    ));
}

#[test]
#[ignore = "scripts/test-chat --sign-in supplies the isolated region and disposable accounts"]
fn sign_in_time_in_region() {
    const LIMIT: Duration = Duration::from_millis(150);
    const URL: &str = "http://127.0.0.1:9000/";
    let password = region_password();
    let mut times = [Vec::new(), Vec::new()];
    const WARM_UP: usize = 2;
    for round in 0..WARM_UP + 40 {
        let unattended = round % 2 == 1;
        // OpenSimulator can close the circuit before it confirms a logout.
        let name = ["Ada", "Ben", "Cal"][round % 3];
        let (client, events) = Client::new();
        let started = Instant::now();
        if unattended {
            let login = Login {
                first_name: name.into(),
                password: PasswordHash::of(&password),
                ..login()
            };
            client
                .log_in_unattended(Destination::Local(URL), &login)
                .unwrap();
        } else {
            let credentials = crate::Credentials {
                first_name: name.into(),
                last_name: "Resident".into(),
                password: password.clone(),
            };
            client.log_in(URL, credentials).unwrap();
        }
        while !matches!(events.recv_timeout(WAIT).unwrap(), Event::Active { .. }) {}
        if round >= WARM_UP {
            times[usize::from(unattended)].push(started.elapsed());
        }
        client.log_out();
        thread::sleep(Duration::from_millis(100));
    }
    for (name, times) in ["log_in", "log_in_unattended"].into_iter().zip(&mut times) {
        times.sort_unstable();
        assert_eq!(times.len(), 20);
        let [typical, slow, slowest] = [10, 18, 19].map(|index| times[index]);
        println!(
            "{name}: 20 sign-ins. Typical {typical:?}, 95% within {slow:?}, slowest {slowest:?}"
        );
        assert!(slow <= LIMIT, "95% of {name} calls took up to {slow:?}");
    }
}
