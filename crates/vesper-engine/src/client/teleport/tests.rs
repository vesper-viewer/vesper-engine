// SPDX-License-Identifier: MPL-2.0

#[cfg(feature = "conferences")]
mod conferences;
#[cfg(feature = "display-names")]
mod names;
#[cfg(feature = "nearby-avatars")]
mod nearby;
#[cfg(feature = "display-names")]
pub(crate) mod opensim;
#[cfg(feature = "outfit")]
mod outfit;
#[cfg(feature = "sitting")]
mod sitting;
mod visits;

use super::super::{
    Client, Conversation, Crash, Event, ProfileError, SendError, lock,
    region_events::tests::{PROMPT, QUIET, Region, listener_is_gone, listening},
    support::{AGENT, WAIT, activate, admit, credentials, grant, greet, receive_reliable, reply},
};
use super::{BASE64_STANDARD, TeleportError, TeleportFailure};
use crate::{CloseReason, SendId, clock, events::tests::region_sockets, inbox::Inbox};
use base64::Engine as _;
use std::{
    net::UdpSocket,
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};
use tiny_http::{Response, Server};
use uuid::Uuid;
use vesper_proto::{MapBlock, Message, Packet, Session, SessionPass};

const HANDLE: u64 = (1001 * 256) << 32 | (1000 * 256);
const LONG_AFTER: Duration = Duration::from_secs(26);

/// She is in Harbor. Mesa has its own port and its own web server, as on another machine.
struct Trip {
    client: Client,
    events: Receiver<Event>,
    harbor: Region,
    mesa: Region,
    sequence: u32,
}

impl Trip {
    fn start() -> Self {
        let (client, events) = listening();
        let harbor = Region::enter(&client, &events);
        let (socket, http) = region_sockets();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        Self {
            client,
            events,
            harbor,
            mesa: Region { socket, http },
            sequence: 6,
        }
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(WAIT).unwrap()
    }

    fn harbor_says(&mut self, message: Message) {
        self.sequence += 1;
        reply(&self.harbor.socket, self.sequence, message);
    }

    /// Reads one message in Harbor and confirms it.
    fn harbor_hears(&mut self) -> Message {
        let packet = receive_reliable(&self.harbor.socket);
        self.harbor_says(Message::PacketAck(vec![packet.sequence]));
        packet.message
    }

    /// Leaves one message waiting, then asks. Harbor has the request afterwards.
    fn ask(&mut self) -> (SendId, SendId) {
        let waiting = self.client.send(Conversation::Nearby, "waiting").unwrap();
        receive_reliable(&self.harbor.socket);
        let request = self.client.teleport("mesa").unwrap();
        assert_eq!(
            self.harbor_hears(),
            Message::MapNameRequest {
                agent: AGENT,
                name: "mesa".into()
            }
        );
        self.map(13);
        let asked = self.harbor_hears();
        assert!(
            matches!(asked, Message::TeleportLocationRequest { region_handle, .. } if region_handle == HANDLE)
        );
        (waiting, request)
    }

    fn map(&mut self, access: u8) {
        self.harbor_says(map(access));
    }

    fn finish(&self) -> Finish {
        Finish::to(&self.mesa.socket, &self.mesa.http, "seed")
    }

    fn agree(&self) {
        self.agree_with(&self.finish());
    }

    fn agree_with(&self, finish: &Finish) {
        self.harbor
            .poll()
            .respond(queued(1, "TeleportFinish", &finish.info()))
            .unwrap();
    }

    fn arrive(&mut self) {
        self.agree();
        let socket = self.mesa.socket.try_clone().unwrap();
        self.mesa.socket = admit(socket, "Mesa");
    }

    fn still_in(&mut self, name: &str) {
        let id = self.client.send(Conversation::Nearby, "after").unwrap();
        let region = if name == "Mesa" {
            &self.mesa.socket
        } else {
            &self.harbor.socket
        };
        loop {
            let packet = receive_reliable(region);
            reply(region, 90, Message::PacketAck(vec![packet.sequence]));
            match packet.message {
                Message::ChatFromViewer { message, .. } if message == "after" => break,
                Message::ChatFromViewer { message, .. } => assert_eq!(message, "waiting"),
                Message::TeleportCancel(_) => {}
                other => panic!("{other:?}"),
            }
        }
        while self.next() != Event::Acknowledged(id) {}
    }

    fn later(&self, time: Duration) {
        let mut state = lock(&self.client.state);
        state.process(None, clock::now() + time);
    }
}

