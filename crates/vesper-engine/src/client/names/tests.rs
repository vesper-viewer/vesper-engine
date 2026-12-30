// SPDX-License-Identifier: MPL-2.0
#[cfg(target_os = "linux")]
mod opensim;

use super::super::{
    Client, Conversation, Crash, Event, lock,
    region_events::tests::{QUIET, Region},
    support::{WAIT, activate, credentials, reply},
};
use super::{AvatarName, DisplayName, NameError, look_up};
use crate::{CloseReason, SendError, SendId, clock, inbox::Worker};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use tiny_http::{Header, Request, Response};
use uuid::Uuid;
use vesper_proto::Message;

pub(crate) const FAR: &str =
    "<key>display_name_expires</key><date>9999-01-01T00:00:00.000000Z</date>";

pub(crate) type Page = Response<std::io::Cursor<Vec<u8>>>;

impl Region {
    fn name_request(&self, path: &str) -> Request {
        loop {
            let mut request = self.http.recv_timeout(WAIT).unwrap().expect("a lookup");
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            let wanted = match path {
                "/seed" => body.contains("<string>GetDisplayNames</string>"),
                _ => request.url().starts_with(path),
            };
            if wanted {
                return request;
            }
            assert!(!request.url().starts_with("/names"));
            assert!(!body.contains("GetDisplayNames"));
            request.respond(Response::empty(500)).unwrap();
        }
    }

    pub(crate) fn no_name_is_asked_for(&self) {
        let end = Instant::now() + QUIET;
        while let Some(left) = end.checked_duration_since(Instant::now())
            && let Some(request) = self.http.recv_timeout(left).unwrap()
        {
            assert!(!request.url().starts_with("/names"));
            request.respond(Response::empty(500)).unwrap();
        }
    }

    pub(crate) fn asked_for_service(&self) -> Request {
        self.name_request("/seed")
    }

    pub(crate) fn service(&self) -> Page {
        let url = format!("http://{}/names", self.http.server_addr());
        Response::from_string(format!(
            "<llsd><map><key>GetDisplayNames</key><string>{url}</string></map></llsd>"
        ))
    }

    pub(crate) fn open_names(&self) {
        self.asked_for_service().respond(self.service()).unwrap();
    }

    pub(crate) fn asked(&self) -> (Request, Vec<Uuid>) {
        let request = self.name_request("/names");
        let query = request.url().strip_prefix("/names?").unwrap();
        let ids = query
            .split('&')
            .map(|pair| Uuid::parse_str(pair.strip_prefix("ids=").unwrap()).unwrap())
            .collect();
        (request, ids)
    }
}

pub(crate) fn row(avatar: Uuid, name: &str, rest: &str) -> String {
    format!(
        "<map><key>id</key><uuid>{avatar}</uuid>\
         <key>display_name</key><string>{name}</string>{rest}</map>"
    )
}

pub(crate) fn username(text: &str) -> String {
    format!("<key>username</key><string>{text}</string>")
}

pub(crate) fn page(rows: &str) -> Page {
    Response::from_string(format!(
        "<llsd><map><key>agents</key><array>{rows}</array></map></llsd>"
    ))
}

pub(crate) fn chosen(request: SendId, name: &str) -> Event {
    found(request, DisplayName::Chosen(name.into()), None)
}

fn not_set(name: &str) -> DisplayName {
    DisplayName::NotSet {
        account_name: name.into(),
    }
}

fn found(request: SendId, display_name: DisplayName, username: Option<&str>) -> Event {
    let name = AvatarName {
        display_name,
        username: username.map(Into::into),
    };
    Event::DisplayName {
        request,
        result: Ok(name),
    }
}

pub(crate) fn failed(request: SendId, error: NameError) -> Event {
    Event::DisplayName {
        request,
        result: Err(error),
    }
}

pub(crate) fn ask_uncached(client: &Client, avatar: Uuid) -> Result<SendId, SendError> {
    lock(&client.state).inbox.names.known = Default::default();
    client.request_display_name(avatar)
}

fn avatar(number: u128) -> Uuid {
    Uuid::from_u128(number)
}

struct Visit {
    client: Client,
    events: Receiver<Event>,
    region: Region,
}

