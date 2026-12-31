// SPDX-License-Identifier: MPL-2.0

use super::{Connection, Message, Phase, Purpose, Session, Stage};
use crate::{
    ObjectId, SceneObject,
    message::{
        KILL_OBJECT, OBJECT_UPDATE, OBJECT_UPDATE_CACHED, OBJECT_UPDATE_COMPRESSED,
        OBJECT_UPDATE_SHORT, SIT_RESPONSE,
    },
};
use std::time::Duration;

/// Linden Lab requires an `AgentUpdate` "on a regular basis"
/// (<https://wiki.secondlife.com/wiki/AgentUpdate>) and gives no longest pause. One a second is
/// known to be enough.
const UPDATE_INTERVAL: Duration = Duration::from_secs(1);
/// LibreMetaverse's `RegionProtocols.SelfAppearanceSupport`. Without it, a region keeps the
/// avatar's own `AvatarAppearance` to itself
/// (<https://wiki.secondlife.com/wiki/Project_Sunshine-Server_Side_Appearance>).
const SELF_APPEARANCE: u32 = 4;
/// Resent packets, land, wind, clouds, objects, textures and assets, within the limits on
/// <https://wiki.secondlife.com/wiki/AgentThrottle>. OpenSimulator sends its map answers with the
/// land, and a teleport waits for one. What the engine does not use gets the recommended least.
const RATES: [f32; 7] = [
    150_000., 170_000., 10_000., 10_000., 360_000., 10_000., 10_000.,
];

/// What a region was told about the avatar and what it has reported since she entered it. It has
/// only times, counts and yes or no, so it is fit for a log. The counts of reports are packets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AvatarReports {
    /// How long she has been in the region.
    pub since_entry: Duration,
    /// How many `AgentUpdate` messages went out, including those that stand her up.
    pub updates_sent: u32,
    /// How long after she entered the region first described her. None if it has not.
    pub first_reported: Option<Duration>,
    /// How many reports described her.
    pub about_her: u32,
    /// Whether the newest of those has her attached to something, such as a seat.
    pub attached: Option<bool>,
    /// `ObjectUpdate`
    pub full: u32,
    /// `ObjectUpdateCompressed`
    pub compressed: u32,
    /// `ObjectUpdateCached`
    pub cached: u32,
    /// `ImprovedTerseObjectUpdate`. The engine counts these and does not read them.
    pub terse: u32,
    /// `KillObject`
    pub removed: u32,
    /// Any of these, or an offer of a seat, that could not be read.
    pub unreadable: u32,
    /// Datagrams that were no readable packet at all.
    pub undecodable: u32,
    /// How often the region was asked for a seat, without repeats of a lost packet.
    pub seat_requests: u32,
    /// How many `AvatarSitResponse` messages arrived, early or late.
    pub seat_offers: u32,
}

impl std::fmt::Display for AvatarReports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "In the region for {:.1} s. AgentUpdate sent: {}. ",
            self.since_entry.as_secs_f32(),
            self.updates_sent
        )?;
        match self.first_reported {
            None => f.write_str("Own avatar: never reported. ")?,
            Some(after) => write!(
                f,
                "Own avatar: first reported after {:.1} s, {} times, attached: {}. ",
                after.as_secs_f32(),
                self.about_her,
                if self.attached == Some(true) {
                    "yes"
                } else {
                    "no"
                }
            )?,
        }
        write!(
            f,
            "Object reports: {} full, {} compressed, {} cached, {} terse, {} removed, \
             {} unreadable. Undecodable datagrams: {}. Seats: {} requested, {} offered.",
            self.full,
            self.compressed,
            self.cached,
            self.terse,
            self.removed,
            self.unreadable,
            self.undecodable,
            self.seat_requests,
            self.seat_offers
        )
    }
}

/// How one connection gets the region to report the avatar, and what came of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct OwnAvatar {
    pub wanted: bool,
    /// Where she arrived. The region reports her wherever the camera is.
    pub camera: [f32; 3],
    entered: Option<Duration>,
    next_update: Duration,
    reports: AvatarReports,
    newest: Option<i64>,
}

