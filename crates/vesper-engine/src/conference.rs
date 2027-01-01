// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(crate) mod tests;

use crate::{
    Person,
    inbox::{child, field},
};
use roxmltree::{Document, Node};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

pub(crate) const CAPABILITY: &str = "ChatSessionRequest";

/// The region can repeat an old event under a new number, and few events carry a date.
const REPLAY_WINDOW: Duration = Duration::from_secs(600);
/// The grid can send one line both as an invitation and as a message.
const COPY_WINDOW: Duration = Duration::from_secs(10);

/// News about one conference. `Debug` hides who and where it is, and what was said.
#[derive(Clone, PartialEq, Eq)]
pub struct ConferenceEvent {
    /// A later conference can have the same ID.
    pub conference: Uuid,
    pub news: ConferenceNews,
}

/// What happened in a conference. `Debug` hides speakers and text.
#[derive(Clone, PartialEq, Eq)]
pub enum ConferenceNews {
    /// Someone invites the avatar by saying this. Answer with
    /// [`accept_conference`](crate::Client::accept_conference) or
    /// [`leave_conference`](crate::Client::leave_conference), or do nothing. Another line can
    /// bring another invitation.
    Invited { by: Person, text: String },
    /// This may be a group chat, because the grid did not list the avatar's groups within a minute
    /// or an invitation contradicts the list. It cannot be accepted. An avatar already in leaves.
    Unclear,
    /// The one answer to an accepted invitation.
    Joined(Result<(), JoinError>),
    /// How many others are there, as far as the grid has said. The avatar is not counted. It
    /// follows each successful [`Joined`](Self::Joined) and every later change. None means the
    /// grid has not said, or said something unreadable or doubtful.
    Listeners(Option<usize>),
    /// Why the count is known or not. It follows each successful [`Joined`](Self::Joined), and
    /// comes once more if the first member update arrives after that.
    MemberReport(MemberReport),
    /// Someone else said this. The avatar's own lines are left out.
    Message { from: Person, text: String },
    /// The grid says that something the avatar did here failed, such as passing on a line. It does
    /// not say what, and the avatar may still be there.
    Refused,
    /// The grid closed the conference, or withdrew the invitation. Sending no longer works. A send
    /// under way still gets its own result.
    Ended,
}

/// What the grid said about who is in a conference. `Display` and `Debug` give fixed names and
/// counts only, so you can log them.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MemberReport {
    answer: AnswerReport,
    first_update: Option<UpdateReport>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct AnswerReport {
    agent_info: Option<usize>,
    agents: Option<usize>,
    unreadable: usize,
    other_fields: usize,
    herself: bool,
    left_out: usize,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct UpdateReport {
    agent_updates: Option<usize>,
    updates: Option<usize>,
    entered: usize,
    left: usize,
    contradictory: usize,
    other: usize,
    unreadable: usize,
    other_fields: usize,
    herself: bool,
    left_out: usize,
    repeat: bool,
}

/// Why an accepted invitation did not lead into the conference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinError {
    /// The grid refused or did not answer in time, so it may count the avatar in all the same.
    /// Accept again or leave.
    Unavailable,
    /// The avatar left, the conference closed or the session ended first.
    Closed,
}

impl std::fmt::Debug for ConferenceEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut event = f.debug_struct("ConferenceEvent");
        event.field("news", &self.news).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ConferenceNews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invited { .. } => f.write_str("Invited([hidden])"),
            Self::Unclear => f.write_str("Unclear"),
            Self::Joined(result) => f.debug_tuple("Joined").field(result).finish(),
            Self::Listeners(count) => f.debug_tuple("Listeners").field(count).finish(),
            Self::MemberReport(report) => f.debug_tuple("MemberReport").field(report).finish(),
            Self::Message { .. } => f.write_str("Message([hidden])"),
            Self::Refused => f.write_str("Refused"),
            Self::Ended => f.write_str("Ended"),
        }
    }
}