struct Finish {
    agent: String,
    handle: u64,
    address: [u8; 4],
    port: u16,
    seed: String,
}

impl Finish {
    fn to(socket: &UdpSocket, http: &Server, seed: &str) -> Self {
        Self {
            agent: Uuid::from_bytes(AGENT.agent_id).to_string(),
            handle: HANDLE,
            address: [127, 0, 0, 1],
            port: socket.local_addr().unwrap().port(),
            seed: format!("http://{}/{seed}", http.server_addr()),
        }
    }

    fn info(&self) -> String {
        let binary = |bytes: &[u8]| BASE64_STANDARD.encode(bytes);
        format!(
            "<key>AgentID</key><uuid>{}</uuid><key>LocationID</key><integer>4</integer>\
             <key>RegionHandle</key><binary>{}</binary>\
             <key>SeedCapability</key><string>{}</string>\
             <key>SimAccess</key><integer>13</integer><key>SimIP</key><binary>{}</binary>\
             <key>SimPort</key><integer>{}</integer>\
             <key>TeleportFlags</key><binary>AAAQAA==</binary>",
            self.agent,
            binary(&self.handle.to_be_bytes()),
            self.seed,
            binary(&self.address),
            self.port
        )
    }
}

fn map(access: u8) -> Message {
    map_of("Mesa", access)
}

fn map_of(name: &str, access: u8) -> Message {
    let block = |x, y, name: &str, access| MapBlock {
        x,
        y,
        name: name.into(),
        access,
        region_flags: 0,
        water_height: 20,
        agents: 0,
        image_id: [0; 16],
    };
    Message::MapBlockReply {
        agent_id: AGENT.agent_id,
        flags: 0,
        regions: vec![block(1001, 1000, name, access), block(0, 0, name, 255)],
    }
}

/// Takes a client from one region to a new one. `held` is the first region's waiting queue
/// request.
#[cfg(all(feature = "unattended-login", target_os = "linux"))]
pub(crate) fn travel(
    client: &Client,
    events: &Receiver<Event>,
    region: &UdpSocket,
    held: tiny_http::Request,
    seed: &str,
) -> (UdpSocket, Server) {
    let (socket, http) = region_sockets();
    let request = client.teleport("Mesa").unwrap();
    receive_reliable(region);
    reply(region, 50, map(13));
    while !matches!(
        receive_reliable(region).message,
        Message::TeleportLocationRequest { .. }
    ) {}
    let info = Finish::to(&socket, &http, seed).info();
    held.respond(queued(2, "TeleportFinish", &info)).unwrap();
    let socket = admit(socket, "Mesa");
    assert_eq!(events.recv_timeout(WAIT).unwrap(), arrived(request, "Mesa"));
    let asked = http.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(asked.url(), format!("/{seed}"));
    (socket, http)
}

fn queued(id: i32, name: &str, info: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(format!(
        "<llsd><map><key>events</key><array><map><key>message</key><string>{name}</string>\
         <key>body</key><map><key>Info</key><array><map>{info}</map></array></map></map></array>\
         <key>id</key><integer>{id}</integer></map></llsd>"
    ))
}

fn failed(request: SendId, failure: TeleportFailure) -> Event {
    Event::Teleported {
        request,
        result: Err(failure),
    }
}

fn arrived(request: SendId, region: &str) -> Event {
    Event::Teleported {
        request,
        result: Ok(region.into()),
    }
}

#[test]
fn she_arrives_and_everything_follows_her() {
    let mut trip = Trip::start();
    let (waiting, request) = trip.ask();
    let profile = trip.client.request_profile(Uuid::from_u128(5)).unwrap();
    trip.harbor_hears();
    trip.arrive();
    assert_eq!(trip.next(), Event::Unconfirmed(waiting));
    assert_eq!(
        trip.next(),
        Event::Profile {
            request: profile,
            avatar: Uuid::from_u128(5),
            result: Err(ProfileError::Unavailable)
        }
    );
    assert_eq!(trip.next(), arrived(request, "Mesa"));

    trip.mesa.open_queue();
    let held = trip.mesa.poll();
    {
        let state = lock(&trip.client.state);
        assert_eq!(state.link.as_ref().unwrap().lines.len(), 1);
        let seed = format!("http://{}/seed", trip.mesa.http.server_addr());
        assert_eq!(state.inbox.seed, Some(seed));
    }
    trip.harbor_says(Message::CloseCircuit);
    trip.still_in("Mesa");
    assert_eq!(
        trip.events.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout)
    );
    drop(held);
    trip.client.log_out();
    listener_is_gone(&trip.client);
}

