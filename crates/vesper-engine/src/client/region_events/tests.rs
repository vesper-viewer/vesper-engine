// SPDX-License-Identifier: MPL-2.0
#[cfg(target_os = "linux")]
mod opensim;

use super::super::{
    Client, Conversation, Crash, Event, LoginError, SendError, State, lock,
    support::{AGENT, WAIT, activate, credentials, grant, logout_reply, receive_reliable, reply},
};
use super::Listener;
use crate::{
    CloseReason,
    events::{RegionEvent, Source, tests::region_sockets},
    inbox::field,
};
use std::{
    net::UdpSocket,
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use tiny_http::{Request, Response, Server};
use vesper_proto::Message;

pub(crate) const QUIET: Duration = Duration::from_millis(300);
pub(crate) const PROMPT: Duration = Duration::from_secs(1);

impl State {
    pub(super) fn record(&mut self, event: &RegionEvent<'_>) {
        assert!(self.crash != Some(Crash::Listener));
        let text = field(event.body, "text").and_then(|text| text.text());
        self.region_events
            .push((event.name.to_owned(), text.map(str::to_owned)));
    }
}

pub(crate) struct Region {
    pub socket: UdpSocket,
    pub http: Server,
}

impl Region {
    pub(crate) fn admit(client: &Client) -> Self {
        Self::admit_with(|url| _ = client.log_in(url, credentials()).unwrap())
    }

    pub(crate) fn admit_with(log_in: impl FnOnce(&str) + Send) -> Self {
        let (socket, http) = region_sockets();
        let port = socket.local_addr().unwrap().port();
        let login = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", login.server_addr());
        let seed = format!("http://127.0.0.1:{port}/seed");
        let answer = grant("127.0.0.1", port).replace(
            "</struct>",
            &format!("<member><name>seed_capability</name><value>{seed}</value></member></struct>"),
        );
        thread::scope(|threads| {
            threads.spawn(|| log_in(&url));
            let request = login.recv_timeout(WAIT).unwrap().unwrap();
            request.respond(Response::from_string(answer)).unwrap();
        });
        Self { socket, http }
    }

    pub(crate) fn enter(client: &Client, events: &Receiver<Event>) -> Self {
        let mut region = Self::admit(client);
        region.open_queue();
        region.socket = activate(region.socket, events);
        region
    }

    pub(crate) fn open_queue(&self) {
        let mut request = self.request();
        assert_eq!(request.url(), "/seed");
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).unwrap();
        assert!(body.contains("<string>EventQueueGet</string>"));
        let queue = format!("http://{}/queue", self.http.server_addr());
        request
            .respond(Response::from_string(format!(
                "<llsd><map><key>EventQueueGet</key><string>{queue}</string></map></llsd>"
            )))
            .unwrap();
    }

    fn request(&self) -> Request {
        self.http.recv_timeout(WAIT).unwrap().expect("a request")
    }

    pub(crate) fn poll(&self) -> Request {
        let request = self.request();
        assert_eq!(request.url(), "/queue");
        request
    }

    pub(crate) fn quiet(&self) {
        assert!(self.http.recv_timeout(QUIET).unwrap().is_none());
    }

    pub(crate) fn acknowledge(&self, sequence: u32) {
        let packet = receive_reliable(&self.socket);
        reply(
            &self.socket,
            sequence,
            Message::PacketAck(vec![packet.sequence]),
        );
    }

    pub(crate) fn finish_logout(&self, events: &Receiver<Event>) {
        assert_eq!(
            receive_reliable(&self.socket).message,
            Message::LogoutRequest { agent: AGENT }
        );
        logout_reply(&self.socket);
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed(CloseReason::LoggedOut)
        );
    }
}

fn batch(id: i32, text: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(format!(
        "<llsd><map><key>events</key><array><map><key>message</key><string>Test</string>\
         <key>body</key><map><key>text</key><string>{text}</string></map></map></array>\
         <key>id</key><integer>{id}</integer></map></llsd>"
    ))
}

pub(crate) fn listening() -> (Client, Receiver<Event>) {
    let (client, events) = Client::new();
    client.listen_for_region_events();
    (client, events)
}

fn heard(client: &Client) -> Vec<String> {
    let state = lock(&client.state);
    let texts = state.region_events.iter().map(|(_, text)| text.clone());
    texts.map(Option::unwrap).collect()
}

