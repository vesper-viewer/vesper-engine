// SPDX-License-Identifier: MPL-2.0
use super::super::{
    Client, Conversation, Crash, Event, LoginError, SendError, SendKind, State, lock,
    support::{
        AGENT, WAIT, activate, credentials, enter_opensim, enter_opensim_with, grant, logout_reply,
        receive_reliable, region_password, reply,
    },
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

const QUIET: Duration = Duration::from_millis(300);
const PROMPT: Duration = Duration::from_secs(1);

impl State {
    pub(super) fn region_event(&mut self, event: &RegionEvent<'_>) {
        assert!(self.crash != Some(Crash::Listener));
        let text = field(event.body, "text").and_then(|text| text.text());
        self.region_events
            .push((event.name.to_owned(), text.map(str::to_owned)));
    }
}

struct Region {
    socket: UdpSocket,
    http: Server,
}

impl Region {
    fn admit(client: &Client) -> Self {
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
            let attempt = threads.spawn(|| client.log_in(&url, credentials()));
            let request = login.recv_timeout(WAIT).unwrap().unwrap();
            request.respond(Response::from_string(answer)).unwrap();
            attempt.join().unwrap().unwrap();
        });
        Self { socket, http }
    }

    fn enter(client: &Client, events: &Receiver<Event>) -> Self {
        let mut region = Self::admit(client);
        region.open_queue();
        region.socket = activate(region.socket, events);
        region
    }

    fn open_queue(&self) {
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

    fn poll(&self) -> Request {
        let request = self.request();
        assert_eq!(request.url(), "/queue");
        request
    }

    fn quiet(&self) {
        assert!(self.http.recv_timeout(QUIET).unwrap().is_none());
    }

    fn acknowledge(&self, sequence: u32) {
        let packet = receive_reliable(&self.socket);
        reply(
            &self.socket,
            sequence,
            Message::PacketAck(vec![packet.sequence]),
        );
    }

    fn finish_logout(&self, events: &Receiver<Event>) {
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

fn listening() -> (Client, Receiver<Event>) {
    let (client, events) = Client::new();
    client.listen_for_region_events();
    (client, events)
}

fn heard(client: &Client) -> Vec<String> {
    let state = lock(&client.state);
    let texts = state.region_events.iter().map(|(_, text)| text.clone());
    texts.map(Option::unwrap).collect()
}

fn listener_is_gone(client: &Client) {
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
fn a_refused_login_leaves_no_thread_and_the_next_one_listens() {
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
        let next = Listener::prepare().unwrap().start(&client.state, source);
        state.link.as_mut().unwrap().listener = next;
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

fn processor_time() -> Duration {
    let used = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    used.try_into().unwrap()
}

fn resident_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with("VmRSS"))
        .unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn ask_for_the_parcel(client: &Client) -> Instant {
    const PARCEL_PROPERTIES_REQUEST: u32 = 0xff0b;
    let mut state = lock(&client.state);
    let agent = state.link.as_ref().unwrap().agent;
    let mut payload = [agent.agent_id, agent.session_id].concat();
    payload.extend(1_i32.to_le_bytes());
    for edge in [0_f32, 0., 4., 4.] {
        payload.extend(edge.to_le_bytes());
    }
    payload.push(0);
    let request = Message::Unknown {
        id: PARCEL_PROPERTIES_REQUEST,
        payload,
    };
    state.send(request, SendKind::Silent).unwrap();
    state.flush_and_wake();
    Instant::now()
}

#[test]
#[ignore = "scripts/test-chat supplies the isolated region and disposable accounts"]
fn hold_in_region() {
    let password = region_password();
    let seconds = |name| std::env::var(name).map_or(0, |value| value.parse().unwrap());
    let hold = Duration::from_secs(seconds("VESPER_HOLD"));
    let listens = std::env::var_os("VESPER_DEAF").is_none();
    let (ada, ada_events) = Client::new();
    if listens {
        ada.listen_for_region_events();
    }
    let ada_id = enter_opensim_with(&ada, &ada_events, "Ada", &password).unwrap();
    let (ben, ben_events, ben_id) = enter_opensim("Ben", &password).unwrap();
    let exchange = |line: &str| {
        for (from, to, events, speaker) in [
            (&ada, ben_id, &ben_events, ada_id),
            (&ben, ada_id, &ada_events, ben_id),
        ] {
            from.send(Conversation::Im(to), line).unwrap();
            loop {
                let event = events.recv_timeout(WAIT).unwrap();
                assert!(!matches!(event, Event::Closed(_) | Event::Unconfirmed(_)));
                if matches!(event, Event::Message { from, text, .. } if from.id == speaker && text == line)
                {
                    break;
                }
            }
        }
    };
    exchange("before the wait");
    let names = || -> Vec<String> {
        let state = lock(&ada.state);
        state
            .region_events
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    };
    let entered = Instant::now();
    while listens && names().is_empty() {
        assert!(entered.elapsed() < WAIT, "no event arrived");
        thread::sleep(Duration::from_millis(1));
    }
    println!("Region events after {:?}: {:?}", entered.elapsed(), names());

    let (started, used, memory) = (Instant::now(), processor_time(), resident_kib());
    thread::sleep(hold);
    let used = processor_time() - used;
    let held = started.elapsed();
    if !hold.is_zero() {
        let share = used.as_secs_f64() / held.as_secs_f64() * 100.0;
        println!(
            "Held for {held:?} with listening {listens}. Two clients used {used:?}, {share:.4}% of \
             one core. Memory went from {memory} KiB to {} KiB",
            resident_kib()
        );
        assert!(share <= 1.0);
    }
    assert_eq!(std::sync::Arc::weak_count(&ada.state), usize::from(listens));
    if listens {
        let before = names().len();
        let asked = ask_for_the_parcel(&ada);
        while names().len() == before {
            assert!(asked.elapsed() < WAIT, "the queue went quiet");
            thread::sleep(Duration::from_millis(1));
        }
        println!(
            "{:?} arrived {:?} after the request",
            names().last(),
            asked.elapsed()
        );
    }
    exchange("after the wait");
    for (client, events) in [(ada, ada_events), (ben, ben_events)] {
        client.log_out();
        listener_is_gone(&client);
        let closed = events
            .iter()
            .find(|event| matches!(event, Event::Closed(_)));
        println!("{closed:?}");
        let reasons = [CloseReason::LoggedOut, CloseReason::LogoutUnconfirmed];
        assert!(reasons.map(Event::Closed).contains(&closed.unwrap()));
    }
}