impl Visit {
    fn start() -> Self {
        let (client, events) = Client::new();
        let region = Self::enter(&client, &events);
        Self {
            client,
            events,
            region,
        }
    }

    fn enter(client: &Client, events: &Receiver<Event>) -> Region {
        let mut region = Region::admit_with(|url| _ = client.log_in(url, credentials()).unwrap());
        region.socket = activate(region.socket, events);
        region
    }

    fn load_friend(&self, friend: Uuid) {
        let list = format!(
            "<value><array><data><value><struct><member><name>buddy_id</name>\
             <value>{friend}</value></member></struct></value></data></array></value>"
        );
        let list = roxmltree::Document::parse(&list).unwrap();
        let origin = format!("http://{}", self.region.http.server_addr());
        let seed = format!("{origin}/seed");
        let mut state = lock(&self.client.state);
        let names = std::mem::take(&mut state.inbox.names);
        state.inbox = super::super::Inbox::new(avatar(99), Some(list.root_element()), Some(&seed));
        state.inbox.origin = Some(origin);
        state.inbox.names = names;
        drop(state);
        self.client.start_inbox().unwrap();
        assert!(matches!(self.next(), Event::Friends(Some(list)) if list.len() == 1));
    }

    fn ask(&self, number: u128) -> SendId {
        self.client.request_display_name(avatar(number)).unwrap()
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(WAIT).unwrap()
    }

    fn nothing_follows(&self) {
        let next = self.events.recv_timeout(QUIET);
        assert_eq!(next, Err(RecvTimeoutError::Timeout));
    }
}

#[test]
fn a_chosen_name_no_name_set_and_no_answer_differ() {
    let visit = Visit::start();
    let first = visit.ask(1);
    visit.region.open_names();
    let (held, ids) = visit.region.asked();
    assert_eq!(ids, [avatar(1)]);
    let [unset, unset_too, not_default, missing] = [2, 3, 4, 5].map(|number| visit.ask(number));
    let answer = row(avatar(1), " Mélodie 海 ", &username(" ada.stone "));
    held.respond(page(&answer)).unwrap();
    let name = DisplayName::Chosen("Mélodie 海".into());
    assert_eq!(visit.next(), found(first, name, Some("ada.stone")));

    let (request, ids) = visit.region.asked();
    assert_eq!(ids, [2, 3, 4, 5].map(avatar));
    let flag =
        |value: &str| format!("<key>is_display_name_default</key><boolean>{value}</boolean>");
    let rows = [
        row(avatar(9), "Nobody asked", &username("nobody.asked")),
        row(
            avatar(2),
            "Stone Linden",
            &(flag("true") + &username("stone.linden")),
        ),
        row(avatar(3), "Pebble", &(username("pebble") + &flag("1"))),
        row(avatar(4), "Stone Linden", &flag("0")),
    ];
    request.respond(page(&rows.concat())).unwrap();
    for (request, name, username) in [
        (unset, "Stone Linden", "stone.linden"),
        (unset_too, "Pebble", "pebble"),
    ] {
        assert_eq!(visit.next(), found(request, not_set(name), Some(username)));
    }
    assert_eq!(visit.next(), chosen(not_default, "Stone Linden"));
    assert_eq!(visit.next(), failed(missing, NameError::Unavailable));

    let nobody = visit.client.request_display_name(Uuid::nil()).unwrap();
    assert_eq!(visit.next(), failed(nobody, NameError::Unavailable));
    visit.region.quiet();
    visit.nothing_follows();
}

