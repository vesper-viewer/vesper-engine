// SPDX-License-Identifier: MPL-2.0
#[cfg(all(test, feature = "display-names", feature = "region-events"))]
pub(crate) mod tests;

use super::{Event, Message, SendKind, Shared, State, Uuid, lock};
use crate::{
    clock,
    inbox::{self, Directory, Query, Reply, Row, Worker},
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Weak},
    thread,
    time::Duration,
};

#[cfg(feature = "display-names")]
pub(super) use requests::PendingName;
#[cfg(feature = "display-names")]
pub use requests::{AvatarName, DisplayName, NameError};

/// Second Life asks clients to keep requests short and gives no number.
const BATCH: usize = 40;

struct Lookup {
    endpoint: Option<(String, String)>,
    directory: Option<Directory>,
    batch: Vec<Uuid>,
    for_friends: bool,
    limit: Duration,
    during_teleport: bool,
}

enum Answer {
    Rows {
        directory: Directory,
        rows: Vec<Row>,
        asked_at: Duration,
    },
    Failed(Directory),
    NoService,
}

pub(super) fn look_up(
    shared: &Weak<Shared>,
    worker: &Worker,
    mut fetch: impl FnMut(Query<'_>, Duration) -> Option<Reply>,
) {
    let next = || lock(&*shared.upgrade()?).next_lookup(worker);
    let still_wanted = || {
        let shared = shared.upgrade();
        shared.is_some_and(|shared| lock(&shared).inbox.names.is_run_by(worker))
    };
    while let Some(lookup) = next() {
        let answer = catch_unwind(AssertUnwindSafe(|| lookup.ask(&mut fetch, still_wanted)));
        let Some(shared) = shared.upgrade() else {
            return;
        };
        lock(&shared).finish_lookup(worker, lookup, answer.unwrap_or(Answer::NoService));
    }
}

impl Lookup {
    fn ask(
        &self,
        fetch: &mut impl FnMut(Query<'_>, Duration) -> Option<Reply>,
        still_wanted: impl Fn() -> bool,
    ) -> Answer {
        let mut fetch = |query: Query<'_>| fetch(query, self.limit);
        let opened = self.directory.clone().or_else(|| {
            let (origin, seed) = self.endpoint.as_ref()?;
            Directory::open(origin, seed, &mut fetch).filter(|_| still_wanted())
        });
        let Some(directory) = opened else {
            return Answer::NoService;
        };
        let asked_at = clock::now();
        match directory.lookup(&self.batch, &mut fetch) {
            Some(rows) => Answer::Rows {
                directory,
                rows,
                asked_at,
            },
            None => Answer::Failed(directory),
        }
    }
}

impl State {
    pub(super) fn start_lookup(&mut self, shared: &Arc<Shared>) {
        let teleporting = self.session.is_teleporting();
        let wanted = self.inbox.names.unanswered_friends.is_some() || self.has_name_requests();
        let names = &mut self.inbox.names;
        names.waits_for_teleport &= teleporting;
        if names.worker.is_some() || !wanted || names.waits_for_teleport {
            return;
        }
        let worker = Worker::new();
        self.inbox.names.worker = Some(worker.clone());
        let shared = Arc::downgrade(shared);
        let started = thread::Builder::new().spawn(move || look_up(&shared, &worker, inbox::fetch));
        if started.is_err() {
            self.inbox.names.worker = None;
            self.no_name_service();
        }
    }

    fn next_lookup(&mut self, worker: &Worker) -> Option<Lookup> {
        if !self.inbox.names.is_run_by(worker) {
            return None;
        }
        let requested = self.oldest_requested_names();
        let for_friends = requested.is_none();
        let (batch, limit) = requested.unwrap_or_else(|| {
            let friends = self.inbox.names.unanswered_friends.iter().flatten();
            let batch = friends.copied().take(BATCH).collect();
            (batch, crate::REQUEST_TIMEOUT)
        });
        if batch.is_empty() {
            self.inbox.names.worker = None;
            self.fall_back_to_account_names();
            return None;
        }
        Some(Lookup {
            endpoint: self.inbox.origin.clone().zip(self.inbox.seed.clone()),
            directory: self.inbox.names.directory.clone(),
            batch,
            for_friends,
            limit,
            during_teleport: self.session.is_teleporting(),
        })
    }

    fn finish_lookup(&mut self, worker: &Worker, lookup: Lookup, answer: Answer) {
        let teleporting = self.session.is_teleporting();
        let names = &mut self.inbox.names;
        if !names.is_run_by(worker) {
            return;
        }
        let failed = !matches!(answer, Answer::Rows { .. });
        if failed && (lookup.during_teleport || teleporting) {
            names.directory = None;
            if teleporting {
                names.waits_for_teleport = true;
                names.worker = None;
            }
            return;
        }
        let (rows, asked_at) = match answer {
            Answer::NoService if lookup.for_friends => return self.no_name_service(),
            Answer::NoService => {
                names.directory = None;
                return self.refuse_requests();
            }
            Answer::Failed(directory) => {
                names.directory = lookup.for_friends.then_some(directory);
                (Vec::new(), Duration::ZERO)
            }
            Answer::Rows {
                directory,
                rows,
                asked_at,
            } => {
                names.directory = Some(directory);
                (rows, asked_at)
            }
        };
        if let Some(friends) = &mut names.unanswered_friends
            && (lookup.for_friends || !failed)
        {
            friends.retain(|id| !lookup.batch.contains(id));
        }
        for row in &rows {
            if let Some(friend) = self.inbox.name(row.id, row.name.clone())
                && self.inbox.request.is_some()
            {
                _ = self.events.send(Event::FriendChanged(friend));
            }
        }
        self.answer_requests(&lookup.batch, rows, asked_at);
    }

    fn no_name_service(&mut self) {
        self.inbox.names.directory = None;
        self.refuse_requests();
        self.fall_back_to_account_names();
    }

    fn fall_back_to_account_names(&mut self) {
        if self.inbox.names.unanswered_friends.take().is_none() || self.inbox.display_only {
            return;
        }
        for ids in self.inbox.missing().chunks(BATCH) {
            _ = self.send(Message::UuidNameRequest(ids.to_vec()), SendKind::Silent);
        }
        self.flush_and_wake();
    }
}

#[cfg(not(feature = "display-names"))]
impl State {
    fn has_name_requests(&self) -> bool {
        false
    }

    fn oldest_requested_names(&self) -> Option<(Vec<Uuid>, Duration)> {
        None
    }

    fn answer_requests(&self, _: &[Uuid], _: Vec<Row>, _: Duration) {}

    fn refuse_requests(&self) {}
}

#[cfg(feature = "display-names")]
mod requests {
    use super::super::{Client, Owed, SendError, SendId, lock_owed};
    use super::{BATCH, Duration, Event, Row, State, Uuid, lock};
    use crate::clock;
    use std::collections::BTreeMap;

    const _: () = assert!(
        log::STATIC_MAX_LEVEL as usize <= log::LevelFilter::Info as usize,
        "debug and trace logging in the HTTP client would expose names and service addresses"
    );

    const REQUESTED_TIMEOUT: Duration = Duration::from_secs(10);

    /// An avatar's display name and the username of its account. `Debug` hides both.
    #[derive(Clone, PartialEq, Eq)]
    pub struct AvatarName {
        pub display_name: DisplayName,
        /// The username that the name service gave for this avatar ID, whether or not a display
        /// name is set. `None` if it gave no usable one. The engine never makes one up.
        ///
        /// Second Life documents these [formats]. An account with a first and last name has
        /// `first.last`. A newer account with a single name has just `name`, without the last
        /// name `Resident` that older parts of the grid add. Both are in lowercase. OpenSimulator
        /// gives `First Last` instead, and `Name Resident`.
        ///
        /// To compare any of these forms, change both sides the same way: make them lowercase,
        /// turn the space into a period and drop `.resident` from the end.
        ///
        /// The service also gives an older first and last name. They add only capital letters and
        /// the word `Resident`, so the engine leaves them out.
        ///
        /// No two accounts on the same grid share a username, but the owner of an account can
        /// change it. Only the avatar ID is permanent.
        ///
        /// [formats]: https://wiki.secondlife.com/wiki/Category:LSL_Avatar/Name
        pub username: Option<String>,
    }

    impl std::fmt::Debug for AvatarName {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("AvatarName")
                .field("display_name", &self.display_name)
                .field("username", &self.username.as_ref().map(|_| "[hidden]"))
                .finish()
        }
    }

    /// What to call an avatar. `Debug` hides the text.
    #[derive(Clone, PartialEq, Eq)]
    pub enum DisplayName {
        /// The name the avatar chose.
        Chosen(String),
        /// The avatar has not set a display name. The grid shows this name from the account
        /// instead.
        NotSet { account_name: String },
    }

    impl DisplayName {
        /// The name the grid shows, chosen or not.
        pub fn text(&self) -> &str {
            match self {
                Self::Chosen(name) | Self::NotSet { account_name: name } => name,
            }
        }
    }

    impl std::fmt::Debug for DisplayName {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(match self {
                Self::Chosen(_) => "Chosen([hidden])",
                Self::NotSet { .. } => "NotSet([hidden])",
            })
        }
    }

    /// Why a display name request has no name.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NameError {
        /// The name service failed, or gave no usable name for this avatar. Ask again later.
        Unavailable,
        /// The session ended first.
        Closed,
    }

    impl std::fmt::Display for NameError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(match self {
                Self::Unavailable => "The display name is unavailable.",
                Self::Closed => "The session ended before the display name arrived.",
            })
        }
    }

    impl std::error::Error for NameError {}

    pub struct PendingName {
        pub avatar: Uuid,
        pub deadline: Duration,
    }

    impl Client {
        /// Asks for any avatar's display name and username, friend or not. Exactly one
        /// [`Event::DisplayName`] with this ID follows, within a minute. An answer that the grid
        /// lets a client keep is repeated from memory until it expires. A teleport or a slow name
        /// service delays neither chat nor any other event.
        pub fn request_display_name(&self, avatar: Uuid) -> Result<SendId, SendError> {
            let mut state = lock(&self.state);
            let request = state
                .session
                .capability_request()
                .map_err(|_| SendError::NotActive)?;
            let now = clock::now();
            let known = if avatar.is_nil() {
                Some(Err(NameError::Unavailable))
            } else {
                state.inbox.names.known.get(avatar, now).map(Ok)
            };
            if let Some(result) = known {
                _ = state.events.send(Event::DisplayName { request, result });
                return Ok(request);
            }
            let deadline = now + crate::REQUEST_TIMEOUT;
            lock_owed(&state.owed)
                .names
                .insert(request, PendingName { avatar, deadline });
            state.flush_and_wake();
            Ok(request)
        }
    }

    impl Owed {
        pub fn answer_names(
            &mut self,
            answer: impl Fn(&PendingName) -> Option<Result<AvatarName, NameError>>,
        ) {
            self.names.retain(|&request, pending| {
                let Some(result) = answer(pending) else {
                    return true;
                };
                _ = self.events.send(Event::DisplayName { request, result });
                false
            });
        }
    }

    impl State {
        pub(super) fn has_name_requests(&self) -> bool {
            !lock_owed(&self.owed).names.is_empty()
        }

        pub(super) fn oldest_requested_names(&self) -> Option<(Vec<Uuid>, Duration)> {
            let mut batch = Vec::new();
            for pending in lock_owed(&self.owed).names.values() {
                if batch.len() == BATCH {
                    break;
                }
                if !batch.contains(&pending.avatar) {
                    batch.push(pending.avatar);
                }
            }
            (!batch.is_empty()).then_some((batch, REQUESTED_TIMEOUT))
        }

        pub(super) fn answer_requests(
            &mut self,
            batch: &[Uuid],
            rows: Vec<Row>,
            asked_at: Duration,
        ) {
            let now = clock::now();
            let mut found = BTreeMap::new();
            for row in rows {
                let display_name = if row.is_default {
                    DisplayName::NotSet {
                        account_name: row.name,
                    }
                } else {
                    DisplayName::Chosen(row.name)
                };
                let name = AvatarName {
                    display_name,
                    username: row.username,
                };
                let until = asked_at.saturating_add(row.keep_for.unwrap_or_default());
                let known = &mut self.inbox.names.known;
                known.keep(row.id, name.clone(), until, now);
                found.insert(row.id, name);
            }
            lock_owed(&self.owed).answer_names(|pending| {
                batch.contains(&pending.avatar).then(|| {
                    let name = found.get(&pending.avatar).cloned();
                    name.ok_or(NameError::Unavailable)
                })
            });
        }

        pub(super) fn refuse_requests(&mut self) {
            lock_owed(&self.owed).answer_names(|_| Some(Err(NameError::Unavailable)));
        }
    }
}
