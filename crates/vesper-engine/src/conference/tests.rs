// SPDX-License-Identifier: MPL-2.0
use super::*;
use ConferenceNews::{Ended, Invited, Joined, Listeners, MemberReport, Refused, Unclear};

const ME: Uuid = Uuid::from_u128(1);
const BEN: Uuid = Uuid::from_u128(2);
const CAL: Uuid = Uuid::from_u128(3);
const DEE: Uuid = Uuid::from_u128(4);
const ROOM: Uuid = Uuid::from_u128(0xa1);
const GROUP: Uuid = Uuid::from_u128(0xb1);
const SECOND: Duration = Duration::from_secs(1);

pub(crate) fn invitation(conference: Uuid, from: Uuid, text: &str, more: &str) -> String {
    format!(
        "<map><key>session_id</key><uuid>{conference}</uuid><key>instantmessage</key><map>\
         <key>message_params</key><map><key>from_id</key><uuid>{from}</uuid>\
         <key>from_name</key><string>Ben</string><key>id</key><uuid>{conference}</uuid>\
         <key>message</key><string>{text}</string>{more}</map></map></map>"
    )
}

fn at(time: u32) -> String {
    format!("<key>data</key><map><key>timestamp</key><integer>{time}</integer></map>")
}

pub(crate) fn groups(me: Uuid, ids: &[Uuid]) -> String {
    let rows = ids.iter();
    let rows = rows.map(|id| format!("<map><key>GroupID</key><uuid>{id}</uuid></map>"));
    group_rows(me, &rows.collect::<String>())
}

fn group_rows(me: Uuid, rows: &str) -> String {
    format!(
        "<map><key>AgentData</key><array><map><key>AgentID</key><uuid>{me}</uuid></map></array>\
         <key>GroupData</key><array>{rows}</array></map>"
    )
}

pub(crate) fn moves(conference: Uuid, moves: &[(Uuid, &str)]) -> String {
    let rows = moves.iter().map(|(id, transition)| {
        format!(
            "<key>{id}</key><map><key>info</key><map/>\
             <key>transition</key><string>{transition}</string></map>"
        )
    });
    format!(
        "<map><key>session_id</key><string>{conference}</string><key>agent_updates</key>\
         <map>{}</map></map>",
        rows.collect::<String>()
    )
}

pub(crate) fn about(conference: Uuid, more: &str) -> String {
    format!("<map><key>session_id</key><uuid>{conference}</uuid>{more}</map>")
}

fn admit(fields: &str) -> Answer {
    Answer::Admitted(members(&format!("<llsd><map>{fields}</map></llsd>")))
}

struct World {
    known: Conferences,
    reports: Vec<String>,
    now: Duration,
}

impl World {
    fn new() -> Self {
        Self {
            known: Conferences::new(ME),
            reports: Vec::new(),
            now: SECOND,
        }
    }

    fn event(&mut self, name: &str, body: &str) -> Vec<ConferenceNews> {
        let document = Document::parse(body).unwrap();
        self.known.handle(name, document.root_element(), self.now);
        self.news()
    }

    fn news(&mut self) -> Vec<ConferenceNews> {
        let mut news: Vec<_> = self.known.news.drain(..).map(|event| event.news).collect();
        news.retain(|news| match news {
            MemberReport(report) => {
                self.reports.push(report.to_string());
                false
            }
            _ => true,
        });
        news
    }

    fn invited(&mut self, from: Uuid, text: &str) -> Vec<ConferenceNews> {
        self.event("ChatterBoxInvitation", &invitation(ROOM, from, text, ""))
    }

    fn ask(&mut self) {
        if self.known.list == GroupList::Wanted {
            self.known.sent(Request::GroupList);
        }
    }

    fn list(&mut self, ids: &[Uuid]) -> Vec<ConferenceNews> {
        self.ask();
        self.unasked_list(ids)
    }

    fn unasked_list(&mut self, ids: &[Uuid]) -> Vec<ConferenceNews> {
        self.event("AgentGroupDataUpdate", &groups(ME, ids))
    }

    fn moved(&mut self, list: &[(Uuid, &str)]) -> Vec<ConferenceNews> {
        self.event("ChatterBoxSessionAgentListUpdates", &moves(ROOM, list))
    }

    fn hear(&mut self, from: Uuid, text: &str) -> Vec<ConferenceNews> {
        self.known.heard(ROOM, person(from), text.into(), self.now);
        self.news()
    }

    fn accept(&mut self) -> Attempt {
        let accepted = self.known.accept(ROOM);
        accepted.ok().flatten().expect("an open invitation")
    }

    fn admitted(&mut self, attempt: &Attempt, members: Option<&[Uuid]>) -> Vec<ConferenceNews> {
        let rows = members.map(|members| {
            let rows = members.iter().map(|id| format!("<uuid>{id}</uuid>"));
            format!(
                "<key>agents</key><array>{}</array>",
                rows.collect::<String>()
            )
        });
        self.answer(attempt, admit(&rows.unwrap_or_default()))
    }

    fn answer(&mut self, attempt: &Attempt, answer: Answer) -> Vec<ConferenceNews> {
        self.known.answered(ROOM, attempt, answer, self.now);
        self.news()
    }

    fn is_open(&mut self) -> bool {
        self.known.accept(ROOM).is_ok()
    }

    fn joined(members: Option<&[Uuid]>) -> Self {
        let mut world = Self::new();
        assert_eq!(world.invited(BEN, "first"), []);
        assert_eq!(world.list(&[]), [invited(BEN, "first")]);
        let attempt = world.accept();
        let count = members.map(|members| members.len() - 1);
        let news = world.admitted(&attempt, members);
        assert_eq!(news, [Joined(Ok(())), Listeners(count)]);
        world.now += COPY_WINDOW;
        world
    }

    fn invited_and_sorted() -> Self {
        let mut world = Self::new();
        world.invited(BEN, "come");
        world.list(&[]);
        world
    }

    fn leaves(&mut self) -> Vec<Uuid> {
        let leaves = self.known.leaves.drain(..);
        leaves.map(|leave| leave.conference).collect()
    }
}

fn person(id: Uuid) -> Person {
    Person {
        id,
        name: "Ben".into(),
    }
}

fn invited(by: Uuid, text: &str) -> ConferenceNews {
    Invited {
        by: person(by),
        text: text.into(),
    }
}

fn said(from: Uuid, text: &str) -> ConferenceNews {
    ConferenceNews::Message {
        from: person(from),
        text: text.into(),
    }
}