impl OwnAvatar {
    pub fn handshake_flags(&self) -> u32 {
        if self.wanted { SELF_APPEARANCE } else { 0 }
    }

    pub fn hear(&mut self, message: &Message) {
        let reports = &mut self.reports;
        let count = match message {
            Message::ObjectUpdate(_) => &mut reports.full,
            Message::ObjectUpdateCompressed { .. } => &mut reports.compressed,
            Message::ObjectUpdateCached(_) => &mut reports.cached,
            Message::KillObject(_) => &mut reports.removed,
            Message::AvatarSitResponse(_) => &mut reports.seat_offers,
            Message::Unknown { id, .. } => match *id {
                OBJECT_UPDATE_SHORT => &mut reports.terse,
                OBJECT_UPDATE
                | OBJECT_UPDATE_COMPRESSED
                | OBJECT_UPDATE_CACHED
                | KILL_OBJECT
                | SIT_RESPONSE => &mut reports.unreadable,
                _ => return,
            },
            _ => return,
        };
        *count += 1;
    }

    pub fn hear_undecodable(&mut self) {
        self.reports.undecodable += 1;
    }

    pub fn described(&mut self, her: &SceneObject, position: i64, now: Duration) {
        self.reports.about_her += 1;
        let after = now.saturating_sub(self.entered.unwrap_or(now));
        self.reports.first_reported.get_or_insert(after);
        if self.newest <= Some(position) {
            self.newest = Some(position);
            self.reports.attached = Some(her.parent != 0);
        }
    }

    pub fn asked_for_a_seat(&mut self) {
        self.reports.seat_requests += 1;
    }
}

impl Session {
    /// From the next login on, gets each region to report the avatar herself, which
    /// [`sit`](Self::sit) needs. She sends an `AgentUpdate` every second for as long as she is in a
    /// region. Without this she sends none, and Second Life has been seen not to report her.
    pub fn report_own_avatar(&mut self) {
        self.reports_own_avatar = true;
    }

    /// What the region that the avatar is in has reported so far. None outside a region. The counts
    /// start over in the next one.
    pub fn avatar_reports(&self, now: Duration) -> Option<AvatarReports> {
        let own = &self.current()?.own_avatar;
        Some(AvatarReports {
            since_entry: now.saturating_sub(own.entered?),
            ..own.reports
        })
    }
}

impl Phase {
    pub(super) fn update_agents(&mut self, now: Duration) {
        if let Self::Online(online) = self {
            for connection in online.held_mut() {
                connection.update_agent_if_due(now);
            }
        }
    }
}

impl Connection {
    pub(super) fn enter(&mut self, now: Duration) {
        self.stage = Stage::Active;
        self.own_avatar.entered = Some(now);
        self.own_avatar.next_update = now;
        if self.own_avatar.wanted {
            self.send_control(
                Message::AgentThrottle {
                    agent: self.agent,
                    circuit_code: self.circuit_code,
                    rates: RATES,
                },
                Purpose::Other,
                now,
            );
            self.update_agent_if_due(now);
        }
    }

    pub(super) fn next_agent_update(&self) -> Option<Duration> {
        (self.own_avatar.wanted && self.stage == Stage::Active)
            .then_some(self.own_avatar.next_update)
    }

    fn update_agent_if_due(&mut self, now: Duration) {
        if self.next_agent_update().is_some_and(|due| due <= now) {
            self.own_avatar.next_update = now + UPDATE_INTERVAL;
            self.update_agent(0);
        }
    }

    /// Unreliable. The next one makes up for one that is lost.
    pub(super) fn update_agent(&mut self, control_flags: u32) {
        self.own_avatar.reports.updates_sent += 1;
        self.circuit.send_unreliable(Message::AgentUpdate {
            agent: self.agent,
            camera: self.own_avatar.camera,
            control_flags,
        });
    }

    pub(super) fn find_her<'a>(&self, objects: &'a [SceneObject]) -> Option<&'a SceneObject> {
        let me = ObjectId(self.agent.agent_id);
        objects.iter().rfind(|object| object.id == me)
    }
}
