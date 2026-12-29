// SPDX-License-Identifier: MPL-2.0
use crate::{CloseReason, SendId};
use std::collections::BTreeMap;

/// What the user of a [`Session`](crate::Session) is still owed: one outcome for each accepted
/// send, then one closing event.
///
/// Keep this apart from the session. If the code around the session panics, the session may be
/// half changed and has to be thrown away. [`close`](Self::close) then still names every send
/// without an outcome. `T` is whatever the caller needs to report one.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone, PartialEq))]
pub struct Outcomes<T> {
    pending: BTreeMap<SendId, T>,
    open: bool,
    logging_out: bool,
}

impl<T> Default for Outcomes<T> {
    fn default() -> Self {
        Self {
            pending: BTreeMap::new(),
            open: false,
            logging_out: false,
        }
    }
}

impl<T> Outcomes<T> {
    /// A login succeeded, so one closing event is due. Pass whether logout was already requested.
    pub fn open(&mut self, logging_out: bool) {
        self.open = true;
        self.logging_out = logging_out;
    }

    pub fn log_out(&mut self) {
        self.logging_out = true;
    }

    pub fn accepted(&mut self, id: SendId, detail: T) {
        self.pending.insert(id, detail);
    }

    /// Returns the detail the first time only.
    pub fn settle(&mut self, id: SendId) -> Option<T> {
        self.pending.remove(&id)
    }

    /// Stops waiting and returns the sends that never settled, in the order they were accepted.
    /// None if no closing event is due. Without a reason from the session, the result says whether
    /// a requested logout went unconfirmed or the connection was lost.
    pub fn close(
        &mut self,
        reason: Option<CloseReason>,
    ) -> Option<(BTreeMap<SendId, T>, CloseReason)> {
        if !std::mem::take(&mut self.open) {
            return None;
        }
        let lost = if self.logging_out {
            CloseReason::LogoutUnconfirmed
        } else {
            CloseReason::TimedOut
        };
        Some((std::mem::take(&mut self.pending), reason.unwrap_or(lost)))
    }
}