#[test]
fn a_name_without_a_usable_username_says_so_and_never_invents_one() {
    let visit = Visit::start();
    let read = |rest: &str| row(avatar(1), "Stone Linden", rest);
    let default = "<key>is_display_name_default</key><boolean>1</boolean>\
                   <key>legacy_first_name</key><string>Stone</string>\
                   <key>legacy_last_name</key><string>Linden</string>";
    let [one, other] = ["stone.linden", "pebble"].map(username);
    let answers = [
        read(default),
        read(&(default.to_owned() + &username(""))),
        read(&(default.to_owned() + &username("  "))),
        read(&(default.to_owned() + &username("stone&#10;linden"))),
        read(&(default.to_owned() + &username(&avatar(1).to_string()))),
        read(&(default.to_owned() + "<key>username</key><integer>7</integer>")),
        read(&(default.to_owned() + &one + &other)),
        read(&(default.to_owned() + &one)) + &read(&(default.to_owned() + &other)),
        read(&(default.to_owned() + &one)) + &read(default),
        read(&(default.to_owned() + &username(&"a".repeat(256)) + FAR)),
    ];
    for (round, answer) in answers.into_iter().enumerate() {
        let request = visit.ask(1);
        if round == 0 {
            visit.region.open_names();
        }
        visit.region.asked().0.respond(page(&answer)).unwrap();
        assert_eq!(visit.next(), found(request, not_set("Stone Linden"), None));
    }
    let request = visit.ask(1);
    assert_eq!(visit.next(), found(request, not_set("Stone Linden"), None));
    visit.region.quiet();
}

#[test]
fn a_comment_inside_a_name_never_shortens_it() {
    let visit = Visit::start();
    let request = visit.ask(1);
    visit.region.open_names();
    let split = username("ada<!-- note -->.stone");
    let answer = page(&row(avatar(1), "Ada<!-- note --> S", &split));
    visit.region.asked().0.respond(answer).unwrap();
    let name = DisplayName::Chosen("Ada S".into());
    assert_eq!(visit.next(), found(request, name, Some("ada.stone")));
}

#[test]
fn a_bad_answer_fails_its_requests_and_the_next_lookup_works() {
    let visit = Visit::start();
    let refused = visit.ask(1);
    let request = visit.region.name_request("/seed");
    request.respond(Response::empty(500)).unwrap();
    assert_eq!(visit.next(), failed(refused, NameError::Unavailable));

    let name = |name: &str| row(avatar(1), name, "");
    let service_is_asked_for_again = [
        Response::from_string("not found").with_status_code(404),
        Response::from_string("<llsd><map>"),
        Response::from_string("<llsd><map><key>agents</key><map /></map></llsd>"),
        Response::from_string("a".repeat(600 * 1024)),
    ];
    let service_is_kept = [
        page(&(name("Ada") + &name("Ben"))),
        page(&name("")),
        page(&name("Ada&#10;Ben")),
        page(&name(&avatar(1).to_string())),
        page("<map><key>id</key><uuid>1</uuid></map>"),
    ];
    for answer in service_is_asked_for_again {
        let request = visit.ask(1);
        visit.region.open_names();
        visit.region.asked().0.respond(answer).unwrap();
        assert_eq!(visit.next(), failed(request, NameError::Unavailable));
    }
    for (round, answer) in service_is_kept.into_iter().enumerate() {
        let request = visit.ask(1);
        if round == 0 {
            visit.region.open_names();
        }
        visit.region.asked().0.respond(answer).unwrap();
        assert_eq!(visit.next(), failed(request, NameError::Unavailable));
    }
    let request = visit.ask(1);
    visit.region.asked().0.respond(page(&name("Ada"))).unwrap();
    assert_eq!(visit.next(), chosen(request, "Ada"));
    visit.nothing_follows();
}

#[test]
fn waiting_names_share_lookups_and_no_name_is_asked_for_twice() {
    let visit = Visit::start();
    let first = visit.ask(1);
    visit.region.open_names();
    let (held, _) = visit.region.asked();
    let again = visit.ask(1);
    let mut waiting: BTreeSet<_> = (2..=46).map(|number| visit.ask(number)).collect();
    waiting.extend((2..=46).map(|number| visit.ask(number)));
    visit.region.quiet();
    held.respond(page(&row(avatar(1), "Ada", ""))).unwrap();
    for request in [first, again] {
        assert_eq!(visit.next(), chosen(request, "Ada"));
    }
    let mut asked = Vec::new();
    for size in [40, 5] {
        let (request, ids) = visit.region.asked();
        assert_eq!(ids.len(), size);
        let rows: String = ids.iter().map(|&id| row(id, "Ben", "")).collect();
        request.respond(page(&rows)).unwrap();
        asked.extend(ids);
        for _ in 0..size * 2 {
            let Event::DisplayName { request, result } = visit.next() else {
                panic!("only names are due");
            };
            assert!(waiting.remove(&request));
            assert_eq!(result.unwrap().display_name.text(), "Ben");
        }
    }
    asked.sort_unstable();
    assert_eq!(asked, (2..=46).map(avatar).collect::<Vec<_>>());
    assert!(waiting.is_empty());
    visit.nothing_follows();
}