impl std::fmt::Display for MemberReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let rows = |rows: Option<usize>| rows.map_or("missing".into(), |rows| rows.to_string());
        let included = |who| if who { "included" } else { "missing" };
        let AnswerReport {
            agent_info,
            agents,
            unreadable,
            other_fields,
            herself,
            left_out,
        } = self.answer;
        write!(
            f,
            "Join answer: agent_info {}, agents {}, unreadable {unreadable}, \
             other fields {other_fields}, herself {}, known people left out {left_out}. \
             First member update: ",
            rows(agent_info),
            rows(agents),
            included(herself),
        )?;
        let Some(update) = &self.first_update else {
            return f.write_str("none yet.");
        };
        let UpdateReport {
            agent_updates,
            updates,
            entered,
            left,
            contradictory,
            other,
            unreadable,
            other_fields,
            herself,
            left_out,
            repeat,
        } = *update;
        write!(
            f,
            "agent_updates {}, updates {}, {entered} entered, {left} left, \
             {contradictory} contradictory, {other} other, {unreadable} unreadable, \
             other fields {other_fields}, herself {}, known people left out {left_out}{}.",
            rows(agent_updates),
            rows(updates),
            included(herself),
            if repeat { ", seen before" } else { "" },
        )
    }
}

impl std::fmt::Debug for MemberReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "The grid did not let the avatar into the conference.",
            Self::Closed => "The conference or the session ended before the avatar was in.",
        })
    }
}

impl std::error::Error for JoinError {}

pub(crate) struct Conferences {
    me: Uuid,
    groups: BTreeSet<Uuid>,
    known: BTreeMap<Uuid, Conference>,
    dated_invitations: BTreeSet<u64>,
    recent: Recent,
    pub news: VecDeque<ConferenceEvent>,
    list: GroupList,
    leaves: VecDeque<Address>,
}

#[derive(Default)]
struct Recent(BTreeMap<u64, Duration>);

impl Recent {
    fn is_repeat(&mut self, event: impl Hash, now: Duration) -> bool {
        self.0.retain(|_, at| *at + REPLAY_WINDOW > now);
        let event = digest(event);
        let repeat = self.0.contains_key(&event);
        self.0.entry(event).or_insert(now);
        repeat
    }
}

#[derive(Clone)]
pub(crate) struct Attempt(Arc<()>);