#[test]
fn an_invitation_waits_for_the_group_list() {
    let mut world = World::new();
    assert_eq!(world.invited(BEN, "come"), []);
    assert_eq!(world.known.list, GroupList::Wanted);
    assert_eq!(world.invited(CAL, "yes, come"), []);
    let other = invitation(GROUP, BEN, "group", "");
    world.event("ChatterBoxInvitation", &other);
    world.ask();
    assert_eq!(world.known.next_request(), None, "one request for all");
    assert!(!world.is_open());
    let both = [invited(BEN, "come"), invited(CAL, "yes, come")];
    assert_eq!(world.list(&[GROUP]), both);
    assert_eq!(world.known.list, GroupList::Unneeded);
    assert!(world.is_open());
}

#[test]
fn a_list_from_before_the_invitation_decides_nothing() {
    let mut world = World::new();
    assert_eq!(world.list(&[]), []);
    assert_eq!(world.invited(BEN, "come"), []);
    assert_eq!(
        world.known.deadline(),
        Some(world.now + crate::REQUEST_TIMEOUT)
    );
    world
        .known
        .expire(world.now + crate::REQUEST_TIMEOUT - SECOND);
    assert_eq!(world.news(), []);
    world.known.expire(world.now + crate::REQUEST_TIMEOUT);
    assert_eq!(world.news(), [Unclear]);
    assert!(!world.is_open());
    assert_eq!(world.known.next_request(), None);
    assert_eq!(world.known.deadline(), None);
    assert_eq!(world.list(&[]), [], "a late list changes nothing");
    assert!(!world.is_open());
}

#[test]
fn only_a_list_she_asked_for_after_the_invitation_sorts_it() {
    let mut world = World::new();
    world.invited(BEN, "come");
    assert_eq!(world.unasked_list(&[]), [], "an old list");
    world.ask();
    let later = invitation(GROUP, BEN, "group", "");
    world.event("ChatterBoxInvitation", &later);
    assert_eq!(world.unasked_list(&[]), [invited(BEN, "come")]);
    assert!(world.known.accept(GROUP).is_err());
    assert_eq!(world.known.next_request(), Some(Request::GroupList));
    assert_eq!(world.list(&[GROUP]), []);
    assert_eq!(world.known.next_request(), None);

    world.known.leave(ROOM);
    world.leaves();
    world.invited(CAL, "again");
    world.ask();
    world.known.ask_again_in_new_region();
    assert_eq!(world.unasked_list(&[]), [], "it answers the old region");
    assert_eq!(world.list(&[]), [invited(CAL, "again")]);
}

#[test]
fn a_group_invitation_is_dropped() {
    let mut world = World::new();
    let invite = |more| invitation(GROUP, BEN, "group", more);
    assert_eq!(world.event("ChatterBoxInvitation", &invite("")), []);
    assert_eq!(world.list(&[CAL, GROUP]), []);
    assert_eq!(world.event("ChatterBoxInvitation", &invite(&at(7))), []);
    assert_eq!(world.known.deadline(), None, "she knows this group");
    world
        .known
        .heard(GROUP, person(BEN), "group".into(), world.now);
    assert_eq!(world.news(), []);
    assert!(world.known.accept(GROUP).is_err());
    assert!(!world.known.leave(GROUP));
}

#[test]
fn an_invitation_that_claims_a_group_she_is_not_in_is_unclear() {
    for (flag, news) in [
        ("1", Unclear),
        ("true", Unclear),
        ("0", invited(BEN, "come")),
    ] {
        let mut world = World::new();
        let flag = format!("<key>from_group</key><boolean>{flag}</boolean>");
        world.event(
            "ChatterBoxInvitation",
            &invitation(ROOM, BEN, "come", &flag),
        );
        assert_eq!(world.list(&[]), [news]);
    }
}

#[test]
fn a_later_invitation_that_claims_a_group_closes_the_way_in() {
    let claim = invitation(
        ROOM,
        CAL,
        "come",
        "<key>from_group</key><boolean>1</boolean>",
    );
    let mut world = World::new();
    world.invited(BEN, "come");
    world.list(&[]);
    assert_eq!(world.event("ChatterBoxInvitation", &claim), [Unclear]);
    assert!(!world.is_open());
    assert!(world.leaves().is_empty(), "she was never in");

    let mut world = World::new();
    let plain = |more: &str| invitation(ROOM, BEN, "come", &format!("{more}{}", at(7)));
    world.event("ChatterBoxInvitation", &plain(""));
    world.list(&[]);
    let same = plain("<key>from_group</key><boolean>1</boolean>");
    assert_eq!(world.event("ChatterBoxInvitation", &same), [Unclear]);

    let mut world = World::joined(None);
    assert_eq!(world.event("ChatterBoxInvitation", &claim), [Unclear]);
    assert!(world.known.joined(ROOM).is_none());
    assert_eq!(world.leaves(), [ROOM]);
}

#[test]
fn an_unreadable_or_foreign_group_list_does_not_count() {
    let missing = format!(
        "<map><key>AgentData</key><array><map><key>AgentID</key><uuid>{ME}</uuid></map></array></map>"
    );
    for list in [
        groups(BEN, &[]),
        missing,
        group_rows(ME, "<map><key>GroupID</key><uuid>x</uuid></map>"),
        group_rows(ME, "<map/>"),
        "<map/>".into(),
        "<array/>".into(),
    ] {
        let mut world = World::new();
        world.invited(BEN, "come");
        world.ask();
        assert_eq!(world.event("AgentGroupDataUpdate", &list), [], "{list}");
        assert!(!world.is_open());
    }
    let mut world = World::new();
    let row = format!("<map/><map><key>GroupID</key><uuid>{ROOM}</uuid></map>");
    world.event("AgentGroupDataUpdate", &group_rows(ME, &row));
    world.invited(BEN, "come");
    assert_eq!(world.known.deadline(), None, "a readable row still counts");
}

#[test]
fn a_conference_that_turns_out_to_be_a_group_is_left() {
    let mut world = World::joined(None);
    assert_eq!(world.list(&[ROOM]), [Ended]);
    assert_eq!(world.leaves(), [ROOM]);
    assert_eq!(world.invited(BEN, "again"), []);

    let mut world = World::new();
    world.invited(BEN, "come");
    world.list(&[]);
    let attempt = world.accept();
    assert_eq!(world.list(&[ROOM]), [Joined(Err(JoinError::Closed))]);
    assert_eq!(world.admitted(&attempt, None), []);
    assert_eq!(world.leaves(), [ROOM]);
}