#[test]
fn a_name_is_remembered_only_while_the_service_allows_it() {
    let visit = Visit::start();
    let no_store = Header::from_bytes("Cache-Control", "no-store").unwrap();
    let an_hour = Header::from_bytes("Cache-Control", "max-age=3600").unwrap();
    let past = "<key>display_name_expires</key><date>2010-04-16T21:32:26Z</date>";
    let read = |rest: &str| page(&row(avatar(1), "Ada", &(username("ada.stone") + rest)));
    let named = |request| {
        let name = DisplayName::Chosen("Ada".into());
        found(request, name, Some("ada.stone"))
    };
    let answers = [
        (read(""), false),
        (read(past).with_header(an_hour.clone()), false),
        (read(FAR).with_header(no_store), false),
        (read("").with_header(an_hour), true),
    ];
    for (round, (answer, remembered)) in answers.into_iter().enumerate() {
        let request = visit.ask(1);
        if round == 0 {
            visit.region.open_names();
        }
        visit.region.asked().0.respond(answer).unwrap();
        assert_eq!(visit.next(), named(request));
        if remembered {
            let request = visit.ask(1);
            assert_eq!(visit.next(), named(request));
            visit.region.quiet();
        }
    }
}

#[test]
fn a_friend_and_a_request_share_one_lookup() {
    let visit = Visit::start();
    let friend = avatar(1);
    visit.load_friend(friend);
    visit.region.open_names();
    let (held, ids) = visit.region.asked();
    assert_eq!(ids, [friend]);
    let request = visit.ask(1);
    visit.region.quiet();
    held.respond(page(&row(friend, "Ada", ""))).unwrap();
    assert!(matches!(
        visit.next(),
        Event::FriendChanged(changed) if changed.display_name.as_deref() == Some("Ada")
    ));
    assert_eq!(visit.next(), chosen(request, "Ada"));
    let later = visit.ask(1);
    let (request, _) = visit.region.asked();
    request.respond(page(&row(friend, "Ada B", ""))).unwrap();
    assert!(matches!(visit.next(), Event::FriendChanged(_)));
    assert_eq!(visit.next(), chosen(later, "Ada B"));
}

#[test]
fn a_failed_request_leaves_the_names_of_friends_to_their_own_lookup() {
    let visit = Visit::start();
    let request = visit.ask(1);
    let seed = visit.region.name_request("/seed");
    visit.load_friend(avatar(2));
    seed.respond(Response::empty(500)).unwrap();
    assert_eq!(visit.next(), failed(request, NameError::Unavailable));
    visit.region.open_names();
    let (lookup, ids) = visit.region.asked();
    assert_eq!(ids, [avatar(2)]);
    lookup.respond(page(&row(avatar(2), "Ben", ""))).unwrap();
    assert!(matches!(
        visit.next(),
        Event::FriendChanged(changed) if changed.display_name.as_deref() == Some("Ben")
    ));
}

#[test]
fn logout_answers_a_waiting_name_and_a_late_one_never_crosses_logins() {
    let visit = Visit::start();
    let request = visit.ask(1);
    visit.region.open_names();
    let (late, _) = visit.region.asked();
    visit.client.log_out();
    assert_eq!(visit.next(), failed(request, NameError::Closed));
    assert!(visit.client.request_display_name(avatar(1)).is_err());
    visit.region.finish_logout(&visit.events);

    let next = Visit::enter(&visit.client, &visit.events);
    let request = visit.ask(1);
    next.open_names();
    let (current, _) = next.asked();
    late.respond(page(&row(avatar(1), "Old", FAR))).unwrap();
    visit.nothing_follows();
    current.respond(page(&row(avatar(1), "New", ""))).unwrap();
    assert_eq!(visit.next(), chosen(request, "New"));
    visit.nothing_follows();
}

