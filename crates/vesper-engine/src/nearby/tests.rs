// SPDX-License-Identifier: MPL-2.0
use super::*;

const ME: Uuid = Uuid::from_u128(1);
const ADA: Uuid = Uuid::from_u128(2);
const BEN: Uuid = Uuid::from_u128(3);
const HERE: [u8; 3] = [128, 128, 6];

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

fn report(listed: &[(Uuid, [u8; 3])]) -> CoarseLocations {
    CoarseLocations {
        positions: listed.iter().map(|(_, position)| *position).collect(),
        you: -1,
        prey: -1,
        avatars: listed.iter().map(|(id, _)| id.into_bytes()).collect(),
    }
}

#[cfg(feature = "region-events")]
impl Crowd {
    /// Moves every absence so far into the past.
    pub fn age(&mut self, time: Duration) {
        for other in self.others.values_mut() {
            other.missing_since = other.missing_since.map(|since| since - time);
        }
    }
}

/// One region that reports once a second.
struct Region {
    crowd: Crowd,
    now: Duration,
    reports: i64,
}

impl Region {
    fn empty() -> Self {
        let mut region = Self {
            crowd: Crowd::new(ME),
            now: seconds(100),
            reports: 0,
        };
        assert!(region.crowd.take_news().is_empty());
        region
    }

    fn settled(there: &[Uuid]) -> Self {
        let mut region = Self::empty();
        region.lists_for(11, there);
        region.news();
        region
    }

    fn hears(&mut self, report: &CoarseLocations) {
        self.reports += 1;
        self.crowd.hear(self.reports, report, true, self.now);
    }

    fn lists(&mut self, others: &[Uuid]) {
        let others = others.iter().map(|id| (*id, HERE));
        self.hears(&report(
            &[(ME, HERE)].into_iter().chain(others).collect::<Vec<_>>(),
        ));
    }

    fn lists_for(&mut self, count: u64, others: &[Uuid]) {
        for _ in 0..count {
            self.lists(others);
            self.wait(1);
        }
    }

    fn wait(&mut self, count: u64) {
        self.now += seconds(count);
        self.crowd.expire();
    }

    /// The ID, and whether that avatar just came. None if it left.
    fn news(&mut self) -> Vec<(Uuid, Option<bool>)> {
        let news = self.crowd.take_news().into_iter();
        news.map(|news| match news {
            NearbyEvent::Appeared(avatar) => (avatar.id, Some(avatar.arrived)),
            NearbyEvent::Left(id) => (id, None),
        })
        .collect()
    }

    fn there(&self) -> Vec<Uuid> {
        let others = self.crowd.snapshot(String::new()).others;
        others.into_iter().map(|avatar| avatar.id).collect()
    }
}

fn many(count: u128) -> Vec<Uuid> {
    (0..count).map(|n| Uuid::from_u128(1000 + n)).collect()
}

#[test]
fn positions_are_in_meters_and_an_unusable_height_is_unknown() {
    let mut region = Region::empty();
    region.hears(&report(&[
        (ADA, [0, 255, 1]),
        (ME, [128, 64, 254]),
        (BEN, [10, 20, 0]),
        (Uuid::from_u128(4), [10, 20, 255]),
    ]));
    let nearby = region.crowd.snapshot("Harbor".into());
    let at = |x, y, height| Position { x, y, height };
    assert_eq!(nearby.region, "Harbor");
    assert_eq!(nearby.me, Some(at(128, 64, Some(1016))));
    let positions: Vec<_> = nearby.others.iter().map(|other| other.position).collect();
    assert_eq!(
        positions,
        [at(0, 255, Some(4)), at(10, 20, None), at(10, 20, None)]
    );
}

#[test]
fn whoever_the_first_reports_list_was_there_first() {
    let mut region = Region::empty();
    region.lists(&[ADA]);
    region.wait(9);
    region.lists(&[ADA, BEN]);
    assert_eq!(region.news(), [(ADA, Some(false)), (BEN, Some(false))]);
    region.wait(1);
    let cal = Uuid::from_u128(4);
    region.lists(&[ADA, BEN, cal]);
    assert_eq!(region.news(), [(cal, Some(true))]);
    let others = region.crowd.snapshot(String::new()).others;
    let arrived: Vec<_> = others.iter().map(|other| other.arrived).collect();
    assert_eq!(arrived, [false, false, true]);
}

#[test]
fn whoever_was_listed_before_she_was_admitted_was_there_first() {
    let mut region = Region::empty();
    region.crowd = Crowd::new(ME);
    let early = report(&[(ADA, HERE)]);
    region.crowd.hear(-1, &early, false, seconds(1));
    region.lists(&[ADA, BEN]);
    assert_eq!(region.news(), [(ADA, Some(false)), (BEN, Some(false))]);
    assert_eq!(region.news(), []);
}