#[test]
fn a_repeated_invitation_is_one_invitation_even_after_she_left() {
    let mut world = World::new();
    let first = invitation(ROOM, BEN, "come", &at(7));
    world.event("ChatterBoxInvitation", &first);
    world.event("ChatterBoxInvitation", &first);
    assert_eq!(world.list(&[]), [invited(BEN, "come")]);
    assert_eq!(world.event("ChatterBoxInvitation", &first), []);
    assert!(world.known.leave(ROOM));
    world.now += REPLAY_WINDOW * 100;
    assert_eq!(world.event("ChatterBoxInvitation", &first), []);
    assert_eq!(world.known.deadline(), None);

    let later = invitation(ROOM, BEN, "come", &at(8));
    world.event("ChatterBoxInvitation", &later);
    assert_eq!(world.list(&[]), [invited(BEN, "come")]);
}

#[test]
fn an_undated_invitation_is_forgotten_after_a_while() {
    for undated in ["", &at(0)] {
        let mut world = World::new();
        let invitation = invitation(ROOM, BEN, "come", undated);
        world.event("ChatterBoxInvitation", &invitation);
        world.list(&[]);
        world.known.leave(ROOM);
        world.now += REPLAY_WINDOW - SECOND;
        world.event("ChatterBoxInvitation", &invitation);
        assert_eq!(world.list(&[]), []);
        world.now += SECOND;
        world.event("ChatterBoxInvitation", &invitation);
        assert_eq!(world.list(&[]), [invited(BEN, "come")]);
    }
}

#[test]
fn unreadable_invitations_are_ignored() {
    let good = invitation(ROOM, BEN, "come", "");
    let id = |id: Uuid| format!("<uuid>{id}</uuid>");
    let voice = format!(
        "<map><key>session_id</key>{}<key>voice</key><map/></map>",
        id(ROOM)
    );
    for bad in [
        good.replace(&id(ROOM), "<uuid>x</uuid>"),
        good.replace(&id(ROOM), &id(Uuid::nil())),
        good.replace(&id(BEN), "<integer>5</integer>"),
        good.replace("<key>message</key>", "<key>text</key>"),
        good.replace("<string>come</string>", "<map/>"),
        good.replace("from_name", "name"),
        good.replace("message_params", "params"),
        good.replace(&id(BEN), &id(ME)),
        voice,
    ] {
        let mut world = World::new();
        assert_eq!(world.event("ChatterBoxInvitation", &bad), [], "{bad}");
        assert_eq!(world.known.deadline(), None, "{bad}");
    }
}

#[test]
fn lines_spoken_while_she_joins_follow_her_in() {
    let mut world = World::new();
    world.invited(BEN, "come");
    world.list(&[]);
    assert_eq!(world.hear(BEN, "too early"), []);
    let attempt = world.accept();
    assert_eq!(
        world.known.accept(ROOM).ok().map(|a| a.is_some()),
        Some(false)
    );
    assert_eq!(world.hear(CAL, "hi"), []);
    let news = world.admitted(&attempt, Some(&[ME, BEN]));
    let expected = [Joined(Ok(())), Listeners(Some(2)), said(CAL, "hi")];
    assert_eq!(news, expected);
    assert_eq!(
        world.known.accept(ROOM).ok().map(|a| a.is_some()),
        Some(false)
    );
    assert_eq!(
        world.answer(&attempt, Answer::Unavailable),
        [],
        "one answer"
    );
}

#[test]
fn a_line_that_takes_both_paths_is_heard_once() {
    let mut world = World::joined(Some(&[ME, BEN]));
    assert_eq!(world.invited(BEN, "ha"), [said(BEN, "ha")]);
    assert_eq!(world.hear(BEN, "ha"), [], "the copy");
    assert_eq!(world.hear(BEN, "ha"), [said(BEN, "ha")], "said again");
    assert_eq!(world.hear(BEN, "ha"), [said(BEN, "ha")], "and again");
    assert_eq!(world.hear(CAL, "ha").last(), Some(&said(CAL, "ha")));
    world.now += COPY_WINDOW;
    assert_eq!(world.invited(CAL, "ha"), [said(CAL, "ha")], "much later");
    assert_eq!(world.hear(ME, "mine"), []);
    assert_eq!(world.invited(ME, "mine"), []);
}

#[test]
fn a_failed_accept_leaves_the_invitation_open() {
    let mut world = World::new();
    world.invited(BEN, "come");
    world.list(&[]);
    let first = world.accept();
    assert_eq!(
        world.answer(&first, Answer::Unavailable),
        [Joined(Err(JoinError::Unavailable))]
    );
    let second = world.accept();
    assert_eq!(world.admitted(&first, None), [], "an old answer");
    let news = world.admitted(&second, None);
    assert_eq!(news, [Joined(Ok(())), Listeners(None)]);
}

#[test]
fn leaving_while_joining_waits_for_the_answer_before_it_tells_the_grid() {
    let mut world = World::new();
    world.invited(BEN, "come");
    assert!(!world.known.leave(ROOM), "she was not told about it yet");
    world.list(&[]);
    let attempt = world.accept();
    assert!(world.known.leave(ROOM));
    assert_eq!(world.news(), [Joined(Err(JoinError::Closed))]);
    assert!(world.leaves().is_empty());
    assert!(!world.known.is_joining(ROOM, &attempt) && !world.known.leave(ROOM));
    assert_eq!(world.admitted(&attempt, None), []);
    assert_eq!(world.leaves(), [ROOM]);
    assert_eq!(world.hear(BEN, "still there?"), []);
}

#[test]
fn a_closed_conference_ends_once() {
    let close = |world: &mut World| world.event("ForceCloseChatterBoxSession", &about(ROOM, ""));
    let mut world = World::joined(None);
    assert_eq!(close(&mut world), [Ended]);
    assert_eq!(close(&mut world), []);
    assert_eq!(world.hear(BEN, "late"), []);
    assert!(world.known.joined(ROOM).is_none() && !world.known.leave(ROOM));

    let mut world = World::new();
    world.invited(BEN, "come");
    assert_eq!(close(&mut world), []);
    assert_eq!(world.list(&[]), []);
    world.now += REPLAY_WINDOW;
    world.invited(CAL, "come");
    world.list(&[]);
    assert_eq!(close(&mut world), [Ended]);
    assert!(!world.is_open());
    world.now += REPLAY_WINDOW;
    world.invited(DEE, "come");
    world.list(&[]);
    world.accept();
    assert_eq!(close(&mut world), [Joined(Err(JoinError::Closed))]);
}