#[test]
fn an_event_from_the_region_she_left_is_ignored() {
    let mut trip = Trip::start();
    trip.ask();
    trip.agree();
    let late = trip.harbor.poll();
    let socket = trip.mesa.socket.try_clone().unwrap();
    trip.mesa.socket = admit(socket, "Mesa");
    while !matches!(trip.next(), Event::Teleported { .. }) {}
    let request = trip.client.teleport("Harbor").unwrap();
    let mesa = &trip.mesa.socket;
    while !matches!(
        receive_reliable(mesa).message,
        Message::MapNameRequest { .. }
    ) {}
    reply(mesa, 60, map_of("Harbor", 13));
    while !matches!(
        receive_reliable(mesa).message,
        Message::TeleportLocationRequest { .. }
    ) {}
    _ = late.respond(queued(2, "TeleportFailed", &refused_info("late")));
    trip.harbor.quiet();
    let ended =
        |event: &Event| matches!(event, Event::Teleported { request: r, .. } if *r == request);
    assert!(!trip.events.try_iter().any(|event| ended(&event)));

    reply(
        mesa,
        61,
        Message::TeleportFailed {
            agent_id: AGENT.agent_id,
            reason: "Region full".into(),
        },
    );
    let refused = failed(request, TeleportFailure::Refused("Region full".into()));
    while trip.next() != refused {}
}

#[test]
fn only_the_old_region_can_refuse_a_move() {
    let mut trip = Trip::start();
    let (_, request) = trip.ask();
    trip.agree();
    trip.mesa.open_queue();
    let refusal = queued(1, "TeleportFailed", &refused_info("not yours to refuse"));
    trip.mesa.poll().respond(refusal).unwrap();
    trip.mesa.poll();
    let socket = trip.mesa.socket.try_clone().unwrap();
    trip.mesa.socket = admit(socket, "Mesa");
    while trip.next() != arrived(request, "Mesa") {}
    trip.still_in("Mesa");
}

/// The listening thread can be the first to notice that a move ran out of time.
#[test]
fn a_close_on_the_listening_thread_ends_the_network_thread() {
    let mut trip = Trip::start();
    let (waiting, request) = trip.ask();
    trip.agree();
    let open = receive_reliable(&trip.mesa.socket);
    reply(
        &trip.mesa.socket,
        1,
        Message::PacketAck(vec![open.sequence]),
    );
    receive_reliable(&trip.mesa.socket);
    let _held = trip.harbor.poll();
    {
        let mut state = lock(&trip.client.state);
        state.session.tick(clock::now() + LONG_AFTER * 2);
        state.flush_and_wake();
    }
    assert_eq!(trip.next(), Event::Unconfirmed(waiting));
    assert_eq!(trip.next(), failed(request, TeleportFailure::Closed));
    assert_eq!(trip.next(), Event::Closed(CloseReason::TimedOut));
    thread::sleep(PROMPT);
    assert_eq!(Arc::strong_count(&trip.client.state), 1);
}

fn refused_info(reason: &str) -> String {
    format!(
        "<key>AgentID</key><uuid>{}</uuid><key>Reason</key><string>{reason}</string>",
        Uuid::from_bytes(AGENT.agent_id)
    )
}

#[test]
fn a_refusal_from_either_channel_leaves_her_where_she_was() {
    for through_queue in [false, true] {
        let mut trip = Trip::start();
        let (_, request) = trip.ask();
        if through_queue {
            let refusal = queued(1, "TeleportFailed", &refused_info("Region full"));
            trip.harbor.poll().respond(refusal).unwrap();
        } else {
            trip.harbor_says(Message::TeleportFailed {
                agent_id: AGENT.agent_id,
                reason: "Region full".into(),
            });
        }
        let refused = TeleportFailure::Refused("Region full".into());
        assert_eq!(trip.next(), failed(request, refused));
        trip.still_in("Harbor");
        assert!(trip.client.teleport("Mesa").is_ok());
    }
}

#[test]
fn an_offline_or_unknown_region_leaves_her_where_she_was() {
    let mut trip = Trip::start();
    let request = trip.client.teleport("Mesa").unwrap();
    trip.harbor_hears();
    trip.map(254);
    assert_eq!(trip.next(), failed(request, TeleportFailure::Offline));

    let request = trip.client.teleport("Mesa").unwrap();
    trip.harbor_hears();
    trip.map(255);
    assert_eq!(trip.next(), failed(request, TeleportFailure::UnknownRegion));
    trip.still_in("Harbor");
}

