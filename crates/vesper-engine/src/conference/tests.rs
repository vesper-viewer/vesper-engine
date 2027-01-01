// SPDX-License-Identifier: MPL-2.0
use super::*;
use ConferenceNews::{Ended, Invited, Joined, Listeners, Refused, Unclear};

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

struct World {
    known: Conferences,
    now: Duration,
}

impl World {
    fn new() -> Self {
        Self {
            known: Conferences::new(ME),
            now: SECOND,
        }
    }

    fn event(&mut self, name: &str, body: &str) -> Vec<ConferenceNews> {
        let document = Document::parse(body).unwrap();
        self.known.handle(name, document.root_element(), self.now);
        self.news()
    }

    fn news(&mut self) -> Vec<ConferenceNews> {
        self.known.news.drain(..).map(|event| event.news).collect()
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
        let members = members.map(<[_]>::to_vec);
        self.answer(attempt, Answer::Admitted { members })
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
        world.admitted(&attempt, Some(&[ME, BEN]));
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

#[test]
fn an_update_that_names_everyone_is_the_list() {
    let everyone = [(ME, "ENTER"), (BEN, "ENTER"), (CAL, "ENTER")];
    let mut world = World::joined(None);
    assert_eq!(world.moved(&everyone), [Listeners(Some(2))]);
    assert_eq!(world.moved(&[(CAL, "LEAVE")]), [Listeners(Some(1))]);
    assert_eq!(world.moved(&[(CAL, "ENTER")]), [Listeners(Some(2))]);
    assert_eq!(world.moved(&[(DEE, "ENTER")]), [Listeners(Some(3))]);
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
    let answer = |body: &str| members(&format!("<llsd><map>{body}</map></llsd>"));
    let map =
        format!("<key>agent_info</key><map><key>{BEN}</key><map/><key>{CAL}</key><map/></map>");
    assert_eq!(answer(&map), Some(vec![BEN, CAL]));
    let list = format!("<key>agents</key><array><uuid>{BEN}</uuid><string>{CAL}</string></array>");
    assert_eq!(answer(&list), Some(vec![BEN, CAL]));
    assert_eq!(answer(&list.replace(&CAL.to_string(), "cal")), None);
    assert_eq!(answer(&map.replace(&CAL.to_string(), "cal")), None);
    let nil = Uuid::nil().to_string();
    assert_eq!(answer(&map.replace(&CAL.to_string(), &nil)), None);
    assert_eq!(answer(""), None);
    assert_eq!(members("<llsd><undef/></llsd>"), None);
    assert_eq!(members("not XML"), None);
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