#[test]
fn a_repeated_close_does_not_end_the_next_conference() {
    let close = |world: &mut World| world.event("ForceCloseChatterBoxSession", &about(ROOM, ""));
    let mut world = World::joined(None);
    assert_eq!(close(&mut world), [Ended]);
    world.invited(CAL, "again");
    world.list(&[]);
    let attempt = world.accept();
    world.admitted(&attempt, None);
    assert_eq!(close(&mut world), []);
    assert!(world.known.joined(ROOM).is_some());
    world.now += REPLAY_WINDOW;
    assert_eq!(close(&mut world), [Ended]);
}

#[test]
fn a_refusal_is_news_only_while_she_is_there() {
    let reply = |success| {
        about(
            ROOM,
            &format!("<key>success</key><boolean>{success}</boolean>"),
        )
    };
    let mut world = World::joined(None);
    assert_eq!(
        world.event("ChatterBoxSessionEventReply", &reply("0")),
        [Refused]
    );
    assert_eq!(world.event("ChatterBoxSessionEventReply", &reply("1")), []);
    assert_eq!(
        world.event("ChatterBoxSessionEventReply", &about(ROOM, "")),
        []
    );
    world.known.leave(ROOM);
    assert_eq!(world.event("ChatterBoxSessionEventReply", &reply("0")), []);
}

#[test]
fn listeners_are_the_others_who_are_there() {
    let mut world = World::joined(Some(&[ME, BEN, CAL]));
    let batch = [(DEE, "ENTER"), (BEN, "LEAVE")];
    assert_eq!(world.moved(&batch), []);
    assert_eq!(world.moved(&[(DEE, "LEAVE")]), [Listeners(Some(1))]);
    assert_eq!(world.moved(&[(ME, "LEAVE"), (ME, "ENTER")]), []);
    assert_eq!(world.hear(BEN, "late"), [said(BEN, "late")], "he left");
    let ada = Uuid::from_u128(9);
    assert_eq!(world.hear(ada, "hi"), [Listeners(Some(2)), said(ada, "hi")]);
}

#[test]
fn a_repeated_update_never_brings_someone_back() {
    let dee_enters = [(DEE, "ENTER"), (BEN, "LEAVE")];
    let left = || {
        let mut world = World::joined(Some(&[ME, BEN, CAL]));
        assert_eq!(world.moved(&dee_enters), []);
        assert_eq!(world.moved(&dee_enters), [], "nothing new");
        assert_eq!(world.moved(&[(DEE, "LEAVE")]), [Listeners(Some(1))]);
        world
    };
    let mut world = left();
    assert_eq!(world.moved(&dee_enters), [Listeners(None)], "or is she?");
    assert_eq!(world.moved(&[(DEE, "LEAVE")]), []);
    assert_eq!(
        world.hear(DEE, "hi"),
        [Listeners(Some(2)), said(DEE, "hi")],
        "she is"
    );
    let mut world = left();
    world.moved(&dee_enters);
    let other = [(DEE, "LEAVE"), (BEN, "LEAVE")];
    assert_eq!(world.moved(&other), [Listeners(Some(1))], "new and clear");
    let mut world = left();
    world.now += REPLAY_WINDOW;
    assert_eq!(world.moved(&dee_enters), [Listeners(Some(2))], "too late");
}

#[test]
fn a_repeat_from_her_last_visit_does_not_settle_who_is_there() {
    let again = |world: &mut World| {
        world.known.leave(ROOM);
        world.invited(CAL, "again");
        world.list(&[]);
        world.accept()
    };
    for (repeat, news) in [("LEAVE", vec![]), ("ENTER", vec![Listeners(None)])] {
        let mut world = World::joined(Some(&[ME, BEN]));
        world.moved(&[(DEE, "ENTER")]);
        world.moved(&[(DEE, "LEAVE")]);
        let attempt = again(&mut world);
        world.admitted(&attempt, Some(&[ME, BEN, CAL]));
        assert_eq!(world.moved(&[(DEE, repeat)]), news);
    }
    for speaks in [false, true] {
        let mut world = World::joined(Some(&[ME, BEN, CAL]));
        world.moved(&[(BEN, "LEAVE")]);
        let attempt = again(&mut world);
        if speaks {
            world.hear(BEN, "back");
        }
        world.moved(&[(BEN, "LEAVE")]);
        let news = world.admitted(&attempt, Some(&[ME, BEN, CAL]));
        assert_eq!(news[..2], [Joined(Ok(())), Listeners(None)]);
        assert_eq!(news.len(), 2 + usize::from(speaks), "no count follows");
    }
}

#[test]
fn an_update_during_the_accept_beats_the_older_list() {
    let mut world = World::new();
    world.invited(BEN, "come");
    world.list(&[]);
    let attempt = world.accept();
    assert_eq!(world.moved(&[(BEN, "LEAVE")]), []);
    let news = world.admitted(&attempt, Some(&[ME, BEN, CAL]));
    assert_eq!(news, [Joined(Ok(())), Listeners(Some(1))]);
}

const EVERYONE: [(Uuid, &str); 3] = [(ME, "ENTER"), (BEN, "ENTER"), (CAL, "ENTER")];

#[test]
fn an_update_that_names_everyone_is_the_list() {
    let mut world = World::joined(None);
    assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))]);
    assert_eq!(world.moved(&[(CAL, "LEAVE")]), [Listeners(Some(1))]);
    assert_eq!(world.hear(CAL, "late"), [said(CAL, "late")], "he left");
    assert_eq!(world.moved(&[(CAL, "ENTER")]), [Listeners(Some(2))]);
    assert_eq!(world.moved(&[(DEE, "ENTER")]), [Listeners(Some(3))]);
    assert_eq!(world.moved(&EVERYONE), [], "a repeat");
}

#[test]
fn an_update_during_the_accept_can_be_the_list() {
    for members in [None, Some(&[][..]), Some(&[ME]), Some(&[ME, BEN, CAL])] {
        let mut world = World::invited_and_sorted();
        let attempt = world.accept();
        assert_eq!(world.moved(&EVERYONE), []);
        assert_eq!(world.moved(&[(CAL, "LEAVE"), (DEE, "ENTER")]), []);
        assert_eq!(world.moved(&[(DEE, "LEAVE")]), []);
        let news = world.admitted(&attempt, members);
        assert_eq!(news, [Joined(Ok(())), Listeners(Some(1))], "{members:?}");
    }
}

