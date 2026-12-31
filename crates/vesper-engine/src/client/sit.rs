// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(crate) mod tests;

use super::{Client, SendId, SendKind, lock, lock_owed};
use crate::clock;
use uuid::Uuid;
use vesper_proto::SessionError;

/// Why the region was not asked for a seat. No [`Event::Sat`](crate::Event::Sat) follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SitError {
    NotActive,
    /// Another request to sit or a teleport has not had its result, or the region can still answer
    /// a request to sit that ended without an answer in the last 30 seconds. A late offer starts
    /// that time again.
    Busy,
}

impl std::fmt::Display for SitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotActive => "not in a region",
            Self::Busy => "an earlier request to sit or a teleport is not settled yet",
        })
    }
}

impl std::error::Error for SitError {}

impl Client {
    /// Sits on the object with this ID in the avatar's region, where the object itself puts
    /// people. Exactly one [`Event::Sat`](crate::Event::Sat) follows within ten seconds. If the
    /// avatar already sits there, it follows at once. An avatar who sits elsewhere stands up
    /// first.
    ///
    /// Success means that the region answered with a seat and reported the avatar as attached to
    /// something. [`Seated`](crate::Seated) says whether it named this object.
    ///
    /// Without that proof the result says how far it came. Many regions say nothing about an object
    /// that is unknown or too far away. That ends as
    /// [`SitFailure::NoAnswer`](crate::SitFailure::NoAnswer). After
    /// [`SitFailure::NotShown`](crate::SitFailure::NotShown) she may well be sitting there. For 30
    /// seconds after either, this returns [`SitError::Busy`].
    ///
    /// Asking again later cannot pull her off a seat that the region offered and has not shown. As
    /// long as she may be on one, the region is not asked, and `NotShown` follows at once. If the
    /// region has shown her there by then, success follows at once. If the region had reported her
    /// before and its whole answer was lost, asking again can move her once.
    pub fn sit(&self, object: Uuid) -> Result<SendId, SitError> {
        let mut state = lock(&self.state);
        let request = state
            .session
            .sit(object.into_bytes(), clock::now())
            .map_err(|error| match error {
                SessionError::SitUnderWay | SessionError::TeleportUnderWay => SitError::Busy,
                _ => SitError::NotActive,
            })?;
        lock_owed(&state.owed)
            .sends
            .accepted(request, SendKind::Sit);
        state.flush_and_wake();
        Ok(request)
    }
}