#[test]
fn leaving_takes_thirty_seconds_without_being_listed() {
    let mut region = Region::settled(&[ADA, BEN]);
    region.lists_for(30, &[BEN]);
    assert_eq!(region.news(), []);
    region.lists_for(1, &[BEN]);
    assert_eq!(region.news(), [(ADA, None)]);
    assert_eq!(region.there(), [BEN]);
    region.lists(&[ADA, BEN]);
    assert_eq!(region.news(), [(ADA, Some(true))]);
}

#[test]
fn a_short_absence_goes_unnoticed() {
    let mut region = Region::settled(&[ADA, BEN]);
    for _ in 0..3 {
        region.lists_for(30, &[BEN]);
        region.lists(&[ADA, BEN]);
        region.wait(1);
    }
    assert_eq!(region.news(), []);
    assert_eq!(region.there(), [ADA, BEN]);
}

#[test]
fn silence_after_a_partial_report_proves_nothing() {
    let mut region = Region::settled(&[ADA, BEN]);
    region.lists(&[ADA]);
    region.wait(3600);
    assert_eq!(region.news(), []);
    region.lists(&[ADA, BEN]);
    region.wait(0);
    assert_eq!(region.news(), []);

    region.lists(&[ADA]);
    region.wait(30);
    region.lists(&[ADA]);
    region.wait(0);
    assert_eq!(region.news(), [(BEN, None)]);
    assert_eq!(region.there(), [ADA]);
}

#[test]
fn a_waiting_report_is_heard_before_anyone_is_given_up() {
    let mut region = Region::settled(&[ADA]);
    region.lists(&[]);
    region.now += seconds(600);
    region.lists(&[]);
    region.lists(&[ADA]);
    region.wait(0);
    assert_eq!(region.news(), []);
}

#[test]
fn an_overtaken_report_and_a_contradictory_one_change_nothing() {
    let mut region = Region::settled(&[ADA]);
    region.reports += 5;
    region.lists(&[ADA]);
    let old = report(&[(BEN, [1, 1, 1])]);
    region
        .crowd
        .hear(region.reports - 1, &old, true, region.now);
    region.crowd.hear(region.reports, &old, true, region.now);
    let mut unpaired = report(&[(BEN, HERE), (ADA, [9, 9, 9])]);
    unpaired.positions.pop();
    region.hears(&unpaired);
    region.lists_for(40, &[ADA]);
    assert_eq!(region.news(), []);
    assert_eq!(region.there(), [ADA]);
}

#[test]
fn an_avatar_without_an_id_or_listed_twice_is_not_two_people() {
    let mut region = Region::settled(&[]);
    region.lists(&[Uuid::nil(), ADA, ADA]);
    assert_eq!(region.news(), [(ADA, Some(true))]);
    region.hears(&report(&[]));
    assert_eq!(region.there(), [ADA]);
}

#[test]
fn a_list_that_may_be_cut_short_shows_no_arrivals() {
    let crowd = many(60);
    let mut region = Region::settled(&crowd[..59]);
    let next = crowd[59];
    region.lists(&crowd[1..]);
    assert_eq!(region.news(), [(next, Some(false))]);
    region.wait(9);
    region.lists(&[&crowd[..], &[ADA]].concat()[2..]);
    assert_eq!(region.news(), [(ADA, Some(false))]);
    region.wait(10);
    region.lists(&[&crowd[..], &[BEN]].concat()[3..61]);
    assert_eq!(region.news(), [(BEN, Some(true))]);
}

#[test]
fn a_full_region_that_changes_completely_stays_bounded() {
    let crowd = many(254 * 3);
    let mut region = Region::empty();
    for shift in crowd.chunks(254) {
        region.lists(shift);
        assert!(region.crowd.others.len() <= MOST);
        region.wait(1);
    }
    let last: Vec<_> = crowd[254 * 2..].to_vec();
    let there = region.there();
    assert!(last.iter().all(|id| there.contains(id)));
    let news = region.news();
    let left = news.iter().filter(|(_, came)| came.is_none()).count();
    assert_eq!(news.len() - left, crowd.len());
    assert_eq!(crowd.len() - left, there.len());
}

#[test]
fn turnover_before_the_avatar_is_here_is_not_news() {
    let mut region = Region::empty();
    region.crowd = Crowd::new(ME);
    for shift in many(255 * 10).chunks(255) {
        region.lists(shift);
    }
    let there = region.there();
    let news = region.news();
    assert_eq!(news.len(), 255);
    assert!(
        news.iter()
            .zip(there)
            .all(|(news, id)| *news == (id, Some(false)))
    );
}

#[test]
fn debug_output_hides_everyone() {
    let region = Region::settled(&[ADA]);
    let nearby = region.crowd.snapshot("Harbor".into());
    let avatar = nearby.others[0];
    let shown = format!(
        "{nearby:?} {avatar:?} {:?} {:?} {:?}",
        avatar.position,
        NearbyEvent::Appeared(avatar),
        NearbyEvent::Left(ADA)
    );
    assert_eq!(
        shown,
        "Nearby([hidden]) NearbyAvatar([hidden]) Position([hidden]) Appeared([hidden]) \
         Left([hidden])"
    );
}