#[test]
fn an_update_that_may_leave_someone_out_is_not_the_list() {
    let entering = |ids: &[Uuid]| ids.iter().map(|id| (*id, "ENTER")).collect::<Vec<_>>();
    for partial in [
        entering(&[ME]),
        entering(&[BEN, CAL]),
        entering(&[ME, CAL]),
        vec![(ME, "LEAVE"), (BEN, "ENTER")],
        vec![(ME, "ENTER"), (BEN, "ENTER"), (DEE, "LEAVE")],
        vec![(ME, "ENTER"), (BEN, "LEAVE")],
    ] {
        let mut world = World::joined(None);
        assert_eq!(world.moved(&partial), [], "{partial:?}");
        assert_eq!(world.moved(&[(DEE, "ENTER")]), [], "{partial:?}");
    }
    let mut world = World::joined(None);
    world.hear(CAL, "hi");
    assert_eq!(world.moved(&entering(&[ME, BEN])), [], "Cal is there too");
    let all = entering(&[ME, BEN, CAL, DEE]);
    assert_eq!(world.moved(&all), [Listeners(Some(3))], "now it is whole");

    let mut world = World::joined(None);
    world.moved(&[(BEN, "LEAVE")]);
    let without_ben = entering(&[ME, CAL]);
    assert_eq!(world.moved(&without_ben), [Listeners(Some(1))], "he left");
}

fn info_row(id: Uuid) -> String {
    format!("<key>{id}</key><map><key>info</key><map/></map>")
}

#[test]
fn someone_named_without_a_transition_may_be_there() {
    let with_info = |list: &[(Uuid, &str)], id| {
        let end = "</map></map>";
        let update = moves(ROOM, list);
        let start = update.strip_suffix(end).unwrap();
        format!("{start}{}{end}", info_row(id))
    };
    let name = "ChatterBoxSessionAgentListUpdates";
    let mut world = World::joined(None);
    assert_eq!(world.event(name, &with_info(&EVERYONE[..2], CAL)), []);
    assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))]);
    assert_eq!(world.event(name, &with_info(&[], CAL)), [], "known");
    assert_eq!(world.event(name, &with_info(&[], DEE)), [Listeners(None)]);
    assert_eq!(world.hear(DEE, "hi")[0], Listeners(Some(3)));

    let mut world = World::invited_and_sorted();
    let attempt = world.accept();
    world.event(name, &with_info(&[], CAL));
    let news = world.admitted(&attempt, Some(&[ME, BEN, CAL]));
    assert_eq!(news, [Joined(Ok(())), Listeners(Some(2))]);
}

#[test]
fn a_list_must_name_everyone_she_heard_of_before_she_joined() {
    let lines = |world: &mut World| _ = world.invited(CAL, "me too");
    let enters = |world: &mut World| _ = world.moved(&[(CAL, "ENTER")]);
    let fails = |world: &mut World| {
        let attempt = world.accept();
        world.hear(CAL, "hi");
        world.answer(&attempt, Answer::Unavailable);
    };
    let muted = |world: &mut World| {
        let update = format!("<key>agent_updates</key><map>{}</map>", info_row(CAL));
        world.event("ChatterBoxSessionAgentListUpdates", &about(ROOM, &update));
    };
    let muted_after_dee = |world: &mut World| {
        let update = format!("<key>agent_updates</key><map>{}</map>", info_row(DEE));
        world.event("ChatterBoxSessionAgentListUpdates", &about(ROOM, &update));
        world.moved(&[(DEE, "LEAVE")]);
        muted(world);
    };
    let speaks = |world: &mut World| assert_eq!(world.hear(CAL, "hi"), [], "not in yet");
    let cut_off = |world: &mut World| {
        let rows = format!("<key>{CAL}</key><string>ENTER</string><key>{BEN}</key>");
        let update = about(ROOM, &format!("<key>updates</key><map>{rows}</map>"));
        world.event("ChatterBoxSessionAgentListUpdates", &update);
    };
    let fails_after_an_odd_update = |world: &mut World| {
        let attempt = world.accept();
        world.moved(&[(CAL, "ENTER"), (BEN, "?")]);
        world.answer(&attempt, Answer::Unavailable);
    };
    let sources: [&dyn Fn(&mut World); 8] = [
        &lines,
        &enters,
        &fails,
        &muted,
        &muted_after_dee,
        &speaks,
        &cut_off,
        &fails_after_an_odd_update,
    ];
    for hears_of_cal in sources {
        let visit = |leaves: bool, members| {
            let mut world = World::invited_and_sorted();
            hears_of_cal(&mut world);
            if leaves {
                world.moved(&[(CAL, "LEAVE")]);
            }
            let attempt = world.accept();
            let news = world.admitted(&attempt, members);
            (world, news[1].clone())
        };
        let (mut world, _) = visit(false, None);
        assert_eq!(world.moved(&EVERYONE[..2]), [], "where is Cal?");
        assert_eq!(visit(false, Some(&[ME, BEN])).1, Listeners(None));
        let (mut world, _) = visit(false, None);
        assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))]);
        let (mut world, _) = visit(true, None);
        assert_eq!(world.moved(&EVERYONE[..2]), [Listeners(Some(1))]);
        assert_eq!(visit(true, Some(&[ME, BEN])).1, Listeners(Some(1)));
    }
}

#[test]
fn an_unreadable_update_before_she_joined_hides_nobody() {
    let mut world = World::invited_and_sorted();
    world.moved(&[(BEN, "LEAVE"), (CAL, "?")]);
    let attempt = world.accept();
    let news = world.admitted(&attempt, Some(&[ME, DEE]));
    assert_eq!(news, [Joined(Ok(())), Listeners(None)]);
}

#[test]
fn someone_named_again_after_leaving_may_be_back() {
    let name = "ChatterBoxSessionAgentListUpdates";
    let info = about(
        ROOM,
        &format!("<key>agent_updates</key><map>{}</map>", info_row(BEN)),
    );
    let mut world = World::joined(None);
    world.moved(&[(BEN, "LEAVE")]);
    world.event(name, &info);
    assert_eq!(world.moved(&[(ME, "ENTER"), (CAL, "ENTER")]), []);
    assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))]);

    let mut world = World::invited_and_sorted();
    let attempt = world.accept();
    world.moved(&[(BEN, "LEAVE")]);
    world.moved(&[(BEN, "ENTER"), (CAL, "?")]);
    world.answer(&attempt, Answer::Unavailable);
    let attempt = world.accept();
    let news = world.admitted(&attempt, Some(&[ME, DEE]));
    assert_eq!(news, [Joined(Ok(())), Listeners(None)]);
}

