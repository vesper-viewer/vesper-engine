// SPDX-License-Identifier: MPL-2.0
//! What the session remembers about packets it has received.

use super::simulator::{REGION, chat_in};
use super::{SECOND, World, chats, messages};
use crate::{Message, Packet};

/// The last number before a region starts again at one.
const LAST: u32 = 0xff_ffff;

impl World {
    /// The region says something in the packet with this number.
    fn hear(&mut self, sequence: u32, text: &str) {
        let mut packet = Packet::new(sequence, chat_in(text));
        packet.reliable = true;
        self.give_viewer(&[packet.encode().unwrap()]);
        let sent = messages(&self.take_outgoing());
        assert!(sent.contains(&Message::PacketAck(vec![sequence])));
    }

    fn numbered_ping(&mut self, sequence: u32) {
        let ping = Message::StartPingCheck {
            ping_id: sequence as u8,
            oldest_unacked: 0,
        };
        self.give_viewer(&[Packet::new(sequence, ping).encode().unwrap()]);
        self.take_outgoing();
    }

    /// Five seconds in which the region and the viewer each send a ping.
    fn quiet_moment(&mut self, sequence: u32) {
        self.now += 5 * SECOND;
        self.viewer.tick(self.now);
        self.numbered_ping(sequence);
    }

    fn shown(&mut self) -> Vec<String> {
        let events = self.events();
        chats(&events).into_iter().map(str::to_owned).collect()
    }
}

#[test]
fn a_week_of_numbered_pings_takes_no_more_memory_than_an_hour() {
    const HOUR: u32 = 720;
    let mut world = World::active();
    let mut size_after = |hours: u32, sequence: &mut u32| {
        let mut largest = 0;
        for _ in 0..hours * HOUR {
            *sequence += 1;
            world.quiet_moment(*sequence);
            // Some news arrives and some gets lost, so the gaps are not all alike.
            if sequence.is_multiple_of(7) {
                *sequence += 2;
                world.hear(*sequence, "news");
            }
            assert!(world.events().len() <= 1);
            largest = largest.max(format!("{:?}", world.viewer).len());
        }
        largest
    };
    let mut sequence = 100;
    let hour = size_after(1, &mut sequence);
    let week = size_after(7 * 24, &mut sequence);
    println!("{hour} bytes of text describe the session in the first hour, {week} in a week");
    assert!(week < hour + 100, "{hour} grew to {week}");
    assert_eq!(world.viewer.region(), Some(REGION));
}

/// The shortest memory is 31 pings, or 155 seconds. A region repeats a packet within three.
#[test]
fn a_copy_is_never_shown_again_while_the_region_can_repeat_it() {
    for earlier_pings in 0..32 {
        let mut world = World::active();
        let mut sequence = 100;
        let mut quiet = |world: &mut World, pings| {
            for _ in 0..pings {
                sequence += 1;
                world.quiet_moment(sequence);
            }
        };
        quiet(&mut world, earlier_pings);
        world.hear(50, "once");
        for _ in 0..5 {
            quiet(&mut world, 31);
            world.hear(50, "once");
        }
        assert_eq!(world.shown(), ["once"], "after {earlier_pings} pings");
    }
}

/// The copy arrived before the device slept and is read after it wakes.
#[test]
fn a_copy_that_waited_while_the_device_slept_is_not_shown_again() {
    for earlier_pings in 0..64 {
        for tick_first in [true, false] {
            let mut world = World::active();
            for ping in 0..earlier_pings {
                world.quiet_moment(100 + ping);
            }
            world.hear(50, "once");
            world.now += 50 * SECOND;
            if tick_first {
                world.viewer.tick(world.now);
            }
            world.hear(50, "once");
            world.now += 8 * 3600 * SECOND;
            assert!(world.viewer.idle_timeout_due(world.now));
            world.hear(50, "once");
            world.viewer.tick(world.now);
            world.hear(50, "once");
            assert_eq!(world.shown(), ["once"], "after {earlier_pings} pings");
        }
    }
}

#[test]
fn a_gap_is_filled_once_however_late() {
    let mut world = World::active();
    world.hear(101, "b");
    for ping in 0..100 {
        world.quiet_moment(110 + ping);
    }
    world.hear(300, "d");
    world.hear(100, "a");
    world.hear(299, "c");
    for sequence in [299, 100, 300] {
        world.hear(sequence, "again");
    }
    assert_eq!(world.shown(), ["b", "d", "a", "c"]);
}

#[test]
fn numbered_pings_and_copies_around_a_restarted_numbering_keep_their_order() {
    let mut world = World::active();
    world.hear(0x40_0000, "far");
    world.hear(0x80_0000, "farther");
    world.hear(LAST - 5, "a");
    world.numbered_ping(LAST - 4);
    world.hear(LAST - 2, "c");
    world.numbered_ping(LAST);
    world.hear(1, "d");
    world.numbered_ping(2);
    world.hear(3, "e");
    world.hear(LAST - 3, "b");
    for sequence in [LAST - 5, LAST - 3, LAST - 2, 1, 3] {
        world.hear(sequence, "again");
    }
    for ping in 0..100 {
        world.quiet_moment(4 + ping);
    }
    world.hear(LAST - 1, "late");
    world.hear(LAST - 1, "again");
    assert_eq!(
        world.shown(),
        ["far", "farther", "a", "c", "d", "e", "b", "late"]
    );
}

/// OpenSimulator gives its pings and acknowledgements the number zero. More than half way through
/// the numbering, zero is nearer to the next round than to the last one.
#[test]
fn a_packet_without_a_number_never_moves_the_newest_position() {
    const HALF: u32 = LAST.div_ceil(2);
    let mut world = World::active();
    world.hear(HALF - 2, "a");
    world.hear(HALF + 2, "b");
    world.numbered_ping(0);
    world.hear(HALF - 2, "again");
    world.hear(HALF + 3, "c");
    assert_eq!(world.shown(), ["a", "b", "c"]);
}