#[test]
fn a_logout_before_the_service_is_known_ends_the_lookup_there() {
    let visit = Visit::start();
    visit.load_friend(avatar(2));
    let seed = visit.region.asked_for_service();
    visit.client.log_out();
    seed.respond(visit.region.service()).unwrap();
    visit.region.quiet();
}

#[test]
fn a_close_and_a_crash_answer_every_waiting_name_before_closing() {
    for crash in [None, Some(Crash::Unlocked), Some(Crash::BeforeFlush)] {
        let visit = Visit::start();
        let first = visit.ask(1);
        visit.region.open_names();
        let (late, _) = visit.region.asked();
        let second = visit.ask(2);
        let reason = if crash.is_some() {
            lock(&visit.client.state).crash = crash;
            CloseReason::TimedOut
        } else {
            CloseReason::ClosedBySimulator
        };
        reply(&visit.region.socket, 6, Message::CloseCircuit);
        for request in [first, second] {
            assert_eq!(visit.next(), failed(request, NameError::Closed));
        }
        assert_eq!(visit.next(), Event::Closed(reason));
        late.respond(page(&row(avatar(1), "Ada", ""))).unwrap();
        visit.nothing_follows();
        assert!(visit.client.request_display_name(avatar(1)).is_err());
    }
}

#[test]
fn a_silent_service_delays_no_chat_and_every_request_ends_within_a_minute() {
    let visit = Visit::start();
    let request = visit.ask(1);
    visit.region.open_names();
    let (late, _) = visit.region.asked();
    let chat = visit
        .client
        .send(Conversation::Nearby, "still here")
        .unwrap();
    visit.region.acknowledge(6);
    assert_eq!(visit.next(), Event::Acknowledged(chat));

    let minute = Duration::from_secs(60);
    let deadline = lock(&visit.client.state).process(None, clock::now());
    assert!(deadline.unwrap() <= clock::now() + minute);
    let answered = {
        let state = lock(&visit.client.state);
        super::super::lock_owed(&state.owed).expire(clock::now() + minute);
        state.has_name_requests()
    };
    assert!(!answered);
    assert_eq!(visit.next(), failed(request, NameError::Unavailable));
    late.respond(page(&row(avatar(1), "Ada", ""))).unwrap();
    visit.nothing_follows();
}

#[test]
fn a_panic_during_a_lookup_fails_the_request_and_not_the_session() {
    let visit = Visit::start();
    let worker = Worker::new();
    lock(&visit.client.state).inbox.names.worker = Some(worker.clone());
    let request = visit.ask(1);
    let shared = Arc::downgrade(&visit.client.state);
    look_up(&shared, &worker, |_, _| panic!("the test crashes a lookup"));
    assert_eq!(visit.next(), failed(request, NameError::Unavailable));
    let request = visit.ask(1);
    visit.region.open_names();
    let (asked, _) = visit.region.asked();
    asked.respond(page(&row(avatar(1), "Ada", ""))).unwrap();
    assert_eq!(visit.next(), chosen(request, "Ada"));
}

#[test]
fn debug_output_and_errors_hide_the_name() {
    let account_name = "Private Name".to_owned();
    for name in [
        DisplayName::Chosen(account_name.clone()),
        DisplayName::NotSet { account_name },
    ] {
        assert!(!format!("{name:?}").contains("Private"));
        assert_eq!(name.text(), "Private Name");
        let shown = |username: Option<&str>| {
            let display_name = name.clone();
            let username = username.map(Into::into);
            format!(
                "{:?}",
                AvatarName {
                    display_name,
                    username
                }
            )
        };
        assert!(!shown(Some("private.login")).contains("rivate"));
        assert_ne!(shown(Some("private.login")), shown(None));
    }
    let friend = crate::Friend {
        id: avatar(0xabcdef),
        account_name: Some("Private Name".into()),
        display_name: Some("Private Name".into()),
        online: true,
    };
    let shown = format!("{:?}", Event::FriendChanged(friend));
    assert!(!shown.contains("Private") && !shown.contains("abcdef"));
}