#[test]
fn no_answer_leaves_her_where_she_was_and_a_late_one_is_ignored() {
    let mut trip = Trip::start();
    let (_, request) = trip.ask();
    trip.later(LONG_AFTER);
    assert_eq!(trip.next(), failed(request, TeleportFailure::NoAnswer));
    trip.agree();
    trip.harbor.poll();
    assert_eq!(
        lock(&trip.client.state).link.as_ref().unwrap().lines.len(),
        1
    );
}

#[test]
fn a_move_that_breaks_halfway_closes_once() {
    let mut trip = Trip::start();
    let (waiting, request) = trip.ask();
    trip.agree();
    receive_reliable(&trip.mesa.socket);
    trip.harbor_says(Message::CloseCircuit);
    assert_eq!(trip.next(), Event::Unconfirmed(waiting));
    trip.later(LONG_AFTER + Duration::from_secs(5));
    assert_eq!(trip.next(), failed(request, TeleportFailure::Closed));
    assert!(matches!(trip.next(), Event::Closed(_)));
    listener_is_gone(&trip.client);
    assert_eq!(
        trip.events.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout)
    );
    assert_eq!(
        trip.client.send(Conversation::Nearby, "gone"),
        Err(SendError::NotActive)
    );
}

#[test]
fn sending_waits_for_the_result_while_she_is_between_regions() {
    let mut trip = Trip::start();
    trip.ask();
    trip.agree();
    receive_reliable(&trip.mesa.socket);
    assert_eq!(
        trip.client.send(Conversation::Nearby, "between"),
        Err(SendError::NotActive)
    );
    assert_eq!(trip.client.teleport("Mesa"), Err(TeleportError::Busy));
}

#[test]
fn a_destination_off_this_machine_or_unreadable_is_refused() {
    let elsewhere: [(_, Option<&str>); _] = [
        ([93, 184, 216, 34], None),
        ([127, 0, 0, 1], Some("https://example.com/seed")),
        ([127, 0, 0, 1], Some("http://127.0.0.1/seed")),
        (
            [127, 0, 0, 1],
            Some("https://simhost-1.agni.secondlife.io:12043/cap/1"),
        ),
        ([127, 0, 0, 1], Some("seed")),
        ([127, 0, 0, 1], Some("ftp://127.0.0.1:13001/seed")),
    ];
    for (address, seed) in elsewhere {
        let mut trip = Trip::start();
        let (_, request) = trip.ask();
        let good = trip.finish();
        trip.agree_with(&Finish {
            address,
            seed: seed.map_or(good.seed.clone(), str::to_owned),
            ..good
        });
        let unreachable = failed(request, TeleportFailure::Unreachable);
        assert_eq!(trip.next(), unreachable, "{address:?} {seed:?}");
        trip.still_in("Harbor");
    }
}

