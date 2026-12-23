// SPDX-License-Identifier: MPL-2.0
use super::*;
use std::{cell::Cell, net::UdpSocket, time::Duration};
use vesper_proto::{AgentData, Message, Packet};

struct Fixture {
    approved: bool,
    cancelled: Cell<bool>,
    reads: Cell<usize>,
    names: Cell<usize>,
    codes: Cell<usize>,
    routes: &'static str,
    mac: &'static str,
    disks: Vec<String>,
    code: Option<&'static str>,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            approved: true,
            cancelled: Cell::new(false),
            reads: Cell::default(),
            names: Cell::default(),
            codes: Cell::default(),
            routes: "header\nslow 00000000 0 0003 0 0 200 00000000\ntest0 00000000 0 0003 0 0 100 00000000",
            mac: "02:03:04:05:06:07\n",
            disks: vec!["short".into(), "disk-22".into(), "disk-11".into()],
            code: Some("012345"),
        }
    }
}

impl device::Source for Fixture {
    fn text(&self, path: &str) -> io::Result<String> {
        self.reads.set(self.reads.get() + 1);
        Ok(match path {
            "/proc/net/route" => self.routes,
            "/sys/class/net/test0/address" => self.mac,
            "/proc/sys/kernel/osrelease" => "6.17.4-synthetic",
            _ => panic!("unexpected device read"),
        }
        .into())
    }
    fn disks(&self) -> io::Result<Vec<String>> {
        Ok(self.disks.clone())
    }
    fn libc(&self) -> io::Result<String> {
        Ok("glibc 2.41\n".into())
    }
}

impl Prompts for Fixture {
    fn confirm(&self) -> bool {
        assert_eq!(self.reads.get(), 0);
        assert_eq!(self.names.get(), 0);
        self.approved
    }
    fn cancelled(&self) -> bool {
        self.cancelled.get()
    }
    fn credentials(&self) -> Result<Credentials, LoginError> {
        self.names.set(self.names.get() + 1);
        Ok(Credentials {
            first_name: "Test".into(),
            last_name: "Resident".into(),
            password: "disposable".into(),
        })
    }
    fn code(&self) -> Result<String, LoginError> {
        self.codes.set(self.codes.get() + 1);
        self.code.map(String::from).ok_or(LoginError::Cancelled)
    }
}

fn response(fields: &[(&str, &str)]) -> Result<Grant, LoginError> {
    let members = fields
        .iter()
        .map(|(k, v)| {
            format!("<member><name>{k}</name><value><string>{v}</string></value></member>")
        })
        .collect::<String>();
    login::parse_response(
        &format!(
            "<methodResponse><params><param><value><struct>{members}</struct></value></param></params></methodResponse>"
        ),
        false,
    )
}

fn accepted() -> Grant {
    response(&[
        ("login", "true"),
        ("first_name", "Test"),
        ("last_name", "Resident"),
        ("agent_id", "11111111-1111-1111-1111-111111111111"),
        ("session_id", "22222222-2222-2222-2222-222222222222"),
        ("circuit_code", "1234"),
        ("sim_ip", "93.184.216.34"),
        ("sim_port", "13001"),
    ])
    .unwrap()
}

#[test]
fn consent_and_complete_device_fields_precede_credentials() {
    let declined = Fixture {
        approved: false,
        ..Fixture::default()
    };
    assert!(attempt(&declined, &declined, |_, _| panic!(), |_| panic!()).is_err());
    assert_eq!(declined.reads.get(), 0);
    assert_eq!(declined.names.get(), 0);
    for f in [
        Fixture {
            mac: "00:00:00:00:00:00",
            ..Fixture::default()
        },
        Fixture {
            mac: "ff:01:02:03:04:05",
            ..Fixture::default()
        },
        Fixture {
            mac: "bad",
            ..Fixture::default()
        },
        Fixture {
            disks: vec![],
            ..Fixture::default()
        },
        Fixture {
            routes: "header\n",
            ..Fixture::default()
        },
        Fixture {
            routes: "header\ntest0 00000000 0 1 0 0 1 00000000\nother 00000000 0 1 0 0 1 00000000",
            ..Fixture::default()
        },
    ] {
        assert!(attempt(&f, &f, |_, _| panic!(), |_| panic!()).is_err());
        assert_eq!(f.names.get(), 0);
    }
}

