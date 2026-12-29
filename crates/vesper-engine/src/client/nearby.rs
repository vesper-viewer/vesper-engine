// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(crate) mod tests;

use super::{Client, Event, Line, State, lock};
use crate::{Nearby, clock};
use std::time::Duration;
use vesper_proto::{CircuitId, CoarseLocations};

impl Client {
    /// Who is in the avatar's region and roughly where, from the region's latest reports. None
    /// unless the avatar is in a region, as between login and [`Event::Active`]. Asking sends
    /// nothing. Read positions here, because no event tells that someone moved.
    ///
    /// The answer can be ahead of the events the program has read so far. Compare
    /// [`Nearby::region`] with the region you expect.
    pub fn nearby_avatars(&self) -> Option<Nearby> {
        let mut state = lock(&self.state);
        let region = state.session.region()?.to_owned();
        Some(state.residence()?.crowd.snapshot(region))
    }
}

impl State {
    fn residence(&mut self) -> Option<&mut Line> {
        let here = self.session.residence()?;
        self.line_mut(here)
    }

    fn line_mut(&mut self, circuit: CircuitId) -> Option<&mut Line> {
        let mut lines = self.link.as_mut()?.lines.iter_mut();
        lines.find(|line| line.circuit == circuit)
    }

    pub(super) fn hear_locations(
        &mut self,
        circuit: CircuitId,
        order: i64,
        locations: &CoarseLocations,
    ) {
        let admitted = self.session.residence() == Some(circuit);
        if let Some(line) = self.line_mut(circuit) {
            line.crowd.hear(order, locations, admitted, clock::now());
        }
    }

    /// News waits until the avatar is in the region that it is about.
    pub(super) fn tell_who_is_nearby(&mut self) {
        let events = self.events.clone();
        if let Some(line) = self.residence() {
            for news in line.crowd.news.drain(..) {
                _ = events.send(Event::Nearby(news));
            }
        }
    }

    pub(super) fn expire_nearby(&mut self, now: Duration) {
        for line in self.link.iter_mut().flat_map(|link| &mut link.lines) {
            line.crowd.expire(now);
        }
        self.tell_who_is_nearby();
    }

    pub(super) fn nearby_deadline(&self) -> Option<Duration> {
        let lines = self.link.iter().flat_map(|link| &link.lines);
        lines.filter_map(|line| line.crowd.deadline()).min()
    }
}
