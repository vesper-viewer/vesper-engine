// SPDX-License-Identifier: MPL-2.0
use crate::{
    Client, CloseReason, Conversation, DisplayName, Event, SendError, SendId, TeleportFailure,
    Visit,
    client::{
        names::tests::ask_uncached,
        support::{WAIT, enter_opensim_with, region_password},
    },
};
use std::{
    sync::mpsc::Receiver,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const LIMIT: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(30);

pub(crate) struct Resident {
    pub client: Client,
    pub events: Receiver<Event>,
    pub id: Uuid,
}

impl Resident {
    pub(crate) fn enter(name: &str, password: &str) -> Self {
        let (client, events) = Client::new();
        client.listen_for_region_events();
        let id = enter_opensim_with(&client, &events, name, password).unwrap();
        Self { client, events, id }
    }

    pub(crate) fn wait_for<T>(
        &self,
        limit: Duration,
        mut wanted: impl FnMut(Event) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = self.events.recv_timeout(left).unwrap();
            assert!(!matches!(event, Event::Closed(_)), "{event:?}");
            if let Some(found) = wanted(event) {
                return found;
            }
        }
    }

    pub(crate) fn result(&self, asked: SendId) -> Result<String, TeleportFailure> {
        self.wait_for(RETRY, |event| match event {
            Event::Teleported { request, result } if request == asked => Some(result),
            _ => None,
        })
    }

    fn tell(&self, to: Conversation, line: &str, other: &Self) {
        let sent = self.client.send(to, line).unwrap();
        self.wait_for(WAIT, |event| match event {
            Event::Unconfirmed(id) if id == sent => panic!("{line} was not confirmed"),
            Event::Acknowledged(id) => (id == sent).then_some(()),
            _ => None,
        });
        other.wait_for(WAIT, |event| match event {
            Event::Message { from, text, .. } => (from.id == self.id && text == line).then_some(()),
            _ => None,
        });
    }

    fn arrive_asking_names(&self, asked: SendId, other: &Self) -> Result<String, TeleportFailure> {
        let ask = || ask_uncached(&self.client, other.id).ok();
        let mut waiting = ask();
        let mut place = None;
        let mut answered = std::collections::BTreeSet::new();
        let place = self.wait_for(RETRY, |event| {
            match event {
                Event::Teleported { request, result } if request == asked => place = Some(result),
                Event::DisplayName { request, result } => {
                    assert_eq!(Some(request), waiting, "an answer that nobody waits for");
                    let name = result.unwrap().display_name;
                    assert!(matches!(name, DisplayName::NotSet { .. }));
                    assert!(answered.insert(request));
                    waiting = if place.is_none() { ask() } else { None };
                }
                _ => {}
            }
            place.take_if(|_| waiting.is_none())
        });
        assert!(!answered.is_empty());
        let names = answered.len();
        println!("{names} names looked up on the way, each answered once");
        place
    }

    pub(crate) fn go(&self, region: &str, other: &Self) {
        let asked = Instant::now();
        let request = self.client.teleport(region).unwrap();
        assert_eq!(self.arrive_asking_names(request, other), Ok(region.into()));
        let arrived = asked.elapsed();
        self.tell(Conversation::Im(other.id), &format!("in {region}"), other);
        let chatting = asked.elapsed();
        println!("{region}: arrived after {arrived:?}, chatting again after {chatting:?}");
        assert!(chatting <= LIMIT);
    }
}

pub(crate) fn talk(ada: &Resident, ben: &Resident, line: &str) {
    for (from, to) in [(ada, ben), (ben, ada)] {
        from.tell(Conversation::Nearby, &format!("{line} nearby"), to);
        from.tell(Conversation::Im(to.id), &format!("{line} by IM"), to);
    }
}

/// OpenSimulator keeps a copy of the avatar in the neighbor she left. It cannot replace that copy
/// when she returns from another port within a minute, and refuses after 25 seconds.
fn go_straight_back(ada: &Resident, ben: &Resident) {
    let request = ada.client.teleport("Welcome Area").unwrap();
    let result = ada.result(request);
    println!("Straight back to a neighbor: {result:?}");
    if result.is_err() {
        assert!(matches!(result, Err(TeleportFailure::Refused(_))));
        ada.tell(Conversation::Im(ben.id), "still in Harbor", ben);
        ada.go("Welcome Area", ben);
    }
}

pub(crate) fn tell_console(command: &str) {
    std::fs::write("/proc/1/fd/0", format!("{command}\n")).unwrap();
}

fn take_offline(region: &str) {
    tell_console(&format!("remove-region {region}"));
    let asked = Instant::now();
    let gone = format!("Shutting down the LLUDP server for {region}");
    while !std::fs::read_to_string("OpenSim.log")
        .unwrap()
        .contains(&gone)
    {
        assert!(asked.elapsed() < WAIT, "{region} is still online");
        thread::sleep(Duration::from_millis(50));
    }
}

impl Resident {
    fn hear(&self, line: &str) -> Visit {
        self.wait_for(WAIT, |event| match event {
            Event::Message { text, heard, .. } if text == line => Some(heard?.visit),
            _ => None,
        })
    }