#[test]
fn challenge_goes_to_same_endpoint_once_and_late_grant_is_closed() {
    let f = Fixture::default();
    let mut count = 0;
    let result = attempt(
        &f,
        &f,
        |endpoint, body| {
            count += 1;
            assert_eq!(
                endpoint,
                "https://login.agni.lindenlab.com/cgi-bin/login.cgi"
            );
            for value in [
                "Vesper Linux Terminal",
                "0.1.0.1",
                "lnx",
                "Linux 6.17",
                "2.41.0",
            ] {
                assert!(body.contains(&format!("<string>{value}</string>")));
            }
            assert!(body.contains(&format!("{:x}", md5::compute([2, 3, 4, 5, 6, 7]))));
            assert!(body.contains(&format!("{:x}", md5::compute("disk-22"))));
            for raw in [
                "disposable",
                "disk-22",
                "02:03:04:05:06:07",
                "Vesper Offline Test",
            ] {
                assert!(!body.contains(raw));
            }
            for field in ["agree_to_tos", "read_critical"] {
                assert!(body.contains(&format!("<name>{field}</name><value><int>0</int>")));
            }
            if count == 1 {
                assert!(body.contains("<name>token</name><value><string></string>"));
                return response(&[("login", "false"), ("reason", "mfa_challenge")]);
            }
            assert!(body.contains("<name>token</name><value><string>012345</string>"));
            f.cancelled.set(true);
            Ok(accepted())
        },
        |_| true,
    );
    assert_eq!(count, 2);
    assert_eq!(f.codes.get(), 1);
    assert_eq!(result, Ok(Outcome::Confirmed { challenged: true }));
}

#[test]
fn errors_do_not_retry_or_display_server_data() {
    for reason in ["tos", "critical", "key", "other", "mfa_challenge"] {
        let f = Fixture::default();
        let mut count = 0;
        let err = attempt(
            &f,
            &f,
            |_, _| {
                count += 1;
                response(&[
                    ("login", "false"),
                    ("reason", reason),
                    ("message", "private-response"),
                ])
            },
            |_| panic!(),
        )
        .unwrap_err();
        assert!(!err.contains("private-response"));
        assert_eq!(count, if reason == "mfa_challenge" { 2 } else { 1 });
        assert!(f.codes.get() <= 1);
    }
    for code in [None, Some("1234X6")] {
        let f = Fixture {
            code,
            ..Fixture::default()
        };
        let mut count = 0;
        assert!(
            attempt(
                &f,
                &f,
                |_, _| {
                    count += 1;
                    Err(LoginError::MfaRequired)
                },
                |_| panic!()
            )
            .is_err()
        );
        assert_eq!(count, 1);
    }
    for handoff in [true, false] {
        let f = Fixture::default();
        let mut count = 0;
        assert!(
            attempt(
                &f,
                &f,
                |_, _| {
                    count += 1;
                    if handoff {
                        response(&[
                            ("login", "false"),
                            ("reason", "mfa_challenge"),
                            ("next_url", "elsewhere"),
                        ])
                    } else {
                        Err(LoginError::Request("private-response".into()))
                    }
                },
                |_| panic!()
            )
            .unwrap_err()
            .contains("unknown")
        );
        assert_eq!(count, 1);
        assert_eq!(f.codes.get(), 0);
    }
}