#[test]
fn a_repeat_before_she_joined_hides_nobody() {
    for (first, then) in [("ENTER", "LEAVE"), ("LEAVE", "ENTER")] {
        let mut world = World::invited_and_sorted();
        for to in [first, then, first] {
            world.moved(&[(CAL, to)]);
        }
        let attempt = world.accept();
        world.admitted(&attempt, None);
        assert_eq!(world.moved(&EVERYONE[..2]), [], "did Cal return?");
    }
}

#[test]
fn names_in_a_partly_unreadable_answer_still_count_against_a_partial_list() {
    for answer in [
        format!(
            "<key>agents</key><array><uuid>{BEN}</uuid><uuid>{CAL}</uuid></array>\
             <key>agent_info</key><array/>"
        ),
        format!("<key>agent_info</key><map><key>{BEN}</key><map/><key>{CAL}</key></map>"),
    ] {
        let mut world = World::invited_and_sorted();
        let attempt = world.accept();
        let news = world.answer(&attempt, admit(&answer));
        assert_eq!(news, [Joined(Ok(())), Listeners(None)], "{answer}");
        assert_eq!(world.moved(&EVERYONE[..2]), [], "{answer}");
        assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))], "{answer}");
    }
}

#[test]
fn an_answer_without_the_inviter_may_leave_others_out_too() {
    let mut world = World::invited_and_sorted();
    let attempt = world.accept();
    let news = world.admitted(&attempt, Some(&[ME, CAL]));
    assert_eq!(news, [Joined(Ok(())), Listeners(None)]);
    assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))]);
}

#[test]
fn a_member_list_in_two_fields_is_one_list() {
    let both = |detailed: &[(Uuid, &str)], short: &[(Uuid, &str)]| {
        let rows = short.iter();
        let rows = rows.map(|(id, to)| format!("<key>{id}</key><string>{to}</string>"));
        let rows = rows.collect::<String>();
        let update = moves(ROOM, detailed);
        let end = update.len() - "</map>".len();
        format!(
            "{}<key>updates</key><map>{rows}</map></map>",
            &update[..end]
        )
    };
    let seen = |detailed: &[_], short: &[_]| {
        let mut world = World::joined(None);
        world.event("ChatterBoxSessionAgentListUpdates", &both(detailed, short))
    };
    assert_eq!(seen(&EVERYONE, &EVERYONE), [Listeners(Some(2))]);
    assert_eq!(seen(&EVERYONE[..2], &EVERYONE), [Listeners(Some(2))]);
    assert_eq!(seen(&EVERYONE, &[]), [Listeners(Some(2))]);
    assert_eq!(seen(&EVERYONE, &[(CAL, "LEAVE")]), [], "contradictory");
    let twice = [EVERYONE[0], EVERYONE[1], EVERYONE[2], EVERYONE[2]];
    assert_eq!(seen(&twice, &[]), [Listeners(Some(2))]);

    let mut world = World::joined(Some(&[ME, BEN, CAL]));
    let doubtful = world.moved(&[(CAL, "ENTER"), (CAL, "LEAVE")]);
    assert_eq!(doubtful, [Listeners(None)]);
    assert_eq!(world.hear(CAL, "hi")[0], Listeners(Some(2)));
}

#[test]
fn a_new_visit_needs_its_own_list() {
    let again = |waits| {
        let mut world = World::joined(None);
        assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))]);
        world.known.leave(ROOM);
        world.now += waits;
        world.invited(BEN, "again");
        world.list(&[]);
        let attempt = world.accept();
        let news = world.admitted(&attempt, None);
        assert_eq!(news, [Joined(Ok(())), Listeners(None)]);
        world
    };
    let more = [&EVERYONE[..], &[(DEE, "ENTER")]].concat();
    assert_eq!(again(SECOND).moved(&more), [Listeners(Some(3))]);
    assert_eq!(again(REPLAY_WINDOW).moved(&EVERYONE), [Listeners(Some(2))]);
    let mut world = again(SECOND);
    assert_eq!(world.moved(&EVERYONE), [], "it may be the old list");
    world.hear(BEN, "hi");
    assert_eq!(world.hear(CAL, "hi"), [said(CAL, "hi")], "still unknown");
    assert!(world.reports.last().unwrap().ends_with(", seen before."));
}

#[test]
fn the_report_counts_what_the_grid_sent() {
    let mut world = World::invited_and_sorted();
    let attempt = world.accept();
    world.answer(&attempt, admit("<key>secret</key><string>secret</string>"));
    let answer = "Join answer: agent_info missing, agents missing, unreadable 0, other fields 1, \
                  herself missing, known people left out 1. First member update: ";
    assert_eq!(world.reports, [format!("{answer}none yet.")]);
    world.moved(&EVERYONE);
    world.moved(&[(CAL, "LEAVE")]);
    let update = "agent_updates 3, updates missing, 3 entered, 0 left, 0 contradictory, 0 other, \
                  0 unreadable, other fields 0, herself included, known people left out 0.";
    assert_eq!(world.reports[1..], [format!("{answer}{update}")]);

    let mut world = World::invited_and_sorted();
    let attempt = world.accept();
    let row = |id: Uuid, row: &str| format!("<key>{id}</key><map>{row}</map>");
    let to = |to: &str| format!("<key>transition</key><string>{to}</string>");
    let rows = [
        row(BEN, &to("LEAVE")),
        row(CAL, &to("secret")),
        row(DEE, "<key>info</key><map/>"),
    ];
    let odd = format!(
        "<key>agent_updates</key><map>{}</map><key>updates</key><array/><key>secret</key><map/>",
        rows.concat()
    );
    world.event("ChatterBoxSessionAgentListUpdates", &about(ROOM, &odd));
    let list = format!(
        "<key>agent_info</key><map><key>{ME}</key><map/><key>secret</key><map/></map>\
         <key>agents</key><string>secret</string>"
    );
    world.answer(&attempt, admit(&list));
    let expected = "Join answer: agent_info 2, agents missing, unreadable 2, other fields 0, \
                    herself included, known people left out 3. First member update: agent_updates 3, \
                    updates missing, 0 entered, 1 left, 0 contradictory, 1 other, 2 unreadable, \
                    other fields 1, herself missing, known people left out 3.";
    assert_eq!(world.reports, [expected]);

    for unreadable in ["not XML", "<llsd><undef/></llsd>"] {
        let mut world = World::invited_and_sorted();
        let attempt = world.accept();
        let news = world.answer(&attempt, Answer::Admitted(members(unreadable)));
        assert_eq!(news, [Joined(Ok(())), Listeners(None)]);
        assert!(world.reports[0].contains("agents missing, unreadable 1, other fields 0"));
        assert_eq!(world.moved(&EVERYONE), [Listeners(Some(2))]);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Accept,
    Fail,
    Answer(&'static [Uuid]),
    OddAnswer,
    AnswerWithSomeoneUnnamed,
    Update(&'static [(Uuid, &'static str)]),
    OddUpdate,
    Mention,
    Line,
    Invitation(Uuid),
    Leave,
}

