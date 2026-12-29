// SPDX-License-Identifier: MPL-2.0

use crate::{Error, Message, Packet, SendId};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

/// <https://wiki.secondlife.com/wiki/Packet_Accounting>: at least one second, then three resends.
const MIN_RESEND_DELAY: Duration = Duration::from_secs(1);
const MAX_RESENDS: u8 = 3;
/// OpenSimulator's `LLUDPClient.UpdateRoundTrip` waits five average round trips, up to three seconds.
const MAX_RESEND_DELAY: Duration = Duration::from_secs(3);
const ROUND_TRIPS_PER_RESEND: u32 = 5;
/// OpenSimulator pings each client on this interval.
const PING_INTERVAL: Duration = Duration::from_secs(5);
/// LibreMetaverse's `Settings.MaxSequence`. Numbering restarts at one after this value.
const MAX_SEQUENCE: u32 = 0xff_ffff;
const MAX_ACKS: usize = u8::MAX as usize;
/// How many pings to the simulator pass between two sweeps of the received packets, at least 155
/// seconds. This divides 256, because ping numbers restart after 255.
const PINGS_PER_SWEEP: u8 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    OpenCircuit,
    EnterRegion,
    Send(SendId),
    Teleport,
    Sit,
    Other,
}

pub(crate) struct Receipt {
    pub acknowledged: Vec<Purpose>,
    pub new_message: Option<Message>,
}

#[derive(Clone, Debug, PartialEq)]
struct Unacknowledged {
    sequence: u32,
    purpose: Purpose,
    resend: Option<Vec<u8>>,
    resends: u8,
    due: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Circuit {
    last_sequence: u32,
    unacknowledged: VecDeque<Unacknowledged>,
    received: Received,
    acks: VecDeque<u32>,
    outbox: VecDeque<Vec<u8>>,
    round_trip: Option<Duration>,
    last_ping: u8,
    ping_sent: Option<Duration>,
    next_ping: Option<Duration>,
    last_heard: Duration,
}

impl Circuit {
    pub fn new(now: Duration) -> Self {
        Self {
            last_sequence: 0,
            unacknowledged: VecDeque::new(),
            received: Received::default(),
            acks: VecDeque::new(),
            outbox: VecDeque::new(),
            round_trip: None,
            last_ping: u8::MAX,
            ping_sent: None,
            next_ping: None,
            last_heard: now,
        }
    }

    pub fn position(&self, sequence: u32) -> i64 {
        self.received.position_nearest_newest(sequence)
    }

    /// The position of the newest packet so far.
    pub fn newest_position(&self) -> i64 {
        self.received.newest.unwrap_or(i64::MIN)
    }

    pub fn last_heard(&self) -> Duration {
        self.last_heard
    }

    pub fn has_pending_sends(&self) -> bool {
        self.unacknowledged
            .iter()
            .any(|sent| matches!(sent.purpose, Purpose::Send(_)))
    }

    pub fn stop_region_entry(&mut self) {
        self.unacknowledged
            .retain(|sent| matches!(sent.purpose, Purpose::OpenCircuit | Purpose::Send(_)));
    }

    pub fn stop_resending(&mut self, purpose: Purpose) {
        self.unacknowledged.retain(|sent| sent.purpose != purpose);
    }

    pub fn start_pings(&mut self, now: Duration) {
        self.next_ping = Some(now);
        self.ping_if_due(now);
    }

    pub fn send_reliable(
        &mut self,
        message: Message,
        purpose: Purpose,
        now: Duration,
        no_retry_deadline: Option<Duration>,
    ) -> Result<(), Error> {
        let sequence = following(self.last_sequence);
        let mut packet = Packet::new(sequence, message);
        packet.reliable = true;
        self.outbox.push_back(packet.encode()?);
        packet.resent = true;
        self.unacknowledged.push_back(Unacknowledged {
            sequence,
            purpose,
            resend: if no_retry_deadline.is_some() {
                None
            } else {
                Some(packet.encode()?)
            },
            resends: 0,
            due: no_retry_deadline.unwrap_or_else(|| now + self.resend_delay()),
        });
        self.last_sequence = sequence;
        Ok(())
    }

    pub fn send_unreliable(&mut self, message: Message) {
        let datagram = self.encode_unreliable(message);
        self.outbox.push_back(datagram);
    }

    fn encode_unreliable(&mut self, message: Message) -> Vec<u8> {
        self.last_sequence = following(self.last_sequence);
        Packet::new(self.last_sequence, message)
            .encode()
            .expect("control messages fit one datagram")
    }

    pub fn receive(&mut self, packet: Packet, now: Duration) -> Receipt {
        self.last_heard = now;
        self.received.notice(packet.sequence);
        let mut acknowledged = self.settle(&packet.appended_acks);
        if packet.reliable {
            self.acks.push_back(packet.sequence);
        }
        let new_message = match packet.message {
            Message::PacketAck(acks) => {
                acknowledged.extend(self.settle(&acks));
                None
            }
            Message::StartPingCheck { ping_id, .. } => {
                self.send_unreliable(Message::CompletePingCheck { ping_id });
                None
            }
            Message::CompletePingCheck { ping_id } => {
                self.measure_round_trip(ping_id, now);
                None
            }
            message => self.received.insert(packet.sequence).then_some(message),
        };
        Receipt {
            acknowledged,
            new_message,
        }
    }