#[test]
fn reject_unsafe_simulators_before_udp() {
    for addr in [
        "0.0.0.0",
        "10.0.0.1",
        "127.0.0.1",
        "100.64.0.1",
        "100.127.255.255",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.0.1",
        "192.0.0.9",
        "192.0.2.1",
        "192.168.0.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
    ] {
        let f = Fixture::default();
        assert!(
            attempt(
                &f,
                &f,
                |_, _| {
                    let mut g = accepted();
                    g.simulator.set_ip(addr.parse().unwrap());
                    Ok(g)
                },
                |_| panic!()
            )
            .is_err()
        );
    }
    for port in [0, 53, 443, 11999, 30000, 65535] {
        let mut addr = accepted().simulator;
        addr.set_port(port);
        assert!(!crate::grid::permitted(addr));
    }
    let f = Fixture::default();
    assert!(
        attempt(
            &f,
            &f,
            |_, _| {
                let mut g = accepted();
                g.pass.agent.session_id = [0; 16];
                Ok(g)
            },
            |_| panic!()
        )
        .is_err()
    );
}

#[test]
fn only_the_assigned_peer_and_session_can_confirm_logout() {
    for matching in [true, false] {
        let f = Fixture::default();
        let region = UdpSocket::bind("127.0.0.1:0").unwrap();
        region
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let addr = region.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let mut buf = [0; 4096];
            let mut recv = || {
                let (n, from) = region.recv_from(&mut buf).unwrap();
                (Packet::decode(&buf[..n]).unwrap().message, from)
            };
            let (first, from) = recv();
            assert!(matches!(first, Message::UseCircuitCode { .. }));
            assert!(matches!(recv().0, Message::CompleteAgentMovement { .. }));
            let (Message::LogoutRequest { agent }, same) = recv() else {
                panic!("expected immediate logout")
            };
            assert_eq!(same, from);
            let reply = |agent| {
                Packet::new(
                    1,
                    Message::LogoutReply {
                        agent,
                        inventory: vec![],
                    },
                )
                .encode()
                .unwrap()
            };
            if matching {
                region.send_to(&reply(agent), from).unwrap();
            } else {
                let other = UdpSocket::bind("127.0.0.1:0").unwrap();
                other.send_to(&reply(agent), from).unwrap();
                region
                    .send_to(
                        &reply(AgentData {
                            session_id: [9; 16],
                            ..agent
                        }),
                        from,
                    )
                    .unwrap();
                region
                    .send_to(
                        &Packet::new(2, Message::CloseCircuit).encode().unwrap(),
                        from,
                    )
                    .unwrap();
            }
        });
        let outcome = attempt(
            &f,
            &f,
            |_, _| Ok(accepted()),
            |mut grant| {
                // Remap after the production policy check. No non-loopback datagram leaves the test.
                grant.simulator = match addr {
                    std::net::SocketAddr::V4(v) => v,
                    _ => unreachable!(),
                };
                immediate_logout(grant).unwrap()
            },
        );
        peer.join().unwrap();
        assert_eq!(
            outcome,
            Ok(if matching {
                Outcome::Confirmed { challenged: false }
            } else {
                Outcome::Unconfirmed
            })
        );
    }
}

#[test]
fn no_logout_reply_never_reports_success_and_the_socket_closes() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let std::net::SocketAddr::V4(local) = server.local_addr().unwrap() else {
        unreachable!()
    };
    server
        .set_read_timeout(Some(Duration::from_secs(7)))
        .unwrap();
    let mut grant = accepted();
    grant.simulator = local;
    let client = std::thread::spawn(move || immediate_logout(grant));
    let mut buffer = [0; 4096];
    let mut sent_logout = false;
    let from = loop {
        let (n, from) = server.recv_from(&mut buffer).unwrap();
        match Packet::decode(&buffer[..n]).unwrap().message {
            Message::UseCircuitCode { .. } | Message::CompleteAgentMovement { .. } => {}
            Message::LogoutRequest { .. } => sent_logout = true,
            Message::CloseCircuit => break from,
            _ => panic!("unexpected traffic during sign-out"),
        }
    };
    assert!(sent_logout);
    assert!(!client.join().unwrap().unwrap());
    UdpSocket::bind(from).unwrap();
}