#[test]
fn a_malformed_answer_does_not_stop_the_next_one() {
    let mut trip = Trip::start();
    let (_, request) = trip.ask();
    let good = trip.finish().info();
    for (id, bad) in [
        String::new(),
        good.replace("<key>SimIP</key><binary>fwAAAQ==</binary>", ""),
        good.replace("fwAAAQ==", "fwAAAQAA"),
        good.replace("<uuid>", "<string>"),
        good.replace("<integer>13</integer>", "<integer>"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = i32::try_from(id).unwrap() + 10;
        trip.harbor
            .poll()
            .respond(queued(id, "TeleportFinish", &bad))
            .unwrap();
        thread::sleep(Duration::from_millis(5));
    }
    trip.arrive();
    while trip.next() != arrived(request, "Mesa") {}
}

#[test]
fn a_stray_packet_on_a_reused_port_does_not_take_the_place_of_her_arrival() {
    let mut trip = Trip::start();
    let (_, request) = trip.ask();
    let stray = UdpSocket::bind("127.0.0.1:0").unwrap();
    stray
        .connect(trip.mesa.socket.local_addr().unwrap())
        .unwrap();
    let mut opening = Packet::new(
        1,
        Message::UseCircuitCode {
            agent: AGENT,
            circuit_code: 1,
        },
    );
    opening.resent = true;
    for packet in [Packet::new(3, Message::PacketAck(vec![1])), opening] {
        stray.send(&packet.encode().unwrap()).unwrap();
    }
    trip.arrive();
    while trip.next() != arrived(request, "Mesa") {}
}

#[test]
fn teleporting_needs_a_region_a_listener_and_a_name() {
    let (client, events) = Client::new();
    assert_eq!(client.teleport("Mesa"), Err(TeleportError::NotActive));
    let login = Server::http("127.0.0.1:0").unwrap();
    let region = UdpSocket::bind("127.0.0.1:0").unwrap();
    region.set_read_timeout(Some(WAIT)).unwrap();
    let url = format!("http://{}/", login.server_addr());
    let answer = grant("127.0.0.1", region.local_addr().unwrap().port());
    thread::scope(|threads| {
        threads.spawn(|| client.log_in(&url, credentials()).unwrap());
        let request = login.recv_timeout(WAIT).unwrap().unwrap();
        request.respond(Response::from_string(answer)).unwrap();
    });
    let _region = activate(region, &events);
    assert_eq!(client.teleport("Mesa"), Err(TeleportError::NotListening));

    let trip = Trip::start();
    for bad in ["", "nul\0", &"x".repeat(255)] {
        assert_eq!(trip.client.teleport(bad), Err(TeleportError::InvalidName));
    }
    let request = trip.client.teleport("HARBOR").unwrap();
    assert_eq!(trip.next(), arrived(request, "Harbor"));
}

#[test]
fn a_crash_during_a_move_gives_every_result_then_closes_once() {
    for halfway in [false, true] {
        for crash in [Crash::Unlocked, Crash::BeforeFlush] {
            let mut trip = Trip::start();
            let (waiting, request) = trip.ask();
            if halfway {
                trip.agree();
                receive_reliable(&trip.mesa.socket);
            }
            lock(&trip.client.state).crash = Some(crash);
            trip.harbor_says(Message::PacketAck(vec![]));
            for expected in [
                Event::Unconfirmed(waiting),
                failed(request, TeleportFailure::Closed),
                Event::Closed(CloseReason::TimedOut),
            ] {
                assert_eq!(trip.next(), expected);
            }
            listener_is_gone(&trip.client);
            assert_eq!(
                trip.events.recv_timeout(QUIET),
                Err(RecvTimeoutError::Timeout)
            );
        }
    }
}

#[test]
fn a_logout_during_a_move_ends_it_first() {
    let mut trip = Trip::start();
    let (_, request) = trip.ask();
    trip.agree();
    receive_reliable(&trip.mesa.socket);
    trip.client.log_out();
    assert_eq!(
        trip.events.recv_timeout(PROMPT).unwrap(),
        failed(request, TeleportFailure::Closed)
    );
    listener_is_gone(&trip.client);
    trip.later(Duration::from_secs(5));
    trip.later(Duration::from_secs(11));
    let events: Vec<_> = trip.events.try_iter().collect();
    assert_eq!(
        events.last(),
        Some(&Event::Closed(CloseReason::LogoutUnconfirmed))
    );
}

#[test]
fn a_delayed_update_from_the_old_region_does_not_undo_a_newer_one() {
    let mut session = Session::new();
    let mut circuit = || {
        let pass = SessionPass {
            agent: AGENT,
            circuit_code: 1,
        };
        session.start_login().unwrap();
        session.login_succeeded(pass, Duration::ZERO).unwrap();
        let circuit = session.circuit().unwrap();
        let close = Packet::new(1, Message::CloseCircuit).encode().unwrap();
        session.receive(circuit, &close, Duration::ZERO).unwrap();
        circuit
    };
    let (old, new) = (circuit(), circuit());
    let friend = Uuid::from_u128(3);
    let roster = format!(
        "<value><array><data><value><struct><member><name>buddy_id</name><value>{friend}</value>\
         </member></struct></value></data></array></value>"
    );
    let roster = roxmltree::Document::parse(&roster).unwrap();
    let (updates, _changes) = std::sync::mpsc::channel();
    let mut inbox = Inbox::new(Uuid::nil(), Some(roster.root_element()), None);
    let online = |inbox: &mut Inbox, circuit, position, online| {
        inbox.presence(
            vec![friend.into_bytes()],
            (circuit, position),
            online,
            &updates,
        );
        inbox.snapshot().unwrap()[0].online
    };
    assert!(!online(&mut inbox, old, 10, false));
    assert!(online(&mut inbox, new, 2, true));
    assert!(online(&mut inbox, old, 11, false));
    inbox.keep_circuit(old);
    assert!(online(&mut inbox, old, 9, false));
    assert!(!online(&mut inbox, old, 12, false));
}