const STEPS: [Step; 18] = [
    Step::Accept,
    Step::Fail,
    Step::Answer(&[]),
    Step::Answer(&[ME, BEN]),
    Step::Answer(&[ME, BEN, CAL]),
    Step::OddAnswer,
    Step::AnswerWithSomeoneUnnamed,
    Step::Update(&[(CAL, "ENTER")]),
    Step::Update(&[(CAL, "LEAVE")]),
    Step::Update(&[(BEN, "LEAVE")]),
    Step::Update(&[(ME, "ENTER"), (BEN, "ENTER")]),
    Step::Update(&EVERYONE),
    Step::OddUpdate,
    Step::Mention,
    Step::Line,
    Step::Invitation(CAL),
    Step::Invitation(BEN),
    Step::Leave,
];

const STARTS: [&[Step]; 5] = [
    &[],
    &[Step::Accept, Step::Update(&EVERYONE)],
    &[
        Step::Accept,
        Step::Update(&EVERYONE),
        Step::Update(&[(CAL, "LEAVE")]),
    ],
    &[
        Step::Accept,
        Step::Update(&EVERYONE),
        Step::Update(&[(CAL, "LEAVE")]),
        Step::OddUpdate,
    ],
    &[
        Step::Accept,
        Step::Leave,
        Step::Invitation(BEN),
        Step::Update(&[(CAL, "ENTER")]),
    ],
];

/// Everyone the steps show to be there, from the steps alone.
#[derive(Default)]
struct Evidence {
    there: BTreeSet<Uuid>,
    left: BTreeSet<Uuid>,
    left_since_accept: BTreeSet<Uuid>,
}

impl Evidence {
    fn returns(&mut self, id: Uuid) {
        self.left.remove(&id);
        self.left_since_accept.remove(&id);
        self.there.insert(id);
    }

    /// Once she asked to join, a late line or a row about something else brings nobody back.
    fn is_named(&mut self, id: Uuid, asked: bool) {
        if !asked || !self.left.contains(&id) {
            self.returns(id);
        }
    }

    /// The answer can be older than the updates since the accept.
    fn is_listed(&mut self, id: Uuid) {
        if !self.left_since_accept.contains(&id) {
            self.returns(id);
        }
    }

    fn leaves(&mut self, id: Uuid) {
        self.there.remove(&id);
        self.left.insert(id);
        self.left_since_accept.insert(id);
    }
}

/// Plays the steps. None means that the last one is impossible there.
fn play(steps: &[Step], wait: Duration) -> Option<(Option<usize>, usize)> {
    let mut world = World::invited_and_sorted();
    let mut seen = Evidence::default();
    seen.is_named(BEN, false);
    let (mut attempt, mut closing, mut count) = (None, None, None);
    let (mut joined, mut invited) = (false, true);
    for (index, step) in steps.iter().enumerate() {
        world.now += wait;
        let asked = attempt.is_some() || joined;
        let news = match *step {
            Step::Accept if invited && !asked && closing.is_none() => {
                attempt = Some(world.accept());
                seen.left_since_accept.clear();
                Vec::new()
            }
            Step::Fail => {
                let attempt = attempt.take().or_else(|| closing.take())?;
                let mut news = world.answer(&attempt, Answer::Unavailable);
                news.extend(world.list(&[]));
                news
            }
            Step::Answer(members) => {
                members.iter().for_each(|id| seen.is_listed(*id));
                joined = true;
                world.admitted(&attempt.take()?, Some(members))
            }
            Step::OddAnswer => {
                seen.is_listed(CAL);
                joined = true;
                let rows = format!("<key>agent_info</key><map><key>{CAL}</key></map>");
                world.answer(&attempt.take()?, admit(&rows))
            }
            Step::AnswerWithSomeoneUnnamed => {
                [ME, BEN].into_iter().for_each(|id| seen.is_listed(id));
                seen.returns(DEE);
                joined = true;
                let rows = format!("<uuid>{ME}</uuid><uuid>{BEN}</uuid><integer>4</integer>");
                let rows = format!("<key>agents</key><array>{rows}</array>");
                world.answer(&attempt.take()?, admit(&rows))
            }
            Step::Update(changes) => {
                let repeat = wait < REPLAY_WINDOW && steps[..index].contains(step);
                for (id, to) in changes {
                    match *to {
                        "ENTER" => seen.returns(*id),
                        _ if repeat => {}
                        _ => seen.leaves(*id),
                    }
                }
                world.moved(changes)
            }
            Step::OddUpdate => {
                [BEN, CAL].into_iter().for_each(|id| seen.returns(id));
                world.moved(&[(CAL, "ENTER"), (BEN, "?")])
            }
            Step::Mention => {
                seen.is_named(CAL, asked);
                let rows = format!("<key>agent_updates</key><map>{}</map>", info_row(CAL));
                world.event("ChatterBoxSessionAgentListUpdates", &about(ROOM, &rows))
            }
            Step::Line => {
                seen.is_named(CAL, asked);
                world.hear(CAL, "hi")
            }
            Step::Invitation(by) => {
                invited = true;
                seen.is_named(by, asked);
                let mut news = world.invited(by, &format!("come {index}"));
                news.extend(world.list(&[]));
                news
            }
            Step::Leave if invited && closing.is_none() => {
                assert!(world.known.leave(ROOM));
                closing = attempt.take();
                (joined, invited, count) = (false, false, None);
                world.news()
            }
            Step::Accept | Step::Leave => return None,
        };
        if !invited {
            seen = Evidence::default();
        }
        for news in news {
            if let Listeners(now) = news {
                count = now;
            }
        }
    }
    let there = seen.there.iter().filter(|id| **id != ME).count();
    Some((count.filter(|_| joined), there))
}

#[test]
fn no_short_story_ends_with_too_few_people() {
    const STEPS_MORE: usize = 3;
    let waits = [SECOND, REPLAY_WINDOW];
    for (wait, start) in waits
        .into_iter()
        .flat_map(|wait| STARTS.map(|start| (wait, start)))
    {
        let mut counted = 0;
        let mut stories = vec![start.to_vec()];
        while let Some(story) = stories.pop() {
            for step in STEPS {
                let story = [&story[..], &[step]].concat();
                let Some((count, there)) = play(&story, wait) else {
                    continue;
                };
                assert!(count.is_none_or(|count| count >= there), "{story:?}");
                counted += usize::from(count.is_some());
                if story.len() < start.len() + STEPS_MORE {
                    stories.push(story);
                }
            }
        }
        assert!(counted > 0, "nothing was counted");
    }
}

