// SPDX-License-Identifier: MPL-2.0
use crate::{
    Client, Event, NearbyAvatar, NearbyEvent, Position,
    client::{
        lock,
        support::{WAIT, enter_opensim, region_password},
    },
};
use std::{
    sync::mpsc::Receiver,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use vesper_proto::{Message, Packet};

const LEAVING: Duration = Duration::from_secs(40);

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

    /// The region moves an avatar who asks to teleport inside it. The session never asks that, so
    /// this goes around it with a packet number the session does not reach.
    fn go_to(&self, [x, y, z]: [f32; 3], attempt: u32) {
        const WELCOME_AREA: u64 = (1000 * 256) << 32 | (1000 * 256);
        let state = lock(&self.client.state);
        let link = state.link.as_ref().unwrap();
        let request = Message::TeleportLocationRequest {
            agent: link.agent,
            region_handle: WELCOME_AREA,
            position: [x, y, z],
            look_at: [1., 0., 0.],
        };
        let datagram = Packet::new(1_000_000 + attempt, request).encode().unwrap();
        link.lines[0].socket.send(&datagram).unwrap();
    }

    fn sees(&self, other: &Self) -> Option<(Position, NearbyAvatar)> {
        let nearby = self.client.nearby_avatars().unwrap();
        assert_eq!(nearby.region, "Welcome Area");
        assert!(nearby.others.iter().all(|avatar| avatar.id != self.id));
        let mut others = nearby.others.into_iter();
        Some((nearby.me?, others.find(|avatar| avatar.id == other.id)?))
    }

    fn wait_to_see(
        &self,
        other: &Self,
        wanted: impl Fn(Position, Position) -> bool,
    ) -> (Position, NearbyAvatar) {
        let started = Instant::now();
        loop {
            if let Some((me, avatar)) = self.sees(other)
                && wanted(me, avatar.position)
            {
                return (me, avatar);
            }
            assert!(started.elapsed() < WAIT, "the region did not report it");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whoever comes after this has arrived.
    fn settle(&self) {
        let started = Instant::now();
        while self.client.nearby_avatars().unwrap().me.is_none() {
            assert!(started.elapsed() < WAIT, "the region sent no report");
            thread::sleep(Duration::from_millis(20));
        }
        println!("First report after {:?}", started.elapsed());
        thread::sleep(Duration::from_secs(11));
    }

    fn next_news(&self, limit: Duration) -> NearbyEvent {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left).unwrap() {
                Event::Nearby(news) => return news,
                Event::Closed(reason) => panic!("{reason:?}"),
                _ => {}
            }
        }
    }

    fn sees_appear(&self, other: Uuid, arrived: bool) {
        let NearbyEvent::Appeared(avatar) = self.next_news(WAIT) else {
            panic!("someone left");
        };
        assert_eq!((avatar.id, avatar.arrived), (other, arrived));
    }

    fn log_out(self) {
        self.client.log_out();
        self.wait_until_closed();
    }

    fn wait_until_closed(self) {
        while !matches!(
            self.events.recv_timeout(WAIT * 2).unwrap(),
            Event::Closed(_)
        ) {}
    }
}

fn meters_apart(one: Position, other: Position) -> f32 {
    let across = f32::from(one.x) - f32::from(other.x);
    let up = f32::from(one.y) - f32::from(other.y);
    across.hypot(up)
}

#[test]
#[ignore = "scripts/test-chat --nearby supplies the isolated region and disposable accounts"]
fn come_and_go_in_region() {
    let password = region_password();
    let ada = Resident::enter("Ada", &password);
    ada.settle();
    let ben = Resident::enter("Ben", &password);
    ada.sees_appear(ben.id, true);
    ben.sees_appear(ada.id, false);

    ada.go_to([113., 108., 30.], 1);
    ben.go_to([143., 148., 30.], 1);
    let near = |x: u8, y: u8| move |at: Position| at.x.abs_diff(x) <= 1 && at.y.abs_diff(y) <= 1;
    let (ada_at, ben_at) = (near(113, 108), near(143, 148));
    let (me, seen) = ada.wait_to_see(&ben, |me, other| ada_at(me) && ben_at(other));
    let (ben_me, ben_sees) = ben.wait_to_see(&ada, |me, other| ben_at(me) && ada_at(other));
    let apart = [
        meters_apart(me, seen.position),
        meters_apart(ben_me, ben_sees.position),
    ];
    println!("Asked for 50 m apart. Ada and Ben measure {apart:?} m");
    assert!(apart.iter().all(|meters| (meters - 50.).abs() <= 2.));
    println!("Heights: {:?} and {:?}", me.height, seen.position.height);
    assert!(me.height.is_some() && seen.position.height.is_some());
    ben.go_to([143., 148., 3000.], 2);
    ada.wait_to_see(&ben, |_, other| other.height.is_none());
    println!("At 3,000 m Ben's height is unknown");

    let ben_id = ben.id;
    ben.log_out();
    let ben = Resident::enter("Ben", &password);
    ben.sees_appear(ada.id, false);
    thread::sleep(Duration::from_secs(1));
    ben.log_out();
    let left = Instant::now();
    assert_eq!(ada.next_news(LEAVING), NearbyEvent::Left(ben_id));
    println!(
        "A quick return went unnoticed. Ada heard that Ben left after {:?}",
        left.elapsed()
    );
    assert!(ada.client.nearby_avatars().unwrap().others.is_empty());
    let ben = Resident::enter("Ben", &password);
    ada.sees_appear(ben_id, true);
    println!("Ben came back and Ada heard it");
    let both = [ben, ada];
    both.iter().for_each(|resident| resident.client.log_out());
    both.into_iter().for_each(Resident::wait_until_closed);
}