impl PartialEq for Attempt {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct NotInvited;

pub(crate) enum Answer {
    Admitted(MemberList),
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub conference: Uuid,
    pub inviter: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupList {
    Unneeded,
    Wanted,
    Asked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Leave(Address),
    GroupList,
}

struct Conference {
    inviter: Uuid,
    /// Everyone who seemed to be there before she joined.
    seen: BTreeSet<Uuid>,
    stage: Stage,
    join_requested: bool,
    lines: VecDeque<(Duration, Path, u64)>,
}

enum Stage {
    Unsorted {
        until: Duration,
        asked: bool,
        lines: Vec<(Person, String)>,
        from_group: bool,
    },
    Invited,
    Joining {
        attempt: Attempt,
        roster: Roster,
        heard: Vec<(Person, String)>,
    },
    Joined(Roster),
    LeftWhileJoining {
        attempt: Attempt,
        invited_again: Vec<Invitation>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Path {
    Invitation,
    Message,
}

pub(crate) struct Invitation {
    conference: Uuid,
    from: Person,
    text: String,
    timestamp: Option<String>,
    from_group: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Presence {
    Here,
    Gone,
    Doubtful,
}

/// The members in the answer to an accept.
#[derive(Default)]
pub(crate) struct MemberList {
    people: BTreeSet<Uuid>,
    /// It has an entry for someone without a readable ID.
    unnamed: bool,
    report: AnswerReport,
}

#[derive(Default)]
struct MemberUpdate {
    changes: BTreeMap<Uuid, Presence>,
    /// Named without a readable word on whether they came or went.
    mentioned: BTreeSet<Uuid>,
    report: UpdateReport,
}

#[derive(Default)]
struct Roster {
    me: Uuid,
    seen: BTreeSet<Uuid>,
    present: BTreeMap<Uuid, Presence>,
    complete: bool,
    unreadable: bool,
    told: Option<Option<usize>>,
    report: MemberReport,
}

impl Roster {
    /// Someone who returns causes the same update as a repeat of an old one.
    fn change(&mut self, update: MemberUpdate, repeat: bool) {
        let MemberUpdate {
            changes,
            mentioned,
            report,
        } = update;
        let readable = report.unreadable == 0;
        self.unreadable |= !readable;
        let unlisted = if self.complete {
            Presence::Gone
        } else {
            Presence::Doubtful
        };
        for (&id, &new) in changes.iter().filter(|_| readable) {
            let known = self.present.entry(id).or_insert(unlisted);
            if *known != new {
                *known = if repeat { Presence::Doubtful } else { new };
            }
        }
        for id in mentioned {
            if self.complete && readable {
                self.present.entry(id).or_insert(Presence::Doubtful);
                continue;
            }
            self.seen.insert(id);
            if let Some(gone @ Presence::Gone) = self.present.get_mut(&id) {
                *gone = Presence::Doubtful;
            }
        }
        let enters = |id: &Uuid| changes.get(id) == Some(&Presence::Here);
        let known = self.present.keys().chain(&self.seen);
        let left_out: BTreeSet<_> = known
            .filter(|id| self.is_expected(id) && !enters(id))
            .collect();
        let left_out = left_out.len();
        // An update can also report a few changes, so it must look like the whole list.
        let whole = changes.len() > 1 && enters(&self.me) && changes.keys().all(enters);
        self.complete |= readable && !repeat && whole && left_out == 0;
        self.report.first_update.get_or_insert(UpdateReport {
            herself: enters(&self.me),
            left_out,
            repeat,
            ..report
        });
    }

    fn is_expected(&self, id: &Uuid) -> bool {
        *id != self.me && self.present.get(id) != Some(&Presence::Gone)
    }

    fn spoke(&mut self, id: Uuid) {
        let known = self.present.entry(id).or_insert(Presence::Here);
        if *known == Presence::Doubtful {
            *known = Presence::Here;
        }
    }

    /// The grid may have made this list before the latest changes, so nobody who entered or spoke
    /// since she asked to join shows that it is partial.
    fn start_from(&mut self, list: MemberList) {
        let MemberList {
            people,
            unnamed,
            report,
        } = list;
        self.unreadable |= unnamed;
        for &id in &people {
            self.present.entry(id).or_insert(Presence::Here);
        }
        let seen = self.seen.iter().filter(|id| self.is_expected(id));
        let left_out = seen.filter(|id| !people.contains(id)).count();
        let others = people.iter().any(|id| *id != self.me);
        self.complete |= report.unreadable == 0 && others && left_out == 0;
        self.report.answer = AnswerReport {
            herself: people.contains(&self.me),
            left_out,
            ..report
        };
    }

    fn news(&mut self) -> Option<ConferenceNews> {
        let others = |wanted| {
            let others = self.present.iter().filter(|(id, _)| **id != self.me);
            others.filter(|(_, presence)| **presence == wanted).count()
        };
        let sure = self.complete && !self.unreadable && others(Presence::Doubtful) == 0;
        let count = sure.then(|| others(Presence::Here));
        (self.told.replace(count) != Some(count)).then_some(ConferenceNews::Listeners(count))
    }
}

impl Conference {
    /// A repeat may be old, so it takes nobody away.
    fn saw(&mut self, changes: BTreeMap<Uuid, Presence>, repeat: bool) {
        for (id, presence) in changes {
            if presence != Presence::Gone {
                self.seen.insert(id);
            } else if !repeat {
                self.seen.remove(&id);
            }
        }
    }

    fn is_copy_from_other_path(
        &mut self,
        path: Path,
        from: &Person,
        text: &str,
        now: Duration,
    ) -> bool {
        let line = digest((from.id, text));
        self.lines.retain(|(at, ..)| *at + COPY_WINDOW > now);
        let copy = |(_, other, seen): &_| *other != path && *seen == line;
        if let Some(index) = self.lines.iter().position(copy) {
            self.lines.remove(index);
            return true;
        }
        self.lines.push_back((now, path, line));
        false
    }
}

fn digest(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Conferences {
    pub fn new(me: Uuid) -> Self {
        Self {
            me,
            groups: BTreeSet::new(),
            known: BTreeMap::new(),
            dated_invitations: BTreeSet::new(),
            recent: Recent::default(),
            news: VecDeque::new(),
            list: GroupList::Unneeded,
            leaves: VecDeque::new(),
        }
    }

    pub fn handle(&mut self, name: &str, body: Node<'_, '_>, now: Duration) {
        match name {
            "ChatterBoxInvitation" => {
                if let Some(invitation) = Invitation::read(body) {
                    self.invited(invitation, now);
                }
            }
            "AgentGroupDataUpdate" => self.learn_groups(body),
            "ChatterBoxSessionAgentListUpdates" => {
                if let Some(conference) = field(body, "session_id").and_then(id) {
                    self.roster_changed(conference, MemberUpdate::read(body), now);
                }
            }
            "ForceCloseChatterBoxSession" => {
                let conference = field(body, "session_id").and_then(id);
                let conference = conference.filter(|id| !self.recent.is_repeat((name, id), now));
                if let Some(conference) = conference {
                    self.close(conference, ConferenceNews::Ended);
                }
            }
            "ChatterBoxSessionEventReply" => {
                let failed = field(body, "success").is_some_and(|success| !truth(success));
                let conference = field(body, "session_id").and_then(id);
                let joined = conference.and_then(|conference| self.joined(conference));
                if let Some(joined) = joined.filter(|_| failed) {
                    self.tell(joined.conference, ConferenceNews::Refused);
                }
            }
            _ => {}
        }
    }

    fn tell(&mut self, conference: Uuid, news: ConferenceNews) {
        self.news.push_back(ConferenceEvent { conference, news });
    }

    fn invited(&mut self, invitation: Invitation, now: Duration) {
        let conference = invitation.conference;
        if invitation.from.id == self.me || self.groups.contains(&conference) {
            return;
        }
        let dated = invitation.timestamp.as_deref();
        let dated = dated.is_some_and(|time| time != "0");
        let said = (&invitation.text, &invitation.timestamp);
        let from = (invitation.from.id, invitation.from_group);
        let this = digest((conference, from, said));
        let repeat = if dated {
            !self.dated_invitations.insert(this)
        } else {
            self.recent.is_repeat(this, now)
        };
        if repeat {
            return;
        }
        if let Some(entry) = self.known.get_mut(&conference)
            && let Stage::LeftWhileJoining { invited_again, .. } = &mut entry.stage
        {
            if invited_again.is_empty() {
                entry.seen.clear();
            }
            entry.seen.insert(invitation.from.id);
            invited_again.push(invitation);
        } else {
            self.take_in(invitation, now);
        }
    }

    fn take_in(&mut self, invitation: Invitation, now: Duration) {
        let Invitation {
            conference,
            from,
            text,
            from_group,
            ..
        } = invitation;
        let inviter = from.id;
        let entry = self.known.entry(conference).or_insert_with(|| {
            if self.list == GroupList::Unneeded {
                self.list = GroupList::Wanted;
            }
            Conference {
                inviter,
                seen: BTreeSet::new(),
                stage: Stage::Unsorted {
                    until: now + crate::REQUEST_TIMEOUT,
                    asked: false,
                    lines: Vec::new(),
                    from_group: false,
                },
                join_requested: false,
                lines: VecDeque::new(),
            }
        });
        if from_group && !matches!(entry.stage, Stage::Unsorted { .. }) {
            self.withdraw(conference, ConferenceNews::Unclear);
            return;
        }
        if entry.is_copy_from_other_path(Path::Invitation, &from, &text, now) {
            return;
        }
        entry.seen.insert(from.id);
        match &mut entry.stage {
            Stage::Unsorted {
                lines,
                from_group: any,
                ..
            } => {
                lines.push((from, text));
                *any |= from_group;
            }
            Stage::Invited => self.tell(conference, ConferenceNews::Invited { by: from, text }),
            _ => self.said(conference, from, text),
        }
    }

    pub fn heard(&mut self, conference: Uuid, from: Person, text: String, now: Duration) {
        let Some(entry) = self.known.get_mut(&conference) else {
            return;
        };
        if from.id == self.me {
            return;
        }
        entry.seen.insert(from.id);
        let inside = matches!(entry.stage, Stage::Joining { .. } | Stage::Joined(_));
        if inside && !entry.is_copy_from_other_path(Path::Message, &from, &text, now) {
            self.said(conference, from, text);
        }
    }

    fn said(&mut self, conference: Uuid, from: Person, text: String) {
        match self
            .known
            .get_mut(&conference)
            .map(|entry| &mut entry.stage)
        {
            Some(Stage::Joining { roster, heard, .. }) => {
                roster.spoke(from.id);
                heard.push((from, text));
            }
            Some(Stage::Joined(roster)) => {
                roster.spoke(from.id);
                let count = roster.news();
                for news in count
                    .into_iter()
                    .chain([ConferenceNews::Message { from, text }])
                {
                    self.tell(conference, news);
                }
            }
            _ => {}
        }
    }

    fn learn_groups(&mut self, body: Node<'_, '_>) {
        let owner = field(body, "AgentData")
            .and_then(|agents| child(agents, "map"))
            .and_then(|agent| id(field(agent, "AgentID")?));
        let rows = field(body, "GroupData").filter(|rows| rows.has_tag_name("array"));
        let (Some(rows), true) = (rows, owner == Some(self.me)) else {
            return;
        };
        let mut complete = true;
        for row in rows.children().filter(Node::is_element) {
            match field(row, "GroupID").and_then(id) {
                Some(group) => _ = self.groups.insert(group),
                None => complete = false,
            }
        }
        let mistaken: Vec<_> = self.groups.iter().copied().collect();
        for group in mistaken {
            self.withdraw(group, ConferenceNews::Ended);
        }
        if complete {
            self.sort(true, |_, asked| asked);
        }
    }

    fn withdraw(&mut self, conference: Uuid, news: ConferenceNews) {
        let Some(entry) = self.known.get(&conference) else {
            return;
        };
        if entry.join_requested && matches!(entry.stage, Stage::Invited | Stage::Joined(_)) {
            self.leaves.push_back(Address {
                conference,
                inviter: entry.inviter,
            });
        }
        self.close(conference, news);
    }

    pub fn deadline(&self) -> Option<Duration> {
        let waits = self.known.values().filter_map(|entry| match entry.stage {
            Stage::Unsorted { until, .. } => Some(until),
            _ => None,
        });
        waits.min()
    }

    pub fn expire(&mut self, now: Duration) {
        self.sort(false, |until, _| until <= now);
    }

    fn sort(&mut self, listed: bool, due: impl Fn(Duration, bool) -> bool) {
        let mut sorted = Vec::new();
        self.known.retain(|&conference, entry| {
            let Stage::Unsorted {
                until,
                asked,
                lines,
                from_group,
            } = &mut entry.stage
            else {
                return true;
            };
            if !due(*until, *asked) {
                return true;
            }
            let clear = listed && !*from_group;
            if clear {
                let lines = std::mem::take(lines).into_iter();
                let invited = |(by, text)| (conference, ConferenceNews::Invited { by, text });
                sorted.extend(lines.map(invited));
                entry.stage = Stage::Invited;
            } else {
                sorted.push((conference, ConferenceNews::Unclear));
            }
            clear
        });
        for (conference, news) in sorted {
            self.tell(conference, news);
        }
        self.list = match self.asked().max() {
            None => GroupList::Unneeded,
            Some(false) => GroupList::Wanted,
            Some(true) => self.list,
        };
    }

    fn asked(&mut self) -> impl Iterator<Item = &mut bool> {
        let stages = self.known.values_mut().map(|entry| &mut entry.stage);
        stages.filter_map(|stage| match stage {
            Stage::Unsorted { asked, .. } => Some(asked),
            _ => None,
        })
    }

    pub fn next_request(&self) -> Option<Request> {
        let list = (self.list == GroupList::Wanted).then_some(Request::GroupList);
        self.leaves.front().copied().map(Request::Leave).or(list)
    }

    pub fn sent(&mut self, request: Request) {
        match request {
            Request::Leave(_) => _ = self.leaves.pop_front(),
            Request::GroupList => {
                self.list = GroupList::Asked;
                self.asked().for_each(|asked| *asked = true);
            }
        }
    }

    pub fn ask_again_in_new_region(&mut self) {
        if self.list == GroupList::Asked {
            self.list = GroupList::Wanted;
            self.asked().for_each(|asked| *asked = false);
        }
    }

    pub fn accept(&mut self, conference: Uuid) -> Result<Option<Attempt>, NotInvited> {
        let entry = self.known.get_mut(&conference).ok_or(NotInvited)?;
        match &entry.stage {
            Stage::Invited => {
                let attempt = Attempt(Arc::new(()));
                entry.join_requested = true;
                entry.stage = Stage::Joining {
                    attempt: attempt.clone(),
                    roster: Roster {
                        me: self.me,
                        seen: entry.seen.clone(),
                        ..Roster::default()
                    },
                    heard: Vec::new(),
                };
                Ok(Some(attempt))
            }
            Stage::Joining { .. } | Stage::Joined(_) => Ok(None),
            Stage::Unsorted { .. } | Stage::LeftWhileJoining { .. } => Err(NotInvited),
        }
    }

    pub fn is_joining(&self, conference: Uuid, attempt: &Attempt) -> bool {
        let stage = self.known.get(&conference).map(|entry| &entry.stage);
        matches!(stage, Some(Stage::Joining { attempt: current, .. }) if current == attempt)
    }

    pub fn answered(&mut self, conference: Uuid, attempt: &Attempt, answer: Answer, now: Duration) {
        let Some(entry) = self.known.get_mut(&conference) else {
            return;
        };
        let (mut roster, heard) = match &mut entry.stage {
            Stage::LeftWhileJoining {
                attempt: left,
                invited_again,
            } if left == attempt => {
                let inviter = entry.inviter;
                let invited_again = std::mem::take(invited_again);
                let seen = std::mem::take(&mut entry.seen);
                self.known.remove(&conference);
                self.leaves.push_back(Address {
                    conference,
                    inviter,
                });
                for invitation in invited_again {
                    self.take_in(invitation, now);
                }
                if let Some(entry) = self.known.get_mut(&conference) {
                    entry.seen = seen;
                }
                return;
            }
            Stage::Joining {
                attempt: current,
                roster,
                heard,
            } if current == attempt => (std::mem::take(roster), std::mem::take(heard)),
            _ => return,
        };
        let Answer::Admitted(members) = answer else {
            entry.seen = roster.seen;
            entry.saw(roster.present, false);
            entry.stage = Stage::Invited;
            self.tell(
                conference,
                ConferenceNews::Joined(Err(JoinError::Unavailable)),
            );
            return;
        };
        roster.start_from(members);
        let report = roster.report.clone();
        let count = roster.news();
        entry.stage = Stage::Joined(roster);
        self.tell(conference, ConferenceNews::Joined(Ok(())));
        if let Some(count) = count {
            self.tell(conference, count);
        }
        self.tell(conference, ConferenceNews::MemberReport(report));
        for (from, text) in heard {
            self.tell(conference, ConferenceNews::Message { from, text });
        }
    }

    fn roster_changed(&mut self, conference: Uuid, update: MemberUpdate, now: Duration) {
        let repeat = self
            .recent
            .is_repeat((conference, &update.changes, update.report.unreadable), now);
        let Some(entry) = self.known.get_mut(&conference) else {
            return;
        };
        match &mut entry.stage {
            Stage::Unsorted { .. } | Stage::Invited | Stage::LeftWhileJoining { .. } => {
                entry.saw(update.changes, repeat);
                entry.seen.extend(update.mentioned);
            }
            Stage::Joining { roster, .. } => roster.change(update, repeat),
            Stage::Joined(roster) => {
                let first = roster.report.first_update.is_none();
                roster.change(update, repeat);
                let report = first.then(|| ConferenceNews::MemberReport(roster.report.clone()));
                for news in roster.news().into_iter().chain(report) {
                    self.tell(conference, news);
                }
            }
        }
    }

    pub fn joined(&self, conference: Uuid) -> Option<Address> {
        let entry = self.known.get(&conference)?;
        matches!(entry.stage, Stage::Joined(_)).then_some(Address {
            conference,
            inviter: entry.inviter,
        })
    }

    pub fn leave(&mut self, conference: Uuid) -> bool {
        let Some(entry) = self.known.get_mut(&conference) else {
            return false;
        };
        match entry.stage {
            Stage::Unsorted { .. } | Stage::LeftWhileJoining { .. } => return false,
            Stage::Joining { .. } => self.abandon(conference),
            Stage::Invited | Stage::Joined(_) => {
                let inviter = entry.inviter;
                self.known.remove(&conference);
                self.leaves.push_back(Address {
                    conference,
                    inviter,
                });
            }
        }
        true
    }

    fn abandon(&mut self, conference: Uuid) {
        if let Some(entry) = self.known.get_mut(&conference)
            && let Stage::Joining { attempt, .. } = &entry.stage
        {
            entry.stage = Stage::LeftWhileJoining {
                attempt: attempt.clone(),
                invited_again: Vec::new(),
            };
            self.tell(conference, ConferenceNews::Joined(Err(JoinError::Closed)));
        }
    }

    fn close(&mut self, conference: Uuid, news: ConferenceNews) {
        let Some(entry) = self.known.get_mut(&conference) else {
            return;
        };
        match &mut entry.stage {
            Stage::LeftWhileJoining { invited_again, .. } => invited_again.clear(),
            Stage::Joining { .. } => self.abandon(conference),
            Stage::Unsorted { .. } => _ = self.known.remove(&conference),
            Stage::Invited | Stage::Joined(_) => {
                self.known.remove(&conference);
                self.tell(conference, news);
            }
        }
    }

    pub fn leave_all(&mut self) {
        for (&conference, entry) in &self.known {
            if entry.join_requested {
                self.leaves.push_back(Address {
                    conference,
                    inviter: entry.inviter,
                });
            }
        }
    }
}

impl Invitation {
    fn read(body: Node<'_, '_>) -> Option<Self> {
        let params = field(field(body, "instantmessage")?, "message_params")?;
        let text = |name| field(params, name).filter(|value| value.has_tag_name("string"));
        let conference = field(params, "id").and_then(id)?;
        Some(Self {
            conference,
            from: Person {
                id: field(params, "from_id").and_then(id)?,
                name: text("from_name")?.text().unwrap_or_default().to_owned(),
            },
            text: text("message")?.text().unwrap_or_default().to_owned(),
            timestamp: field(params, "data")
                .and_then(|data| field(data, "timestamp")?.text())
                .map(str::to_owned),
            from_group: field(params, "from_group").is_some_and(truth),
        })
    }
}

fn id(value: Node<'_, '_>) -> Option<Uuid> {
    let known = value.has_tag_name("uuid") || value.has_tag_name("string");
    let text = value.text().filter(|_| known)?;
    Uuid::parse_str(text.trim()).ok().filter(|id| !id.is_nil())
}

fn truth(value: Node<'_, '_>) -> bool {
    !matches!(value.text().map(str::trim), None | Some("" | "0" | "false"))
}

fn pairs<'a>(map: Node<'a, 'a>) -> impl Iterator<Item = (Option<&'a str>, Node<'a, 'a>)> {
    let keys = map.children().filter(|node| node.has_tag_name("key"));
    keys.filter_map(|key| Some((key.text(), key.next_sibling_element()?)))
}

fn is_map(value: Node<'_, '_>) -> bool {
    let nodes: Vec<_> = value.children().filter(Node::is_element).collect();
    let mut rows = nodes.chunks(2);
    value.has_tag_name("map")
        && rows.all(|row| matches!(row, [key, value] if key.has_tag_name("key") && !value.has_tag_name("key")))
}

/// A key can name someone even if its value is missing.
fn keys<'a>(map: Node<'a, 'a>) -> impl Iterator<Item = Option<&'a str>> {
    let keys = map.children().filter(|node| node.has_tag_name("key"));
    keys.map(|key| key.text())
}

fn avatar(key: Option<&str>) -> Option<Uuid> {
    Uuid::parse_str(key?).ok().filter(|id| !id.is_nil())
}

impl MemberUpdate {
    /// The grid can give the same changes in both fields. A row can also be about something else,
    /// such as a moderator.
    fn read(body: Node<'_, '_>) -> Self {
        let mut update = Self::default();
        update.report.unreadable = usize::from(!is_map(body));
        for (key, value) in pairs(body) {
            let rows = match key {
                Some("session_id") => continue,
                Some("agent_updates") => &mut update.report.agent_updates,
                Some("updates") => &mut update.report.updates,
                _ => {
                    update.report.other_fields += 1;
                    continue;
                }
            };
            update.report.unreadable += usize::from(!is_map(value));
            if !value.has_tag_name("map") {
                continue;
            }
            *rows = Some(keys(value).count());
            update.mentioned.extend(keys(value).filter_map(avatar));
            let detailed = key == Some("agent_updates");
            for (id, row) in pairs(value) {
                update.read_row(id, row, detailed);
            }
        }
        let report = &mut update.report;
        if (report.agent_updates, report.updates) == (None, None) && report.unreadable == 0 {
            report.unreadable = 1;
        }
        let count = |wanted| update.changes.values().filter(|it| **it == wanted).count();
        if report.unreadable == 0 {
            let changes = &update.changes;
            update.mentioned.retain(|id| !changes.contains_key(id));
        }
        report.entered = count(Presence::Here);
        report.left = count(Presence::Gone);
        report.contradictory = count(Presence::Doubtful);
        update
    }

    fn read_row(&mut self, id: Option<&str>, row: Node<'_, '_>, detailed: bool) {
        let Some(id) = avatar(id) else {
            self.report.unreadable += 1;
            return;
        };
        let transition = match (detailed, is_map(row)) {
            (false, _) => row.text(),
            (true, false) => None,
            (true, true) => {
                let mut rows = pairs(row).filter(|(key, _)| *key == Some("transition"));
                let Some((_, transition)) = rows.next() else {
                    self.report.other += 1;
                    return;
                };
                transition.text().filter(|_| rows.next().is_none())
            }
        };
        let presence = match transition.map(str::trim) {
            Some("ENTER") => Some(Presence::Here),
            Some("LEAVE") => Some(Presence::Gone),
            _ => None,
        };
        let Some(presence) = presence else {
            self.report.unreadable += 1;
            return;
        };
        let known = self.changes.entry(id).or_insert(presence);
        if *known != presence {
            *known = Presence::Doubtful;
        }
    }
}

pub(crate) fn accept_request(conference: Uuid) -> String {
    format!(
        "<llsd><map><key>method</key><string>accept invitation</string>\
         <key>session-id</key><uuid>{conference}</uuid></map></llsd>"
    )
}

pub(crate) fn members(answer: &str) -> MemberList {
    let mut list = MemberList::default();
    let document = Document::parse(answer).ok();
    let map = document
        .as_ref()
        .and_then(|document| child(document.root_element(), "map"));
    let Some(map) = map else {
        list.report.unreadable = 1;
        return list;
    };
    list.report.unreadable = usize::from(!is_map(map));
    for (key, value) in pairs(map) {
        let (rows, ids): (_, Vec<_>) = match (key, value.tag_name().name()) {
            (Some("agent_info"), "map") => {
                list.report.unreadable += usize::from(!is_map(value));
                let ids = keys(value).map(avatar).collect();
                (&mut list.report.agent_info, ids)
            }
            (Some("agents"), "array") => {
                let rows = value.children().filter(Node::is_element);
                (&mut list.report.agents, rows.map(id).collect())
            }
            (Some("agent_info" | "agents"), _) => {
                list.report.unreadable += 1;
                continue;
            }
            _ => {
                list.report.other_fields += 1;
                continue;
            }
        };
        *rows = Some(ids.len());
        let unnamed = ids.iter().filter(|id| id.is_none()).count();
        list.unnamed |= unnamed > 0;
        list.report.unreadable += unnamed;
        list.people.extend(ids.into_iter().flatten());
    }
    list
}
