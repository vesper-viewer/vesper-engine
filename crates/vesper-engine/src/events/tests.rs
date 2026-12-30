// SPDX-License-Identifier: MPL-2.0
use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    sync::{
        Arc, Mutex,
        mpsc::{Sender, channel},
    },
    thread::{self, JoinHandle},
};
use tiny_http::{Header, Request, Response, Server};

const WAIT: Duration = Duration::from_secs(5);
const PROMPT: Duration = Duration::from_secs(1);

type Heard = Arc<Mutex<Vec<(String, String)>>>;

pub(crate) fn region_sockets() -> (UdpSocket, Server) {
    let paired = || {
        let http = Server::http("127.0.0.1:0").unwrap();
        let socket = UdpSocket::bind(http.server_addr().to_ip()?).ok()?;
        socket.set_read_timeout(Some(WAIT)).unwrap();
        Some((socket, http))
    };
    std::iter::repeat_with(paired).flatten().next().unwrap()
}

struct Listening {
    server: Server,
    heard: Heard,
    agent: Agent,
    line: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Listening {
    fn start() -> Self {
        let server = Server::http("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.server_addr());
        let source = Source::new(&origin, &format!("{origin}/seed")).unwrap();
        let agent = crate::login::agent("http").unwrap();
        let (line, stopped) = channel();
        let heard = Heard::default();
        let thread = thread::spawn({
            let (agent, heard) = (agent.clone(), heard.clone());
            move || {
                listen(&agent, &source, &stopped, |batch| {
                    for RegionEvent { name, body } in batch {
                        let text = field(*body, "text").and_then(|text| text.text());
                        let text = text.unwrap_or_default().to_owned();
                        heard.lock().unwrap().push(((*name).to_owned(), text));
                    }
                });
            }
        });
        Self {
            server,
            heard,
            agent,
            line: Some(line),
            thread: Some(thread),
        }
    }

    fn opened() -> Self {
        let listening = Self::start();
        listening.open("/queue");
        listening
    }

    fn open(&self, path: &str) {
        let request = self.request("/seed");
        let origin = self.server.server_addr();
        let grant = format!(
            "<llsd><map><key>EventQueueGet</key><string>http://{origin}{path}</string></map></llsd>"
        );
        request.respond(Response::from_string(grant)).unwrap();
    }

    fn request(&self, path: &str) -> Request {
        let request = self.server.recv_timeout(WAIT * 2).unwrap();
        let request = request.expect("a request");
        assert_eq!(request.url(), path);
        request
    }

    fn acks(&self, ack: i32) -> Request {
        let mut request = self.request("/queue");
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).unwrap();
        assert_eq!(
            body,
            format!(
                "<llsd><map><key>ack</key><integer>{ack}</integer>\
                 <key>done</key><boolean>false</boolean></map></llsd>"
            )
        );
        request
    }

    fn heard(&self) -> Vec<String> {
        let heard = self.heard.lock().unwrap();
        heard.iter().map(|(_, text)| text.clone()).collect()
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.agent.clone().shutdown();
        self.line = None;
        let stopping = Instant::now();
        let ended = self.thread.take().unwrap().join();
        if !thread::panicking() {
            ended.unwrap();
            assert!(stopping.elapsed() < PROMPT);
        }
    }
}

fn answer(id: &str, events: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(format!(
        "<llsd><map><key>events</key><array>{events}</array><key>id</key>{id}</map></llsd>"
    ))
}

fn batch(id: i32, texts: &[&str]) -> Response<std::io::Cursor<Vec<u8>>> {
    let events: String = texts.iter().map(|text| said(text)).collect();
    answer(&format!("<integer>{id}</integer>"), &events)
}

fn said(text: &str) -> String {
    format!(
        "<map><key>body</key><map><key>text</key><string>{text}</string></map>\
         <key>message</key><string>Test</string></map>"
    )
}

#[test]
fn events_arrive_in_order_and_each_batch_is_acknowledged() {
    let region = Listening::opened();
    region.acks(0).respond(batch(-5, &["one", "two"])).unwrap();
    region.acks(-5).respond(batch(3, &["three"])).unwrap();
    region
        .acks(3)
        .respond(answer("<integer />", &said("four")))
        .unwrap();
    region.acks(0).respond(batch(1, &["five"])).unwrap();
    region.acks(1);
    assert_eq!(region.heard(), ["one", "two", "three", "four", "five"]);
    let heard = region.heard.lock().unwrap();
    assert!(heard.iter().all(|(name, _)| name == "Test"));
}

#[test]
fn a_repeated_batch_is_delivered_once_and_a_restarted_count_is_not_a_repeat() {
    let region = Listening::opened();
    region.acks(0).respond(batch(9, &["nine"])).unwrap();
    region.acks(9).respond(batch(9, &["nine"])).unwrap();
    region.acks(9).respond(batch(1, &["restarted"])).unwrap();
    region.acks(1);
    assert_eq!(region.heard(), ["nine", "restarted"]);
}

#[test]
fn an_unreadable_answer_is_not_acknowledged() {
    for body in [
        String::new(),
        "not XML".into(),
        "<html/>".into(),
        "<llsd><map><key>id</key><integer>8</integer></map></llsd>".into(),
        format!("<llsd><map><key>events</key><array>{}</array></map></llsd>", said("no ID")),
        "<llsd><map><key>events</key><array/><key>id</key><integer>99999999999</integer></map></llsd>".into(),
        "<llsd><map><key>events</key><array/><key>id</key><string>8</string></map></llsd>".into(),
        format!("<llsd>{}", "<array>".repeat(100_000)),
    ] {
        let region = Listening::opened();
        region.acks(0).respond(batch(7, &["before"])).unwrap();
        region.acks(7).respond(Response::from_string(body)).unwrap();
        region.acks(7).respond(batch(8, &["after"])).unwrap();
        region.acks(8);
        assert_eq!(region.heard(), ["before", "after"]);
    }
}

#[test]
fn a_bad_event_does_not_hide_the_others() {
    let region = Listening::opened();
    let bad = "<string>stray</string><map/>\
        <map><key>message</key><string>No body</string></map>\
        <map><key>body</key><map/></map>\
        <map><key>message</key><map/><key>body</key><map/></map>";
    let events = format!("{}{bad}{}", said("first"), said("last"));
    region
        .acks(0)
        .respond(answer("<integer>4</integer>", &events))
        .unwrap();
    region
        .acks(4)
        .respond(answer("<integer>5</integer>", bad))
        .unwrap();
    region.acks(5);
    assert_eq!(region.heard(), ["first", "last"]);
}

#[test]
fn text_that_is_not_utf8_does_not_block_the_queue() {
    let region = Listening::opened();
    let mut body = Vec::new();
    let whole = batch(2, &["caf#"]);
    whole.into_reader().read_to_end(&mut body).unwrap();
    let at = body.iter().position(|byte| *byte == b'#').unwrap();
    body[at] = 0xe9;
    region.acks(0).respond(Response::from_data(body)).unwrap();
    region.acks(2);
    assert_eq!(region.heard(), ["caf\u{fffd}"]);
}

#[test]
fn an_oversized_answer_is_dropped() {
    let region = Listening::opened();
    let long = "x".repeat(MAX_ANSWER as usize);
    region.acks(0).respond(batch(1, &[&long])).unwrap();
    let nearly = "y".repeat(MAX_ANSWER as usize - 1024);
    region.acks(0).respond(batch(2, &[&nearly])).unwrap();
    region.acks(2);
    assert_eq!(region.heard(), [nearly]);
}

#[test]
fn an_empty_wait_or_a_failing_server_is_retried_without_hammering_it() {
    for status in [499, 500, 502, 503] {
        let region = Listening::opened();
        let refused = region.acks(0);
        let started = Instant::now();
        refused
            .respond(Response::from_data([]).with_status_code(status))
            .unwrap();
        region.acks(0).respond(batch(1, &["after"])).unwrap();
        assert!(started.elapsed() > FIRST_PAUSE * 9 / 10, "{status}");
        region.acks(1);
        assert_eq!(region.heard(), ["after"]);
    }
}

#[test]
fn an_answer_that_is_not_http_is_retried() {
    let region = Listening::opened();
    let mut writer = region.acks(0).into_writer();
    writer.write_all(b"not HTTP\r\n\r\n").unwrap();
    writer.flush().unwrap();
    region.acks(0).respond(batch(1, &["after"])).unwrap();
    region.acks(1);
}

#[test]
fn only_quick_answers_slow_the_listener_down() {
    let mut pace = Pace(FIRST_PAUSE);
    let quick = [(); 6].map(|()| pace.pause_after(Duration::ZERO).as_secs());
    assert_eq!(quick, [1, 2, 4, 8, 8, 8]);
    assert_eq!(pace.pause_after(Duration::from_secs(3)).as_secs(), 5);
    let held = Duration::from_secs(30);
    assert_eq!(pace.pause_after(held), Duration::ZERO);
    assert_eq!(pace.pause_after(held), Duration::ZERO);
    assert_eq!(pace.pause_after(Duration::ZERO), FIRST_PAUSE);
}

#[test]
fn an_ended_queue_is_left_alone_until_the_region_grants_another() {
    let region = Listening::opened();
    region.acks(0).respond(batch(6, &["old"])).unwrap();
    let ended = region.acks(6);
    ended
        .respond(Response::from_data([]).with_status_code(404))
        .unwrap();
    region
        .request("/seed")
        .respond(Response::from_string("<llsd><map/></llsd>"))
        .unwrap();
    region.open("/queue");
    region.acks(0).respond(batch(6, &["new"])).unwrap();
    region.acks(6);
    assert_eq!(region.heard(), ["old", "new"]);
}

#[test]
fn a_region_that_ends_every_queue_is_asked_less_and_less() {
    let region = Listening::start();
    let mut spent = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        region.open("/queue");
        spent.push(started.elapsed().as_secs_f32().round() as u32);
        let ended = region.acks(0);
        ended
            .respond(Response::from_data([]).with_status_code(410))
            .unwrap();
    }
    assert_eq!(spent, [0, 1, 2]);
}

