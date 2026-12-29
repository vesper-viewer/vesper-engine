// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(super) mod tests;

use super::{Client, Shared, lock};
use crate::{
    events::{self, RegionEvent, Source},
    login,
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Weak,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};
use vesper_proto::CircuitId;

type Work = (Weak<Shared>, ureq::Agent, CircuitId, Source);

impl Client {
    /// Call before logging in to listen to each region's event queue from then on. It uses one
    /// more thread and one HTTP connection for as long as the session lasts. A queue failure
    /// never ends the session.
    pub fn listen_for_region_events(&self) {
        lock(&self.state).listens = true;
    }

    pub(super) fn listener(&self) -> io::Result<Option<Listener>> {
        let listens = lock(&self.state).listens;
        listens.then(Listener::prepare).transpose()
    }
}

pub(super) struct Listener {
    line: Sender<Work>,
    agent: Option<ureq::Agent>,
}

impl Listener {
    pub fn prepare() -> io::Result<Self> {
        let (line, work) = channel();
        thread::Builder::new().spawn(move || run(&work))?;
        Ok(Self { line, agent: None })
    }

    pub fn start(
        mut self,
        shared: &Arc<Shared>,
        circuit: CircuitId,
        source: Source,
    ) -> Option<Self> {
        let agent = login::agent(source.scheme()).ok()?;
        self.agent = Some(agent.clone());
        self.line
            .send((Arc::downgrade(shared), agent, circuit, source))
            .expect("listening thread waiting");
        Some(self)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(agent) = self.agent.take() {
            agent.shutdown();
        }
    }
}

fn run(line: &Receiver<Work>) {
    let Ok((shared, agent, circuit, source)) = line.recv() else {
        return;
    };
    let listening = AssertUnwindSafe(|| {
        events::listen(&agent, &source, line, |batch| {
            if let Some(shared) = shared.upgrade() {
                deliver(&shared, line, circuit, batch);
            }
        });
    });
    if catch_unwind(listening).is_err()
        && let Some(shared) = shared.upgrade()
    {
        let state = lock(&shared);
        if !events::stopped(line) {
            drop(shared.replace_damaged(state));
        }
    }
}

fn deliver(
    shared: &Arc<Shared>,
    line: &Receiver<Work>,
    circuit: CircuitId,
    batch: &[RegionEvent<'_>],
) {
    let mut state = lock(shared);
    #[cfg(test)]
    if state.crash == Some(super::Crash::ListenerUnlocked) {
        drop(state);
        panic!("the test crashes the listening thread");
    }
    #[cfg(feature = "conferences")]
    for event in batch {
        if state.crashed || events::stopped(line) {
            return;
        }
        state.conference_event(event);
    }
    for event in batch {
        if state.crashed || events::stopped(line) {
            return;
        }
        #[cfg(test)]
        state.record(event);
        state.teleport_event(shared, circuit, event);
    }
    #[cfg(feature = "conferences")]
    state.flush_and_wake();
}

impl super::State {
    pub(super) fn stop_listening(&mut self) {
        self.next_listener = None;
        for line in self.link.iter_mut().flat_map(|link| &mut link.lines) {
            line.listener = None;
        }
    }
}