    fn measure_round_trip(&mut self, ping_id: u8, now: Duration) {
        if ping_id == self.last_ping
            && let Some(sent) = self.ping_sent.take()
        {
            let sample = now.saturating_sub(sent);
            self.round_trip = Some(match self.round_trip {
                Some(average) => (average * 4 + sample) / 5,
                None => sample,
            });
        }
    }

    fn settle(&mut self, acks: &[u32]) -> Vec<Purpose> {
        acks.iter()
            .filter_map(|ack| {
                let index = self
                    .unacknowledged
                    .iter()
                    .position(|sent| sent.sequence == *ack)?;
                self.unacknowledged.remove(index).map(|sent| sent.purpose)
            })
            .collect()
    }

    pub fn resend_or_abandon(&mut self, now: Duration, expire_sends: bool) -> Vec<Purpose> {
        let delay = self.resend_delay();
        let mut abandoned = Vec::new();
        self.unacknowledged.retain_mut(|sent| {
            if expire_sends && matches!(sent.purpose, Purpose::Send(_)) {
                abandoned.push(sent.purpose);
                return false;
            }
            if sent.due > now {
                return true;
            }
            let Some(resend) = &sent.resend else {
                abandoned.push(sent.purpose);
                return false;
            };
            if sent.resends == MAX_RESENDS {
                abandoned.push(sent.purpose);
                return false;
            }
            sent.resends += 1;
            sent.due = now + delay;
            self.outbox.push_back(resend.clone());
            true
        });
        abandoned
    }

    pub fn ping_if_due(&mut self, now: Duration) {
        if self.next_ping.is_none_or(|due| due > now) {
            return;
        }
        self.last_ping = self.last_ping.wrapping_add(1);
        if self.last_ping % PINGS_PER_SWEEP == PINGS_PER_SWEEP - 1 {
            self.received.sweep();
        }
        let oldest_unacked = self
            .unacknowledged
            .front()
            .map_or(self.last_sequence, |sent| sent.sequence);
        self.send_unreliable(Message::StartPingCheck {
            ping_id: self.last_ping,
            oldest_unacked,
        });
        self.ping_sent = Some(now);
        self.next_ping = Some(now + PING_INTERVAL);
    }

    pub fn deadline(&self) -> Option<Duration> {
        self.unacknowledged
            .iter()
            .map(|sent| sent.due)
            .chain(self.next_ping)
            .min()
    }

    fn resend_delay(&self) -> Duration {
        self.round_trip.map_or(MIN_RESEND_DELAY, |average| {
            (average * ROUND_TRIPS_PER_RESEND).clamp(MIN_RESEND_DELAY, MAX_RESEND_DELAY)
        })
    }

    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        if self.acks.is_empty() {
            return self.outbox.pop_front();
        }
        let count = self.acks.len().min(MAX_ACKS);
        let acks = self.acks.drain(..count).collect();
        Some(self.encode_unreliable(Message::PacketAck(acks)))
    }

    pub fn into_unacknowledged(self) -> impl Iterator<Item = Purpose> {
        self.unacknowledged.into_iter().map(|sent| sent.purpose)
    }
}

fn following(sequence: u32) -> u32 {
    sequence % MAX_SEQUENCE + 1
}

/// The numbering can restart after [`MAX_SEQUENCE`]. Positions keep counting.
///
/// Consecutive packets with a message share one run. Everything else leaves a gap, such as a ping
/// or a lost packet, so runs that no longer matter have to be forgotten.
#[derive(Clone, Debug, Default, PartialEq)]
struct Received {
    newest: Option<i64>,
    run_by_first: BTreeMap<i64, Run>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    last: i64,
    /// Heard from since the last sweep. A repeat counts too.
    recent: bool,
}

impl Received {
    const NUMBERING: i64 = MAX_SEQUENCE as i64 + 1;

    fn insert(&mut self, sequence: u32) -> bool {
        let position = self.position_nearest_newest(sequence);
        let (mut first, mut last) = (position, position);
        if let Some((&before_first, before)) = self.run_by_first.range_mut(..=position).next_back()
        {
            if before.last >= position {
                before.recent = true;
                return false;
            }
            if before.last + 1 == position {
                first = before_first;
            }
        }
        if let Some(after) = self.run_by_first.remove(&(position + 1)) {
            last = after.last;
        }
        self.run_by_first.insert(first, Run { last, recent: true });
        true
    }

    /// Every numbered packet counts. OpenSimulator sends its pings and acknowledgements without a
    /// number, as zero, and those have no place in the order.
    fn notice(&mut self, sequence: u32) {
        if sequence == 0 {
            return;
        }
        let position = self.position_nearest_newest(sequence);
        self.newest = self.newest.max(Some(position));
    }

    fn position_nearest_newest(&self, sequence: u32) -> i64 {
        let sequence = i64::from(sequence);
        let newest = self.newest.unwrap_or(sequence);
        let half = Self::NUMBERING / 2;
        newest + (sequence - newest + half).rem_euclid(Self::NUMBERING) - half
    }

    /// Forgets each run without a packet since the last sweep. A simulator that misses an
    /// acknowledgement repeats the packet within [`MAX_RESEND_DELAY`], and each copy that arrives
    /// keeps its run. The time between sweeps is counted in pings, so it stands still while the
    /// device sleeps and copies wait on the socket.
    fn sweep(&mut self) {
        self.run_by_first
            .retain(|_, run| std::mem::take(&mut run.recent));
    }
}