    /// Talks the whole way to another region. Returns what an attempt after her arrival gave.
    fn talk_on_the_way(
        &self,
        region: &str,
        mut say: impl FnMut(&Client) -> Result<SendId, SendError>,
    ) -> Result<SendId, SendError> {
        let request = self.client.teleport(region).unwrap();
        let mut result = None;
        let last = loop {
            for event in self.events.try_iter() {
                assert!(!matches!(event, Event::Closed(_)), "{event:?}");
                if let Event::Teleported {
                    request: r,
                    result: end,
                } = event
                    && r == request
                {
                    result = Some(end);
                }
            }
            match say(&self.client) {
                Err(SendError::NotActive) => thread::sleep(Duration::from_micros(100)),
                Ok(_) if result.is_none() => thread::sleep(Duration::from_millis(2)),
                last => break last,
            }
        };
        let result = result.unwrap_or_else(|| self.result(request));
        assert_eq!(result, Ok(region.into()));
        last
    }
}

/// Ada answers in one region the whole way while she moves to the other. Ben and Cal each stay in
/// one and hear everything said there.
#[test]
#[ignore = "scripts/test-chat --answers supplies the isolated regions and disposable accounts"]
fn answers_stay_in_their_region() {
    const TRIPS: usize = 20;
    let password = region_password();
    let [ada, ben, cal] = ["Ada", "Ben", "Cal"].map(|name| Resident::enter(name, &password));
    let request = cal.client.teleport("Mesa").unwrap();
    assert_eq!(cal.result(request), Ok("Mesa".into()));
    let mut places = [("Welcome Area", &ben), ("Mesa", &cal)];
    let mut accepted = 0;
    for trip in 0..TRIPS {
        let [(here, near), (there, far)] = places;
        let question = format!("question {trip}");
        near.client.send(Conversation::Nearby, &question).unwrap();
        let visit = ada.hear(&question);
        let answer = format!("for {here}, trip {trip}");
        let first = ada.talk_on_the_way(there, |client| {
            let sent = client.send_in(visit, &answer);
            accepted += usize::from(sent.is_ok());
            sent
        });
        assert_eq!(first, Err(SendError::LeftRegion));
        let arrival = format!("for {there}, after trip {trip}");
        let now = ada.client.visit().unwrap();
        ada.client.send_in(now, &arrival).unwrap();
        for (listener, last) in [(near, &answer), (far, &arrival)] {
            let place = if listener.id == far.id { there } else { here };
            listener.wait_for(WAIT, |event| match event {
                Event::Message { from, text, .. } if from.id == ada.id => {
                    assert!(
                        text.starts_with(&format!("for {place},")),
                        "{place}: {text}"
                    );
                    (text == *last).then_some(())
                }
                _ => None,
            });
        }
        places.reverse();
        // OpenSimulator refuses her while it still has a copy of her there. A stray line has time
        // to arrive meanwhile.
        thread::sleep(Duration::from_secs(2));
    }
    for (place, listener) in places {
        for event in listener.events.try_iter() {
            if let Event::Message { text, .. } = event {
                assert!(
                    text.starts_with(&format!("for {place},")),
                    "{place}: {text}"
                );
            }
        }
    }
    println!("{TRIPS} trips, {accepted} answers sent on the way, none heard in the wrong region");

    let [(here, _), (there, far)] = places;
    let stray = format!("for {here}, to whoever is near");
    let first = ada.talk_on_the_way(there, |client| client.send(Conversation::Nearby, &stray));
    assert!(first.is_ok());
    far.hear(&stray);
    println!("Without naming a region, the next one was heard in {there}");
    for resident in [ada, ben, cal] {
        resident.client.log_out();
        let closed = |event| matches!(event, Event::Closed(_));
        assert!(resident.events.iter().any(closed));
    }
}

#[test]
#[ignore = "scripts/test-chat --teleport supplies the isolated regions and disposable accounts"]
fn teleport_between_regions() {
    let password = region_password();
    let [ada, ben] = ["Ada", "Ben"].map(|name| Resident::enter(name, &password));
    talk(&ada, &ben, "before");
    for region in ["Harbor", "Mesa", "Welcome Area"] {
        ada.go(region, &ben);
        ben.go(region, &ada);
        talk(&ada, &ben, region);
    }
    ada.go("Harbor", &ben);
    go_straight_back(&ada, &ben);
    take_offline("Mesa");
    for region in ["Mesa", "Nowhere"] {
        let request = ada.client.teleport(region).unwrap();
        let result = ada.result(request);
        println!("{region}: {result:?}");
        match region {
            "Mesa" => assert!(matches!(result, Err(TeleportFailure::Refused(_)))),
            _ => assert_eq!(result, Err(TeleportFailure::UnknownRegion)),
        }
        talk(&ada, &ben, &format!("after {region}"));
    }
    for resident in [ada, ben] {
        resident.client.log_out();
        let closed = resident.events.iter().find_map(|event| match event {
            Event::Closed(reason) => Some(reason),
            _ => None,
        });
        println!("{closed:?}");
        let reasons = [CloseReason::LoggedOut, CloseReason::LogoutUnconfirmed];
        assert!(reasons.contains(&closed.unwrap()));
    }
}