#[test]
fn without_a_list_the_count_stays_unknown() {
    let mut world = World::joined(None);
    assert_eq!(world.moved(&[(DEE, "ENTER")]), []);
    assert_eq!(world.moved(&[(ME, "ENTER"), (BEN, "ENTER")]), []);
}

#[test]
fn an_invitation_during_a_pending_goodbye_is_kept_until_the_grid_answers() {
    for withdrawn in [false, true] {
        let mut world = World::new();
        world.invited(BEN, "first");
        world.list(&[]);
        let attempt = world.accept();
        world.known.leave(ROOM);
        assert_eq!(world.news(), [Joined(Err(JoinError::Closed))]);
        assert_eq!(world.invited(CAL, "again"), []);
        if withdrawn {
            let close = world.event("ForceCloseChatterBoxSession", &about(ROOM, ""));
            assert_eq!(close, []);
        }
        assert_eq!(world.admitted(&attempt, None), []);
        assert_eq!(world.leaves(), [ROOM]);
        let expected: &[_] = if withdrawn {
            &[]
        } else {
            &[invited(CAL, "again")]
        };
        assert_eq!(world.list(&[]), expected);
        assert_eq!(world.is_open(), !withdrawn);
    }
}

#[test]
fn an_unreadable_update_makes_the_count_unknown() {
    let ben = BEN.to_string();
    let good = moves(ROOM, &[(BEN, "LEAVE")]);
    for bad in [
        good.replace("LEAVE", "?"),
        good.replace(
            "</string></map>",
            "</string><key>transition</key><string>ENTER</string></map>",
        ),
        good.replace(&ben, "ben"),
        about(ROOM, ""),
        about(ROOM, "<key>agent_updates</key><array/>"),
        good.replace(&ben, &Uuid::nil().to_string()),
        about(
            ROOM,
            &format!("<key>agent_updates</key><map><key>{ben}</key><string>LEAVE</string></map>"),
        ),
    ] {
        let mut world = World::joined(Some(&[ME, BEN]));
        let news = world.event("ChatterBoxSessionAgentListUpdates", &bad);
        assert_eq!(news, [Listeners(None)], "{bad}");
        assert_eq!(world.moved(&[(BEN, "LEAVE")]), []);
    }
    let cut_off = format!("<key>{CAL}</key></map></map>");
    let cut_off =
        moves(ROOM, &EVERYONE[..2]).replace("</map></map></map>", &format!("</map>{cut_off}"));
    let mut world = World::joined(None);
    let news = world.event("ChatterBoxSessionAgentListUpdates", &cut_off);
    assert_eq!(news, [], "{cut_off}");
    let mut world = World::joined(Some(&[ME, BEN]));
    let muted = format!(
        "<key>agent_updates</key><map><key>{ben}</key><map><key>info</key><map/></map></map>"
    );
    let update = |more: &str| about(ROOM, more);
    assert_eq!(
        world.event("ChatterBoxSessionAgentListUpdates", &update(&muted)),
        []
    );
    let short = format!("<key>updates</key><map><key>{CAL}</key><string>ENTER</string></map>");
    let news = world.event("ChatterBoxSessionAgentListUpdates", &update(&short));
    assert_eq!(news, [Listeners(Some(2))]);
}

#[test]
fn members_come_as_a_map_or_a_list() {
    let others = |fields: &str| {
        let mut world = World::invited_and_sorted();
        let attempt = world.accept();
        let news = world.answer(&attempt, admit(fields));
        let [Joined(Ok(())), Listeners(count)] = news[..] else {
            panic!("{news:?}");
        };
        count
    };
    let map =
        format!("<key>agent_info</key><map><key>{BEN}</key><map/><key>{CAL}</key><map/></map>");
    let list = format!("<key>agents</key><array><uuid>{BEN}</uuid><string>{CAL}</string></array>");
    let cal = CAL.to_string();
    let nil = Uuid::nil().to_string();
    assert_eq!(others(&map), Some(2));
    assert_eq!(others(&list), Some(2));
    assert_eq!(
        others(&format!("<key>agent_info</key><map/>{list}")),
        Some(2)
    );
    let dee = list.replace(&cal, &DEE.to_string());
    assert_eq!(
        others(&(map.clone() + &dee)),
        Some(3),
        "neither hides anyone"
    );
    for partial in [
        String::new(),
        "<key>agent_info</key><map/>".into(),
        "<key>agents</key><array/>".into(),
        "<key>agents</key><map/>".into(),
        format!("<key>agents</key><array><uuid>{ME}</uuid></array>"),
        map.replace(&BEN.to_string(), &ME.to_string()),
        map.replace(&cal, "cal"),
        map.replace(&cal, &nil),
        list.replace(&cal, "cal"),
        map.clone() + &list.replace(&cal, "cal"),
    ] {
        assert_eq!(others(&partial), None, "{partial}");
    }
}

#[test]
fn logout_leaves_wherever_the_grid_may_count_her_in() {
    let leaves = |mut world: World| {
        world.known.leave_all();
        world.leaves()
    };
    let mut world = World::new();
    world.invited(BEN, "come");
    world.list(&[]);
    assert!(leaves(world).is_empty());
    let mut world = World::new();
    world.invited(BEN, "come");
    world.list(&[]);
    let attempt = world.accept();
    world.answer(&attempt, Answer::Unavailable);
    assert_eq!(leaves(world), [ROOM], "the grid may have let her in");
    assert_eq!(leaves(World::joined(None)), [ROOM]);
}

#[test]
fn debug_hides_ids_names_and_text() {
    let mut events = Vec::new();
    for news in [
        invited(BEN, "come"),
        Unclear,
        Joined(Ok(())),
        Joined(Err(JoinError::Unavailable)),
        Listeners(Some(3)),
        MemberReport(Default::default()),
        said(BEN, "come"),
        Refused,
        Ended,
    ] {
        events.push(ConferenceEvent {
            conference: ROOM,
            news,
        });
    }
    let shown = format!("{events:?} {events:#?} {:?}", person(BEN));
    assert!(shown.contains("Unavailable") && shown.contains("Listeners(Some(3))"));
    for secret in ["come", "Ben", &ROOM.to_string(), &BEN.to_string()] {
        assert!(!shown.contains(secret), "{shown}");
    }
}