pub(crate) fn listener_is_gone(client: &Client) {
    let started = Instant::now();
    while std::sync::Arc::weak_count(&client.state) > 0 {
        assert!(
            started.elapsed() < PROMPT,
            "the listening thread still runs"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_client_that_does_not_ask_never_contacts_the_queue() {
    let (client, events) = Client::new();
    let mut region = Region::admit(&client);
    region.socket = activate(region.socket, &events);
    region.quiet();
    assert_eq!(std::sync::Arc::weak_count(&client.state), 0);
}

#[test]
fn listening_starts_with_the_login_and_logout_stops_it_at_once() {
    let (client, events) = listening();
    let mut region = Region::admit(&client);
    region.open_queue();
    region.poll().respond(batch(1, "before entry")).unwrap();
    let _held = region.poll();
    region.socket = activate(region.socket, &events);
    assert_eq!(heard(&client), ["before entry"]);
    let id = client.send(Conversation::Nearby, "pending").unwrap();
    client.log_out();
    listener_is_gone(&client);
    region.acknowledge(6);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Acknowledged(id));
    region.finish_logout(&events);
    region.quiet();
}

#[cfg(all(feature = "unattended-login", target_os = "linux"))]
#[test]
fn a_failed_entry_stops_listening_when_it_logs_out() {
    use crate::unattended::{Destination, Login, PasswordHash};
    let (client, events) = listening();
    let login = Login {
        first_name: "Ada".into(),
        last_name: "Resident".into(),
        password: PasswordHash::of("test-only"),
        version: [1, 0, 0, 0],
    };
    let region = Region::admit_with(|url| {
        _ = client
            .log_in_unattended(Destination::Local(url), &login)
            .unwrap();
    });
    region.open_queue();
    let _held = region.poll();
    lock(&client.state).process(None, crate::clock::now() + Duration::from_secs(61));
    assert!(client.entry_failed());
    listener_is_gone(&client);
    region.quiet();
    assert!(events.try_recv().is_err());
}

#[test]
fn a_close_and_a_dropped_client_stop_listening() {
    let (client, events) = listening();
    let region = Region::enter(&client, &events);
    let _held = region.poll();
    reply(&region.socket, 6, Message::CloseCircuit);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::ClosedBySimulator)
    );
    listener_is_gone(&client);

    let region = Region::enter(&client, &events);
    let _held = region.poll();
    let shared = std::sync::Arc::downgrade(&client.state);
    let watched = std::sync::Weak::weak_count(&shared);
    assert_eq!(watched, 2);
    drop(client);
    let started = Instant::now();
    while std::sync::Weak::weak_count(&shared) > 1 {
        assert!(started.elapsed() < PROMPT);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn after_a_refused_login_the_next_one_listens() {
    let (client, events) = listening();
    assert!(matches!(
        client.log_in("http://127.0.0.1:1/", credentials()),
        Err(LoginError::Request(_))
    ));
    let region = Region::enter(&client, &events);
    region.poll().respond(batch(1, "next")).unwrap();
    region.poll();
    assert_eq!(heard(&client), ["next"]);
}

#[test]
fn an_old_region_cannot_reach_the_next_session() {
    let (client, events) = listening();
    let old = Region::enter(&client, &events);
    let late = old.poll();
    client.log_out();
    old.finish_logout(&events);
    let new = Region::enter(&client, &events);
    _ = late.respond(batch(7, "old"));
    new.poll().respond(batch(7, "new")).unwrap();
    new.poll();
    old.quiet();
    assert_eq!(heard(&client), ["new"]);
}

#[test]
fn a_move_drops_the_answer_in_hand_and_listens_to_the_next_region() {
    let (client, events) = listening();
    let old = Region::enter(&client, &events);
    let in_hand = old.poll();
    let (socket, http) = region_sockets();
    let new = Region { socket, http };
    let origin = format!("http://{}", new.http.server_addr());
    let source = Source::new(&origin, &format!("{origin}/seed")).unwrap();
    {
        let mut state = lock(&client.state);
        in_hand.respond(batch(1, "old")).unwrap();
        thread::sleep(QUIET);
        let circuit = state.session.circuit().unwrap();
        let next = Listener::prepare()
            .unwrap()
            .start(&client.state, circuit, source);
        state.link.as_mut().unwrap().lines[0].listener = next;
    }
    new.open_queue();
    new.poll().respond(batch(1, "new")).unwrap();
    new.poll();
    old.quiet();
    assert_eq!(heard(&client), ["new"]);
    assert_eq!(std::sync::Arc::weak_count(&client.state), 1);
}

#[test]
fn a_queue_failure_leaves_chat_working() {
    let (client, events) = listening();
    let region = Region::enter(&client, &events);
    region.poll().respond(Response::empty(500)).unwrap();
    let id = client.send(Conversation::Nearby, "still here").unwrap();
    region.acknowledge(6);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Acknowledged(id));
    region.poll().respond(Response::empty(404)).unwrap();
    region.open_queue();
    region.poll().respond(batch(1, "again")).unwrap();
    region.poll();
    assert_eq!(heard(&client), ["again"]);
    client.log_out();
    region.finish_logout(&events);
}

#[test]
fn a_panic_on_the_listening_thread_settles_every_send_and_closes_once() {
    for crash in [Crash::Listener, Crash::ListenerUnlocked] {
        let (client, events) = listening();
        let region = Region::enter(&client, &events);
        let waiting = region.poll();
        let first = client.send(Conversation::Nearby, "one").unwrap();
        let second = client.send(Conversation::Nearby, "two").unwrap();
        lock(&client.state).crash = Some(crash);
        waiting.respond(batch(1, "crash")).unwrap();
        for expected in [
            Event::Unconfirmed(first),
            Event::Unconfirmed(second),
            Event::Closed(CloseReason::TimedOut),
        ] {
            assert_eq!(events.recv_timeout(PROMPT).unwrap(), expected, "{crash:?}");
        }
        listener_is_gone(&client);
        assert_eq!(
            client.send(Conversation::Nearby, "late"),
            Err(SendError::NotActive)
        );
        assert_eq!(events.recv_timeout(QUIET), Err(RecvTimeoutError::Timeout));
        region.quiet();
    }
}

#[test]
fn a_panic_on_the_listening_thread_stops_an_idle_network_thread() {
    let (client, events) = listening();
    let region = Region::enter(&client, &events);
    let waiting = region.poll();
    thread::sleep(QUIET);
    lock(&client.state).crash = Some(Crash::ListenerUnlocked);
    waiting.respond(batch(1, "crash")).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed(CloseReason::TimedOut)
    );
    drop(client);
    assert_eq!(
        events.recv_timeout(PROMPT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_crash_on_the_network_thread_stops_listening() {
    for crash in [Crash::Unlocked, Crash::BeforeFlush] {
        let (client, events) = listening();
        let region = Region::enter(&client, &events);
        let _held = region.poll();
        lock(&client.state).crash = Some(crash);
        reply(&region.socket, 6, Message::PacketAck(vec![]));
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed(CloseReason::TimedOut)
        );
        listener_is_gone(&client);
        region.quiet();
    }
}
