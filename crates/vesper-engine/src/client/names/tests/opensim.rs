// SPDX-License-Identifier: MPL-2.0
use super::super::super::support::{enter_opensim, region_password};
use super::*;
use std::thread;

const LIMIT: Duration = Duration::from_millis(5);

struct Resident {
    client: Client,
    events: Receiver<Event>,
    id: Uuid,
}

impl Resident {
    fn enter(name: &str, password: &str) -> Self {
        let (client, events, id) = enter_opensim(name, password).unwrap();
        Self { client, events, id }
    }

    fn ask(&self, avatar: Uuid) -> SendId {
        ask_uncached(&self.client, avatar).unwrap()
    }

    fn answer(&self, asked: SendId) -> Result<AvatarName, NameError> {
        match self.events.recv_timeout(WAIT * 4).unwrap() {
            Event::DisplayName { request, result } if request == asked => result,
            other => panic!("{other:?}"),
        }
    }

    fn leave(self) {
        self.client.log_out();
        let closed = self.events.iter().find_map(|event| match event {
            Event::Closed(reason) => Some(reason),
            _ => None,
        });
        let reasons = [CloseReason::LoggedOut, CloseReason::LogoutUnconfirmed];
        assert!(reasons.contains(&closed.unwrap()));
    }
}

/// OpenSimulator repeats the first and last name as the username.
fn unset(name: &str) -> Result<AvatarName, NameError> {
    Ok(AvatarName {
        display_name: not_set(name),
        username: Some(name.into()),
    })
}

#[test]
#[ignore = "scripts/test-chat supplies the isolated region and disposable accounts"]
fn look_up_strangers_in_region() {
    let password = region_password();
    let [ada, ben] = ["Ada", "Ben"].map(|name| Resident::enter(name, &password));
    ada.client.start_inbox().unwrap();
    let friends = ada.events.recv_timeout(WAIT).unwrap();
    assert_eq!(friends, Event::Friends(Some(vec![])));

    let result = ada.answer(ada.ask(ben.id));
    assert_eq!(result, unset("Ben Resident"));
    println!("Ben is not a friend and has no display name set");
    let kept = ada.client.request_display_name(ben.id).unwrap();
    assert_eq!(ada.answer(kept), unset("Ben Resident"));
    let nobody = ada.answer(ada.ask(avatar(0xaaaa)));
    assert_eq!(nobody, Err(NameError::Unavailable));
    println!("An avatar that does not exist: {nobody:?}");
    ada.leave();
    ben.leave();
}

#[test]
#[ignore = "scripts/test-chat --names supplies the isolated region and disposable accounts"]
fn names_and_delivery_in_region() {
    let password = region_password();
    let [mut ada, ben, cal] = ["Ada", "Ben", "Cal"].map(|name| Resident::enter(name, &password));
    let chosen = Ok(AvatarName {
        display_name: DisplayName::Chosen("Calliope 海".into()),
        username: Some("Cal Resident".into()),
    });
    assert_eq!(ada.answer(ada.ask(cal.id)), chosen);
    assert_eq!(ada.answer(ada.ask(ben.id)), unset("Ben Resident"));
    println!("Cal, who is not a friend, chose a display name. Ben did not.");

    let started = Instant::now();
    for _ in 0..1000 {
        assert_eq!(ada.answer(ada.ask(cal.id)), chosen);
    }
    let rate = 1000. / started.elapsed().as_secs_f64();
    println!("One at a time: {rate:.0} lookups per second from the region");

    let quiet = deliver(&mut ada, &ben, None);
    let busy = deliver(&mut ada, &ben, Some(cal.id));
    println!("95% of messages arrived within {quiet:?} alone and {busy:?} during lookups");
    assert!(quiet <= LIMIT && busy <= LIMIT);
    for resident in [ada, ben, cal] {
        resident.leave();
    }
}

fn deliver(ada: &mut Resident, ben: &Resident, looked_up_meanwhile: Option<Uuid>) -> Duration {
    const MESSAGES: usize = 400;
    let again = |client: &Client, result: Result<AvatarName, NameError>| {
        assert!(matches!(
            result.unwrap().display_name,
            DisplayName::Chosen(_)
        ));
        ask_uncached(client, looked_up_meanwhile.unwrap()).unwrap();
    };
    let Resident { client, events, .. } = ada;
    let client = &*client;
    if let Some(avatar) = looked_up_meanwhile {
        ask_uncached(client, avatar).unwrap();
        ben.ask(avatar);
    }
    let mut times = Vec::new();
    let mut lookups = 0;
    thread::scope(|threads| {
        let events = &mut *events;
        let sender = threads.spawn(move || {
            let mut lookups = 0;
            let mut acknowledged = 0;
            while acknowledged < MESSAGES {
                match events.recv_timeout(WAIT).unwrap() {
                    Event::DisplayName { result, .. } => {
                        lookups += 1;
                        again(client, result);
                    }
                    Event::Acknowledged(_) => acknowledged += 1,
                    other => panic!("{other:?}"),
                }
            }
            lookups
        });
        for round in 0..MESSAGES {
            let to = [Conversation::Nearby, Conversation::Im(ben.id)][round % 2];
            let line = format!("message {round}");
            let sent = Instant::now();
            client.send(to, &line).unwrap();
            loop {
                match ben.events.recv_timeout(WAIT).unwrap() {
                    Event::Message { text, .. } => {
                        times.push(sent.elapsed());
                        assert_eq!(text, line);
                        break;
                    }
                    Event::DisplayName { result, .. } => {
                        lookups += 1;
                        again(&ben.client, result);
                    }
                    other => panic!("{other:?}"),
                }
            }
            thread::sleep(LIMIT);
        }
        lookups += sender.join().unwrap();
    });
    if looked_up_meanwhile.is_some() {
        assert!(lookups > MESSAGES);
        for events in [&*events, &ben.events] {
            let last = events.recv_timeout(WAIT).unwrap();
            assert!(matches!(last, Event::DisplayName { .. }));
        }
    }
    times.sort_unstable();
    let [typical, slow, slowest] = [200, 379, 399].map(|index| times[index]);
    println!(
        "Delivered {MESSAGES} messages during {lookups} lookups. Typical {typical:?}, \
         95% within {slow:?}, slowest {slowest:?}"
    );
    slow
}

#[test]
#[ignore = "scripts/test-chat --names runs it"]
fn batched_names_per_second() {
    const NAMES: usize = 10_000;
    let visit = Visit::start();
    let started = Instant::now();
    for number in 1..=NAMES {
        visit.ask(number as u128);
    }
    visit.region.open_names();
    let mut found = 0;
    let mut lookups = 0;
    while found < NAMES {
        let (request, ids) = visit.region.asked();
        let rows: String = ids.iter().map(|&id| row(id, "Ada", "")).collect();
        request.respond(page(&rows)).unwrap();
        lookups += 1;
        for _ in ids {
            assert!(matches!(
                visit.next(),
                Event::DisplayName { result: Ok(_), .. }
            ));
            found += 1;
        }
    }
    let rate = NAMES as f64 / started.elapsed().as_secs_f64();
    println!("Together: {rate:.0} names per second from a scripted server, in {lookups} lookups");
}