#[cfg(feature = "supervised-chat")]
#[test]
fn a_cancelled_chat_grant_never_opens_a_chat_window() {
    use crate::{CloseReason, Event, SendError, Uuid};
    for own_peer in [false, true] {
        let fixture = Fixture::default();
        let (mut grant, _) = authorize(&fixture, &fixture, |url, body| {
            assert_eq!(url, ENDPOINT);
            assert!(!body.contains("buddy-list"));
            assert!(body.contains(CHANNEL));
            fixture.cancelled.set(!own_peer);
            Ok(accepted())
        })
        .unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let std::net::SocketAddr::V4(local) = socket.local_addr().unwrap() else {
            unreachable!()
        };
        grant.simulator = local;
        let peer = Uuid::from_bytes([if own_peer { 0x11 } else { 0x33 }; 16]);
        let (chat, events) = Chat::enter(|| Ok(grant), peer, || fixture.cancelled()).unwrap();
        assert_eq!(chat.send_im("direct"), Err(SendError::NotActive));
        assert_eq!(chat.send_nearby("public"), Err(SendError::NotActive));
        let mut buf = [0; 4096];
        let mut next = || {
            let (size, src) = socket.recv_from(&mut buf).unwrap();
            (Packet::decode(&buf[..size]).unwrap().message, src)
        };
        assert!(matches!(next().0, Message::UseCircuitCode { .. }));
        assert!(matches!(next().0, Message::CompleteAgentMovement { .. }));
        let (Message::LogoutRequest { agent }, src) = next() else {
            panic!("missing logout")
        };
        socket
            .send_to(
                &Packet::new(
                    1,
                    Message::LogoutReply {
                        agent,
                        inventory: vec![],
                    },
                )
                .encode()
                .unwrap(),
                src,
            )
            .unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Closed(CloseReason::LoggedOut)
        );
    }
}

#[cfg(feature = "supervised-chat")]
#[test]
fn transport_failure_precedes_the_authorization_request() {
    use rustix::process::{Resource, getrlimit, getuid, setrlimit};
    if std::env::var_os("VESPER_TEST_LOW_FDS").is_none() {
        let child = std::process::Command::new("sh")
            .args(["-c", "ulimit -n 24 && exec \"$@\"", "sh"])
            .arg(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(std::thread::current().name().unwrap())
            .env("VESPER_TEST_LOW_FDS", "1")
            .output()
            .unwrap();
        assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "{child:?}"
        );
        return;
    }
    let files: Vec<_> = (0..24)
        .map_while(|_| std::fs::File::open("/dev/null").ok())
        .collect();
    assert!(files.len() < 24);
    assert_no_authorization();
    drop(files);

    // Linux exempts root from RLIMIT_NPROC.
    if !getuid().is_root() {
        let mut limit = getrlimit(Resource::Nproc);
        limit.current = Some(0);
        setrlimit(Resource::Nproc, limit).unwrap();
        assert_no_authorization();
    }
}

#[cfg(feature = "supervised-chat")]
fn assert_no_authorization() {
    let fixture = Fixture::default();
    let peer = crate::Uuid::from_bytes([0x33; 16]);
    let authorize_chat = || {
        let (mut grant, _) = authorize(&fixture, &fixture, |_, _| Ok(accepted()))?;
        grant.simulator = "127.0.0.1:9000".parse().unwrap();
        Ok::<_, &'static str>(grant)
    };
    let result = Chat::enter(authorize_chat, peer, || false);
    assert!(result.is_err());
    assert_eq!(
        fixture.names.get(),
        0,
        "should not ask for credentials if transport preparation fails"
    );
}