#[test]
fn a_queue_stays_on_the_regions_own_server() {
    let elsewhere = Server::http("127.0.0.1:0").unwrap();
    let address = elsewhere.server_addr();
    let region = Listening::start();
    let grant = format!(
        "<llsd><map><key>EventQueueGet</key><string>http://{address}/queue</string></map></llsd>"
    );
    region
        .request("/seed")
        .respond(Response::from_string(grant))
        .unwrap();
    region.open("/queue");
    let location = format!("Location: http://{address}/queue");
    let moved = batch(1, &["moved"])
        .with_status_code(302)
        .with_header(location.parse::<Header>().unwrap());
    region.acks(0).respond(moved).unwrap();
    region.acks(0);
    assert!(region.heard().is_empty());
    assert!(elsewhere.try_recv().unwrap().is_none());
    let grid = "https://simhost-1.agni.secondlife.io:12043";
    assert!(Source::new(grid, &format!("{grid}/cap/seed")).is_some());
    assert!(Source::new("https://example.invalid", "https://example.invalid/seed").is_none());
}

#[test]
fn a_server_that_trickles_its_answer_runs_out_of_time() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/queue", server.local_addr().unwrap());
    let trickle = thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n");
        while stream.write_all(b"x").is_ok() {
            thread::sleep(Duration::from_millis(20));
        }
    });
    let agent = crate::login::agent("http").unwrap();
    let started = Instant::now();
    let limit = Duration::from_millis(300);
    assert!(inbox::post(&agent, &url, "", limit, 100).is_err());
    assert!((limit..PROMPT).contains(&started.elapsed()));
    drop(agent);
    trickle.join().unwrap();
}

#[test]
fn stopping_interrupts_a_held_request_a_half_sent_answer_and_a_pause() {
    drop(Listening::start());

    let held = Listening::opened();
    let _request = held.acks(0);
    drop(held);

    let half = Listening::opened();
    let mut writer = half.acks(0).into_writer();
    writer
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n<llsd>")
        .unwrap();
    writer.flush().unwrap();
    drop(half);

    let pausing = Listening::opened();
    let refused = pausing.acks(0);
    refused
        .respond(Response::from_data([]).with_status_code(500))
        .unwrap();
    thread::sleep(Duration::from_millis(100));
    drop(pausing);
}
