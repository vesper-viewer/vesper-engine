// SPDX-License-Identifier: MPL-2.0
use super::{Evidence, Outfit, PieceState, Step, Task, Wardrobe};
use crate::inbox::outfit::{Found, SavedPiece};
use std::time::Duration;
use uuid::Uuid;
use vesper_proto::{AnnouncedObject, ItemId, ObjectId, ObjectReport, SceneObject, WearItem};

const SECOND: Duration = Duration::from_secs(1);
const ME: Uuid = Uuid::from_u128(0x11);
const HER_NUMBER: u32 = 900;
const HAT: u128 = 1;
const SCARF: u128 = 2;
const TAIL: u128 = 3;
const LEFT_FOOT: u8 = 7;
const MISSING: PieceState = PieceState::Missing;
const UNKNOWN: PieceState = PieceState::Unknown;
const WORN: PieceState = PieceState::Worn { point: LEFT_FOOT };

pub(crate) fn wear_item(item: Uuid) -> WearItem {
    WearItem {
        item: ItemId(item.into_bytes()),
        flags: 0,
        group_mask: 0,
        everyone_mask: 0,
        next_owner_mask: 0,
        name: "Secret Name".into(),
        description: String::new(),
    }
}

pub(crate) fn saved(items: &[u128]) -> Vec<SavedPiece> {
    let pieces = items.iter().map(|item| {
        let item = Uuid::from_u128(*item);
        SavedPiece {
            item,
            name: "Secret Name".into(),
            found: Found::Item(wear_item(item)),
        }
    });
    pieces.collect()
}

pub(crate) fn avatar(id: Uuid, number: u32) -> SceneObject {
    SceneObject {
        number,
        id: ObjectId(id.into_bytes()),
        parent: 0,
        state: 0,
        item: None,
    }
}

/// The object for an item has a number and an ID made from it.
pub(crate) fn attached(item: u128, parent: u32) -> SceneObject {
    SceneObject {
        number: u32::try_from(item).unwrap() + 100,
        id: ObjectId(Uuid::from_u128(item + 0xb000).into_bytes()),
        parent,
        state: LEFT_FOOT << 4,
        item: Some(ItemId(Uuid::from_u128(item).into_bytes())),
    }
}

struct Scene {
    wardrobe: Wardrobe,
    task: Task,
    now: Duration,
    position: i64,
}

impl Scene {
    fn new(repairs: bool) -> Self {
        let now = SECOND * 1000;
        Self {
            wardrobe: Wardrobe::new(ME),
            task: Task::new(repairs, now),
            now,
            position: 0,
        }
    }

    /// The region reports her with these items on, and the outfit has those.
    fn dressed(repairs: bool, worn: &[u128], outfit: &[u128]) -> Self {
        let mut scene = Self::new(repairs);
        scene.shows(vec![avatar(ME, HER_NUMBER)]);
        scene.shows(
            worn.iter()
                .map(|item| attached(*item, HER_NUMBER))
                .collect(),
        );
        scene.task.saved(Some(saved(outfit)), scene.now);
        scene
    }

    fn hears(&mut self, report: ObjectReport) {
        self.position += 1;
        self.wardrobe.hear(self.position, report, self.now);
    }

    fn shows(&mut self, objects: Vec<SceneObject>) {
        self.hears(ObjectReport::Described(objects));
    }

    fn puts_on(&mut self, item: u128) {
        self.shows(vec![attached(item, HER_NUMBER)]);
    }

    fn takes_off(&mut self, item: u128) {
        self.hears(ObjectReport::Removed(vec![attached(item, 0).number]));
    }

    /// The region's own list of what she wears.
    fn lists(&mut self, items: &[u128]) {
        let ids = items
            .iter()
            .map(|item| ObjectId(Uuid::from_u128(*item).into_bytes()));
        let her = ObjectId(ME.into_bytes());
        self.wardrobe.listed(her, Some(ids.collect()));
    }

    fn step(&mut self) -> Step {
        self.task.step(&mut self.wardrobe, self.now)
    }

    fn waits_for(&mut self, time: Duration) {
        match self.step() {
            Step::Wait(until) => assert_eq!(until.checked_sub(self.now), Some(time)),
            _ => panic!("not waiting"),
        }
    }

    fn asks_for(&mut self, item: u128) {
        match self.step() {
            Step::Wear(wear) => assert_eq!(wear, wear_item(Uuid::from_u128(item))),
            Step::Wait(until) => panic!("waits for {:?}", until - self.now),
            _ => panic!("asks for nothing"),
        }
        self.waits_for(SECOND * 10);
    }

    fn asks_about(&mut self, number: u32) {
        let step = self.wardrobe.wait(self.now, self.now);
        assert!(matches!(step, Step::Describe(numbers) if numbers == [number]));
    }

    fn passes(&mut self, time: Duration) {
        self.now += time;
    }

    fn ends(&mut self) -> Outfit {
        assert!(matches!(self.step(), Step::Done));
        self.task.outfit(&self.wardrobe)
    }

    /// Whether a repair can start now from the last check.
    fn repairs_at_once(&mut self) -> bool {
        let check = self.wardrobe.take_check(self.now);
        let task = check.map(|check| Task::after(check, self.now));
        task.is_some_and(|task| {
            self.task = task;
            true
        })
    }

    /// The items on her and how many seconds after her the region first showed them.
    fn times(&self) -> Vec<(u128, u64)> {
        let worn = self.wardrobe.worn().into_iter();
        worn.map(|worn| (worn.item.unwrap().as_u128(), worn.after.as_secs()))
            .collect()
    }

    fn ends_with(&mut self, states: &[(PieceState, u8)]) -> Evidence {
        let outfit = self.ends();
        let pieces = outfit.pieces.unwrap().into_iter();
        let found: Vec<_> = pieces.map(|piece| (piece.state, piece.asks)).collect();
        assert_eq!(found, states);
        assert!(!outfit.interrupted);
        outfit.evidence
    }
}

#[test]
fn an_outfit_that_is_all_there_is_reported_at_once() {
    let mut scene = Scene::dressed(true, &[HAT, SCARF, TAIL], &[SCARF, HAT]);
    let outfit = scene.ends();
    let pieces = outfit.pieces.unwrap();
    assert_eq!(pieces[0].item, Uuid::from_u128(SCARF));
    assert!(
        pieces
            .iter()
            .all(|piece| piece.state == WORN && piece.asks == 0)
    );
    assert_eq!(outfit.worn.len(), 3, "one of them is not in the outfit");
    assert!(!outfit.evidence.complete);
}

#[test]
fn a_piece_is_missing_only_after_the_region_had_time_to_show_it() {
    let mut scene = Scene::dressed(false, &[HAT], &[HAT, SCARF]);
    scene.waits_for(SECOND * 10);
    scene.passes(SECOND * 8);
    scene.puts_on(TAIL);
    scene.waits_for(SECOND * 5);
    scene.passes(SECOND * 5);
    let evidence = scene.ends_with(&[(WORN, 0), (MISSING, 0)]);
    assert!(evidence.complete && evidence.avatar_reported);

    let mut scene = Scene::dressed(false, &[HAT], &[HAT, SCARF]);
    scene.passes(SECOND * 9);
    scene.waits_for(SECOND);
    scene.puts_on(SCARF);
    scene.ends_with(&[(WORN, 0), (WORN, 0)]);
}

#[test]
fn nothing_is_asked_for_while_pieces_still_arrive() {
    let mut measured = Scene::dressed(true, &[10], &[10, 11, 12, 13, 14, SCARF]);
    for (item, gap) in [(11, 2000), (12, 400), (13, 400), (14, 1200)] {
        measured.passes(Duration::from_millis(gap));
        measured.puts_on(item);
    }
    measured.waits_for(SECOND * 6);
    measured.passes(SECOND * 6);
    measured.asks_for(SCARF);

    let mut slow = Scene::dressed(true, &[10], &[SCARF]);
    for item in 11..30 {
        slow.passes(SECOND * 4);
        slow.puts_on(item);
        assert!(matches!(slow.step(), Step::Wait(_)));
    }
    slow.waits_for(SECOND * 5);
    slow.passes(SECOND * 5);
    slow.asks_for(SCARF);
}

#[test]
fn a_region_that_reports_her_late_gets_the_same_time() {
    let mut scene = Scene::new(true);
    scene.task.saved(Some(saved(&[HAT, SCARF])), scene.now);
    scene.passes(SECOND * 40);
    scene.waits_for(SECOND * 80);
    scene.shows(vec![avatar(ME, HER_NUMBER)]);
    scene.passes(SECOND * 20);
    scene.waits_for(SECOND * 60);
    scene.puts_on(HAT);
    scene.waits_for(SECOND * 5);

    let mut scene = Scene::new(true);
    scene.task.saved(Some(saved(&[HAT, SCARF])), scene.now);
    scene.passes(SECOND * 40);
    scene.shows(vec![avatar(ME, HER_NUMBER), attached(HAT, HER_NUMBER)]);
    scene.waits_for(SECOND * 10);
    scene.passes(SECOND * 10);
    scene.asks_for(SCARF);
}

#[test]
fn a_piece_that_the_region_lists_and_has_not_shown_gets_more_time() {
    let mut scene = Scene::dressed(true, &[HAT], &[HAT, SCARF, TAIL]);
    scene.lists(&[HAT, SCARF]);
    scene.waits_for(SECOND * 60);
    scene.passes(SECOND * 30);
    scene.puts_on(SCARF);
    scene.waits_for(SECOND * 5);
    scene.passes(SECOND * 5);
    scene.asks_for(TAIL);

    let mut never_shown = Scene::dressed(false, &[HAT], &[HAT, SCARF]);
    never_shown.lists(&[HAT, SCARF]);
    never_shown.passes(SECOND * 60);
    never_shown.ends_with(&[(WORN, 0), (MISSING, 0)]);

    let mut listed_after_the_check = checked();
    listed_after_the_check.lists(&[HAT, SCARF]);
    assert!(!listed_after_the_check.repairs_at_once());
}

#[test]
fn the_inventory_can_answer_last() {
    let mut scene = Scene::new(false);
    scene.shows(vec![avatar(ME, HER_NUMBER)]);
    scene.puts_on(HAT);
    scene.waits_for(SECOND * 120);
    scene.passes(SECOND * 58);
    scene.task.saved(Some(saved(&[HAT, SCARF])), scene.now);
    scene.waits_for(SECOND * 5);
    scene.passes(SECOND * 5);
    scene.ends_with(&[(WORN, 0), (MISSING, 0)]);
}

#[test]
fn nothing_is_called_missing_on_thin_evidence() {
    let give_up = |mut scene: Scene| {
        scene.passes(SECOND * 119);
        scene.waits_for(SECOND);
        scene.passes(SECOND);
        let evidence = scene.ends_with(&[(UNKNOWN, 0)]);
        assert!(!evidence.complete);
        evidence
    };
    let mut no_avatar = Scene::new(true);
    no_avatar.puts_on(HAT);
    no_avatar.task.saved(Some(saved(&[SCARF])), no_avatar.now);
    assert!(!give_up(no_avatar).avatar_reported);

    assert!(give_up(Scene::dressed(true, &[], &[SCARF])).avatar_reported);

    let mut unidentified = Scene::dressed(true, &[HAT], &[SCARF]);
    unidentified.shows(vec![SceneObject {
        item: None,
        ..attached(TAIL, HER_NUMBER)
    }]);
    give_up(unidentified);

    let mut unreadable = Scene::dressed(true, &[HAT], &[SCARF]);
    unreadable.hears(ObjectReport::Unreadable);
    assert!(give_up(unreadable).lost_track);

    let mut another_number = Scene::dressed(true, &[HAT], &[SCARF]);
    another_number.shows(vec![avatar(ME, HER_NUMBER + 1)]);
    another_number.shows(vec![attached(HAT, HER_NUMBER + 1)]);
    assert!(give_up(another_number).lost_track);
}

#[test]
fn an_outfit_that_cannot_be_read_still_says_what_she_wears() {
    let mut scene = Scene::new(true);
    scene.shows(vec![avatar(ME, HER_NUMBER)]);
    scene.puts_on(HAT);
    scene.task.saved(None, scene.now);
    scene.waits_for(SECOND * 10);
    scene.passes(SECOND * 10);
    let outfit = scene.ends();
    assert_eq!(outfit.pieces, None);
    assert_eq!(outfit.worn.len(), 1);
    assert!(outfit.evidence.complete);
}

fn mentioned(number: u32, yours: bool) -> ObjectReport {
    ObjectReport::Announced(vec![AnnouncedObject { number, yours }])
}

#[test]
fn an_object_that_was_only_mentioned_is_asked_about_first() {
    let scarf = attached(SCARF, HER_NUMBER);
    let mut scene = Scene::dressed(false, &[HAT], &[HAT, SCARF]);
    scene.hears(mentioned(scarf.number, true));
    let described = |scene: &mut Scene| match scene.step() {
        Step::Describe(numbers) => assert_eq!(numbers, [scarf.number]),
        _ => panic!("nothing to describe"),
    };
    described(&mut scene);
    scene.waits_for(SECOND * 10);
    scene.passes(SECOND * 10);
    described(&mut scene);
    scene.waits_for(SECOND * 10);
    let give_up = scene.now + SECOND * 110;
    scene.shows(vec![scarf.clone()]);
    scene.ends_with(&[(WORN, 0), (WORN, 0)]);

    for (yours, state) in [(true, UNKNOWN), (false, MISSING)] {
        let mut scene = Scene::dressed(false, &[HAT], &[HAT, SCARF]);
        scene.hears(mentioned(scarf.number, yours));
        for _ in 0..2 {
            described(&mut scene);
            scene.passes(SECOND * 10);
        }
        scene.now = give_up;
        let evidence = scene.ends_with(&[(WORN, 0), (state, 0)]);
        assert_eq!(evidence.undescribed, 1);
    }
}

#[test]
fn reports_count_in_the_order_the_region_made_them() {
    let mut wardrobe = Wardrobe::new(ME);
    let mut hear = |position, report| wardrobe.hear(position, report, SECOND);
    let shows = |objects| ObjectReport::Described(objects);
    let hat = attached(HAT, HER_NUMBER);
    let scarf = attached(SCARF, HER_NUMBER);
    hear(5, ObjectReport::Removed(vec![hat.number]));
    hear(2, shows(vec![hat.clone(), scarf.clone()]));
    let (lying, elsewhere) = (10, 11);
    hear(5, shows(vec![attached(lying, 0), attached(elsewhere, 77)]));
    hear(1, shows(vec![avatar(ME, HER_NUMBER)]));
    let earlier = [lying, elsewhere].map(|item| attached(item, HER_NUMBER));
    hear(4, shows(earlier.into()));
    hear(3, shows(vec![attached(TAIL, 77)]));
    hear(4, shows(vec![attached(TAIL, HER_NUMBER)]));
    hear(3, ObjectReport::Removed(vec![attached(TAIL, 0).number]));
    let items =
        |wardrobe: &Wardrobe| -> Vec<u128> { wardrobe.items().keys().map(Uuid::as_u128).collect() };
    assert_eq!(items(&wardrobe), [SCARF, TAIL]);

    let dropped = attached(SCARF, 0);
    wardrobe.hear(6, ObjectReport::Described(vec![dropped]), SECOND);
    assert_eq!(items(&wardrobe), [TAIL]);
    wardrobe.hear(5, ObjectReport::Described(vec![scarf]), SECOND);
    assert_eq!(items(&wardrobe), [TAIL], "a late report from before that");
    let bag = 9;
    wardrobe.hear(8, ObjectReport::Described(vec![attached(bag, 0)]), SECOND);
    let earlier = attached(bag, HER_NUMBER);
    wardrobe.hear(7, ObjectReport::Described(vec![earlier]), SECOND);
    assert_eq!(items(&wardrobe), [TAIL], "it was never seen on her");
    wardrobe.hear(9, ObjectReport::Removed(vec![HER_NUMBER]), SECOND);
    assert_eq!(items(&wardrobe), []);
    assert!(!wardrobe.evidence(false).avatar_reported);
}

#[test]
fn a_report_from_before_the_oldest_removal_it_remembers_is_checked() {
    let mut scene = Scene::dressed(false, &[HAT], &[HAT]);
    let scarf = attached(SCARF, HER_NUMBER);
    scene
        .wardrobe
        .hear(9, ObjectReport::Removed(vec![scarf.number]), SECOND);
    let others = (5000..15000).collect();
    scene
        .wardrobe
        .hear(10, ObjectReport::Removed(others), SECOND);
    let late = ObjectReport::Described(vec![scarf.clone()]);
    scene.wardrobe.hear(8, late, SECOND);
    assert_eq!(scene.wardrobe.items().len(), 1);
    scene.asks_about(scarf.number);
    scene.passes(SECOND * 100);
    scene.asks_about(scarf.number);
    scene.passes(SECOND * 100);
    let evidence = scene.wardrobe.is_complete(SECOND, scene.now);
    assert_eq!(evidence, Err(None), "it could still be on her");
    let answer = ObjectReport::Described(vec![scarf]);
    scene.wardrobe.hear(11, answer, SECOND);
    assert_eq!(scene.wardrobe.items().len(), 2);
}

#[test]
fn she_is_asked_about_again_if_the_region_only_mentioned_her() {
    let mut scene = Scene::new(false);
    scene.hears(mentioned(HER_NUMBER, false));
    scene.task.saved(Some(saved(&[HAT])), scene.now);
    for _ in 0..2 {
        assert!(matches!(scene.step(), Step::Describe(numbers) if numbers == [HER_NUMBER]));
        scene.waits_for(SECOND * 10);
        scene.passes(SECOND * 10);
    }
    scene.waits_for(SECOND * 100);
}

#[test]
fn what_others_wear_is_not_kept_and_too_much_is_admitted() {
    let mut scene = Scene::new(false);
    let crowd = |parent| {
        (10..2010)
            .map(|item| attached(item, parent))
            .collect::<Vec<_>>()
    };
    scene.shows(vec![avatar(ME, HER_NUMBER)]);
    scene.shows(crowd(HER_NUMBER + 1));
    assert!(scene.wardrobe.items().is_empty());
    assert!(!scene.wardrobe.evidence(false).lost_track);
    scene.shows(crowd(HER_NUMBER));
    assert_eq!(scene.wardrobe.items().len(), 256);
    assert!(scene.wardrobe.evidence(false).lost_track);

    let mut early = Scene::new(false);
    early.shows(crowd(HER_NUMBER));
    early.shows(vec![avatar(ME, HER_NUMBER)]);
    assert!(early.wardrobe.evidence(false).lost_track);

    let mut mentioned = Scene::new(false);
    let numbers = 1..=5000;
    mentioned.hears(ObjectReport::Announced(
        numbers
            .map(|number| AnnouncedObject {
                number,
                yours: false,
            })
            .collect(),
    ));
    let evidence = mentioned.wardrobe.evidence(false);
    assert_eq!((evidence.undescribed, evidence.lost_track), (4096, true));
}

#[test]
fn the_region_s_own_list_is_counted() {
    let mut scene = Scene::dressed(false, &[HAT, SCARF], &[HAT]);
    let id = |id| ObjectId(Uuid::from_u128(id).into_bytes());
    let mut listed = |avatar: Uuid, ids| {
        let avatar = ObjectId(avatar.into_bytes());
        scene.wardrobe.listed(avatar, ids);
        let evidence = scene.wardrobe.evidence(false);
        (evidence.listed, evidence.listed_and_worn)
    };
    assert_eq!(listed(ME, None), (None, 0));
    assert_eq!(listed(Uuid::from_u128(5), Some(vec![id(HAT)])), (None, 0));
    let object_item_and_neither = vec![id(HAT + 0xb000), id(SCARF), id(TAIL)];
    assert_eq!(listed(ME, Some(object_item_and_neither)), (Some(3), 2));
    assert_eq!(listed(ME, None), (Some(3), 2));
}

fn missing_scarf_and_tail() -> Scene {
    let mut scene = Scene::dressed(true, &[HAT], &[SCARF, HAT, TAIL]);
    scene.passes(SECOND * 10);
    scene
}

#[test]
fn only_missing_pieces_are_asked_for_one_at_a_time() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.puts_on(SCARF);
    scene.asks_for(TAIL);
    scene.puts_on(TAIL);
    let evidence = scene.ends_with(&[(WORN, 1), (WORN, 0), (WORN, 1)]);
    assert!(evidence.complete);
}

#[test]
fn a_piece_that_is_only_mentioned_during_a_repair_is_asked_about() {
    for pause in [0, 10] {
        let mut scene = missing_scarf_and_tail();
        scene.asks_for(SCARF);
        scene.passes(SECOND * 10);
        scene.asks_for(TAIL);
        scene.passes(SECOND * pause);
        let scarf = attached(SCARF, HER_NUMBER);
        scene.hears(mentioned(scarf.number, true));
        assert!(matches!(scene.step(), Step::Describe(numbers) if numbers == [scarf.number]));
        scene.waits_for(SECOND * 10);
        scene.shows(vec![scarf]);
        scene.puts_on(TAIL);
        scene.ends_with(&[(WORN, 1), (WORN, 0), (WORN, 1)]);
    }
}

#[test]
fn nothing_more_is_asked_for_once_it_could_be_on_her() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.passes(SECOND * 9);
    let tail = attached(TAIL, HER_NUMBER);
    scene.hears(mentioned(tail.number, true));
    for _ in 0..2 {
        assert!(matches!(scene.step(), Step::Describe(_)));
        scene.passes(SECOND);
        assert!(matches!(scene.step(), Step::Wait(_)));
        scene.passes(SECOND * 9);
    }
    let evidence = scene.ends_with(&[(PieceState::NoAnswer, 1), (WORN, 0), (UNKNOWN, 0)]);
    assert!(!evidence.complete);

    for returns in [false, true] {
        let mut scene = Scene::dressed(true, &[HAT], &[SCARF, TAIL]);
        scene.passes(SECOND * 60);
        scene.asks_for(SCARF);
        scene.passes(SECOND);
        scene.hears(ObjectReport::Removed(vec![HER_NUMBER]));
        if returns {
            scene.shows(vec![avatar(ME, HER_NUMBER), attached(HAT, HER_NUMBER)]);
        }
        scene.passes(SECOND * 9);
        let evidence = scene.ends_with(&[(PieceState::NoAnswer, 1), (UNKNOWN, 0)]);
        assert!(!evidence.complete);
    }
}

#[test]
fn a_late_removal_of_her_counts_too() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    let back = vec![avatar(ME, HER_NUMBER), attached(HAT, HER_NUMBER)];
    let position = scene.position;
    scene.position += 1;
    scene.shows(back.clone());
    let removal = ObjectReport::Removed(vec![HER_NUMBER]);
    scene.wardrobe.hear(position + 1, removal, scene.now);
    assert!(!scene.ends().evidence.complete);

    let mut scene = Scene::dressed(true, &[HAT], &[HAT, SCARF]);
    let position = scene.position;
    scene.position += 1;
    scene.puts_on(SCARF);
    let removal = ObjectReport::Removed(vec![HER_NUMBER]);
    scene.wardrobe.hear(position + 1, removal, scene.now);
    scene.shows(back);
    scene.passes(SECOND * 120);
    scene.ends_with(&[(WORN, 0), (UNKNOWN, 0)]);
}

/// What ten seconds of evidence say about the scarf when these reports arrive in this order.
fn verdict(history: &[&ObjectReport], order: [usize; 4]) -> PieceState {
    let mut wardrobe = Wardrobe::new(ME);
    for index in order {
        let position = i64::try_from(index).unwrap();
        wardrobe.hear(position, history[index].clone(), SECOND);
    }
    if wardrobe.items().contains_key(&Uuid::from_u128(SCARF)) {
        WORN
    } else if wardrobe.is_complete(SECOND, SECOND * 11).is_ok() {
        MISSING
    } else {
        UNKNOWN
    }
}

/// What the region showed, worked out without the wardrobe from the order in which it sent this.
fn shown(history: &[&ObjectReport]) -> PieceState {
    let mut her_number = None;
    let mut came_back = false;
    let mut parents = std::collections::BTreeMap::new();
    for report in history {
        match report {
            ObjectReport::Described(objects) => {
                for object in objects {
                    if object.id == avatar(ME, 0).id {
                        came_back |= her_number.is_some_and(|number| number != object.number);
                        her_number = Some(object.number);
                    } else {
                        parents.insert(object.number, object.parent);
                    }
                }
            }
            ObjectReport::Removed(numbers) => {
                came_back |= her_number.is_some_and(|number| numbers.contains(&number));
                parents.retain(|number, parent| {
                    !numbers.contains(number) && !numbers.contains(parent)
                });
            }
            _ => unreachable!(),
        }
    }
    let is_on = |item| {
        let parent = parents.get(&attached(item, 0).number);
        parent.is_some() && parent == her_number.as_ref()
    };
    match (is_on(SCARF), is_on(HAT) && !came_back) {
        (true, _) => WORN,
        (false, true) => MISSING,
        (false, false) => UNKNOWN,
    }
}

#[test]
fn the_order_of_arrival_makes_nothing_missing() {
    const OTHER_NUMBER: u32 = 901;
    let her = |number, items: &[u128]| {
        let on = items.iter().map(|item| attached(*item, number));
        ObjectReport::Described([avatar(ME, number)].into_iter().chain(on).collect())
    };
    let scarf = |parent| ObjectReport::Described(vec![attached(SCARF, parent)]);
    let renumbered = her(OTHER_NUMBER, &[HAT]);
    let reports = [
        her(HER_NUMBER, &[HAT]),
        her(HER_NUMBER, &[HAT, SCARF]),
        scarf(HER_NUMBER),
        scarf(0),
        ObjectReport::Removed(vec![attached(SCARF, 0).number]),
        ObjectReport::Removed(vec![HER_NUMBER]),
        ObjectReport::Removed(vec![OTHER_NUMBER]),
        renumbered.clone(),
    ];
    let digits = |number: usize, base: usize| {
        [1, base, base.pow(2), base.pow(3)].map(|place| number / place % base)
    };
    let orders = (0..256).map(|number| digits(number, 4));
    let orders: Vec<_> = orders
        .filter(|order| (0..4).all(|index| order.contains(&index)))
        .collect();
    assert_eq!(orders.len(), 24);
    for number in 0..reports.len().pow(4) {
        let history = digits(number, reports.len()).map(|index| &reports[index]);
        let shown = shown(&history);
        for order in &orders {
            let found = verdict(&history, *order);
            let same = (found == MISSING) == (shown == MISSING);
            assert!(same, "{order:?} of {history:?} is {found:?}, not {shown:?}");
            if !history.contains(&&renumbered) {
                assert!(found != WORN || shown == WORN, "{order:?} of {history:?}");
            }
        }
    }
}

#[test]
fn nothing_is_asked_for_after_the_time_is_up() {
    let mut scene = missing_scarf_and_tail();
    scene.passes(SECOND * 1020);
    scene.ends_with(&[(MISSING, 0), (WORN, 0), (MISSING, 0)]);
}

#[test]
fn the_last_description_in_a_message_counts() {
    let mut scene = Scene::dressed(false, &[HAT], &[HAT, SCARF]);
    let (off, on) = (attached(SCARF, 0), attached(SCARF, HER_NUMBER));
    scene.shows(vec![on.clone(), off.clone()]);
    scene.passes(SECOND * 60);
    scene.ends_with(&[(WORN, 0), (MISSING, 0)]);
    scene.shows(vec![off, on]);
    scene.ends_with(&[(WORN, 0), (WORN, 0)]);
}

#[test]
fn a_silent_region_is_asked_three_times_with_pauses() {
    let mut scene = missing_scarf_and_tail();
    let started = scene.now;
    for pause in [30, 90, 20] {
        scene.asks_for(SCARF);
        scene.passes(SECOND * 10);
        scene.asks_for(TAIL);
        scene.passes(SECOND * 10);
        scene.waits_for(SECOND * pause);
        scene.passes(SECOND * pause);
    }
    assert_eq!(scene.now - started, SECOND * 200);
    let silent = PieceState::NoAnswer;
    scene.ends_with(&[(silent.clone(), 3), (WORN, 0), (silent, 3)]);
}

fn checked() -> Scene {
    let mut scene = Scene::dressed(false, &[HAT], &[HAT, SCARF]);
    scene.passes(SECOND * 10);
    scene.ends_with(&[(WORN, 0), (MISSING, 0)]);
    scene
}

#[test]
fn a_repair_goes_on_from_the_check_that_just_ended() {
    let mut scene = checked();
    scene.passes(SECOND * 19);
    assert!(scene.repairs_at_once());
    scene.asks_for(SCARF);
    assert!(!scene.repairs_at_once(), "a check serves one repair");
    scene.puts_on(SCARF);
    let evidence = scene.ends_with(&[(WORN, 0), (WORN, 1)]);
    assert!(evidence.complete);
    assert!(!scene.repairs_at_once(), "a repair is not a check");

    let mut stale = checked();
    stale.passes(SECOND * 20);
    assert!(!stale.repairs_at_once());
}

#[test]
fn a_repair_reads_the_inventory_again_if_it_did_not_answer_for_every_piece() {
    for (found, at_once) in [(Found::Gone, true), (Found::Unanswered, false)] {
        let mut scene = Scene::dressed(false, &[HAT], &[]);
        let mut pieces = saved(&[HAT, SCARF, TAIL]);
        pieces[2].found = found;
        scene.task.saved(Some(pieces), scene.now);
        scene.passes(SECOND * 60);
        scene.ends();
        assert_eq!(scene.repairs_at_once(), at_once);
    }
}

#[test]
fn a_repair_looks_again_if_anything_on_her_changed_since_the_check() {
    let changes: [fn(&mut Scene); 6] = [
        |scene| scene.puts_on(TAIL),
        |scene| scene.takes_off(HAT),
        |scene| {
            scene.takes_off(HAT);
            scene.puts_on(HAT);
        },
        |scene| scene.hears(mentioned(attached(SCARF, 0).number, true)),
        |scene| scene.hears(ObjectReport::Unreadable),
        |scene| {
            scene.hears(ObjectReport::Removed(vec![HER_NUMBER]));
            scene.shows(vec![avatar(ME, HER_NUMBER), attached(HAT, HER_NUMBER)]);
        },
    ];
    for (index, change) in changes.into_iter().enumerate() {
        for later in [0, 19] {
            let mut scene = checked();
            change(&mut scene);
            scene.passes(SECOND * later);
            assert!(!scene.repairs_at_once(), "change {index} after {later} s");
        }
    }
}

#[test]
fn each_piece_keeps_the_time_it_was_first_shown() {
    let mut scene = Scene::new(false);
    scene.puts_on(HAT);
    scene.passes(SECOND * 5);
    scene.shows(vec![avatar(ME, HER_NUMBER)]);
    scene.passes(SECOND * 2);
    let unnamed = SceneObject {
        item: None,
        ..attached(SCARF, HER_NUMBER)
    };
    scene.shows(vec![unnamed]);
    scene.passes(SECOND);
    scene.puts_on(TAIL);
    scene.passes(SECOND);
    scene.shows(vec![avatar(ME, HER_NUMBER)]);
    let moved = SceneObject {
        state: 0x50,
        ..attached(TAIL, HER_NUMBER)
    };
    scene.shows(vec![moved]);
    scene.puts_on(HAT);
    scene.puts_on(SCARF);
    assert_eq!(scene.times(), [(HAT, 0), (SCARF, 2), (TAIL, 3)]);

    scene.takes_off(SCARF);
    assert_eq!(scene.times(), [(HAT, 0), (TAIL, 3)]);
    scene.passes(SECOND * 80);
    scene.puts_on(SCARF);
    assert_eq!(scene.times(), [(HAT, 0), (SCARF, 84), (TAIL, 3)]);

    let successor = SceneObject {
        number: attached(TAIL, 0).number,
        ..attached(4, HER_NUMBER)
    };
    scene.shows(vec![successor]);
    assert_eq!(scene.times(), [(HAT, 0), (SCARF, 84), (4, 84)]);

    scene.hears(ObjectReport::Removed(vec![HER_NUMBER]));
    assert_eq!(scene.times(), []);
    scene.shows(vec![avatar(ME, HER_NUMBER)]);
    scene.passes(SECOND);
    scene.puts_on(HAT);
    assert_eq!(scene.times(), [(HAT, 1)]);
}

#[test]
fn a_late_answer_during_a_pause_counts() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.passes(SECOND * 10);
    scene.asks_for(TAIL);
    scene.puts_on(TAIL);
    scene.waits_for(SECOND * 30);
    scene.passes(SECOND * 5);
    scene.puts_on(SCARF);
    scene.ends_with(&[(WORN, 1), (WORN, 0), (WORN, 1)]);
}

#[test]
fn a_refusal_is_kept_unless_the_piece_comes_after_all() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.task.refused("first".into());
    scene.asks_for(TAIL);
    scene.task.refused("not yet".into());
    scene.puts_on(TAIL);
    scene.waits_for(SECOND * 30);
    assert!(!scene.task.is_asking());
    scene.task.refused("about no piece".into());
    scene.passes(SECOND * 30);
    for (reason, pause) in [("second", 90), ("third", 20)] {
        scene.asks_for(SCARF);
        scene.task.refused(reason.into());
        scene.waits_for(SECOND * pause);
        scene.passes(SECOND * pause);
    }
    let refused = PieceState::Refused("third".into());
    scene.ends_with(&[(refused, 3), (WORN, 0), (WORN, 1)]);
}

#[test]
fn a_piece_that_comes_off_ends_the_repair() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.takes_off(HAT);
    scene.puts_on(SCARF);
    scene.ends_with(&[(WORN, 1), (PieceState::CameOff, 0), (MISSING, 0)]);
}

#[test]
fn a_piece_that_arrives_by_itself_after_a_request_is_not_asked_for() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.puts_on(TAIL);
    scene.waits_for(SECOND * 10);
    scene.puts_on(SCARF);
    scene.ends_with(&[(WORN, 1), (WORN, 0), (WORN, 0)]);
}

/// The region shows an object for this item that is not the one it showed before.
fn another(item: u128) -> SceneObject {
    SceneObject {
        item: attached(item, 0).item,
        ..attached(item + 50, HER_NUMBER)
    }
}

#[test]
fn a_piece_that_arrives_twice_counts_once() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.puts_on(SCARF);
    scene.asks_for(TAIL);
    scene.shows(vec![another(SCARF)]);
    scene.waits_for(SECOND * 10);
    scene.takes_off(SCARF);
    scene.waits_for(SECOND * 10);
    scene.puts_on(SCARF);
    scene.puts_on(TAIL);
    let outfit = scene.ends();
    assert_eq!(outfit.worn.len(), 4, "the region shows both");
    scene.ends_with(&[(WORN, 1), (WORN, 0), (WORN, 1)]);
}

#[test]
fn a_piece_that_the_region_swaps_for_another_copy_does_not_end_the_repair() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.puts_on(SCARF);
    scene.asks_for(TAIL);
    scene.takes_off(SCARF);
    scene.waits_for(SECOND * 10);
    scene.shows(vec![another(SCARF)]);
    scene.waits_for(SECOND * 10);
    scene.puts_on(TAIL);
    scene.ends_with(&[(WORN, 1), (WORN, 0), (WORN, 1)]);
}

#[test]
fn a_piece_it_asked_for_that_comes_off_is_asked_for_three_times_at_most() {
    let mut scene = missing_scarf_and_tail();
    for pause in [30, 90, 20] {
        scene.asks_for(SCARF);
        scene.puts_on(SCARF);
        scene.asks_for(TAIL);
        scene.takes_off(SCARF);
        scene.passes(SECOND * 10);
        scene.waits_for(SECOND * pause);
        scene.passes(SECOND * pause);
    }
    scene.ends_with(&[
        (PieceState::CameOff, 3),
        (WORN, 0),
        (PieceState::NoAnswer, 3),
    ]);
}

#[test]
fn a_large_outfit_ends_in_time() {
    let outfit: Vec<u128> = (1..=512).collect();
    let mut scene = Scene::dressed(true, &[HAT], &outfit);
    let started = scene.now;
    let mut asked = 0;
    loop {
        match scene.step() {
            Step::Wait(until) => scene.now = until,
            Step::Wear(_) => asked += 1,
            Step::Describe(_) => panic!("nothing to describe"),
            Step::Done => break,
        }
    }
    assert!(scene.now - started < SECOND * 60 * 20);
    let pieces = scene.ends().pieces.unwrap();
    assert_eq!(pieces.len(), 512);
    let silent = pieces.iter().filter(|p| p.state == PieceState::NoAnswer);
    assert_eq!(silent.count(), asked);
    assert!(pieces.iter().skip(1 + asked).all(|p| p.state == MISSING));
}

#[test]
fn a_piece_that_is_gone_is_neither_missing_nor_asked_for() {
    let mut scene = Scene::dressed(true, &[HAT], &[]);
    let mut pieces = saved(&[HAT, SCARF, TAIL]);
    pieces[1].found = Found::Gone;
    scene.task.saved(Some(pieces.clone()), scene.now);
    scene.puts_on(TAIL);
    scene.ends_with(&[(WORN, 0), (PieceState::Gone, 0), (WORN, 0)]);

    let mut scene = Scene::dressed(true, &[HAT], &[]);
    pieces[2].found = Found::Unanswered;
    scene.task.saved(Some(pieces), scene.now);
    scene.passes(SECOND * 60);
    scene.ends_with(&[(WORN, 0), (PieceState::Gone, 0), (UNKNOWN, 0)]);
}

#[test]
fn the_times_are_sorted_and_stand_alone() {
    let mut scene = Scene::dressed(false, &[TAIL], &[HAT, SCARF, TAIL]);
    scene.passes(Duration::from_millis(940));
    scene.puts_on(SCARF);
    scene.passes(Duration::from_millis(80_260));
    scene.puts_on(HAT);
    let outfit = scene.ends();
    let lines = outfit.to_string();
    let times: Vec<_> = lines
        .lines()
        .filter(|line| line.contains("after"))
        .collect();
    assert_eq!(times, ["Shown after: 0.0, 0.9, 81.2 s."]);
    assert!(!Outfit::default().to_string().contains("after"));
}

#[test]
fn debug_output_names_nothing() {
    let mut scene = missing_scarf_and_tail();
    scene.asks_for(SCARF);
    scene.task.refused("Cannot attach Secret Name".into());
    let outfit = scene.task.outfit(&scene.wardrobe);
    let PieceState::Refused(_) = &outfit.pieces.as_ref().unwrap()[0].state else {
        panic!("{outfit:?}");
    };
    let lines = outfit.to_string();
    let counts = "Saved attachments: 3. Worn: 1. Missing: 1. Gone: 0. Unknown: 0. \
        Refused: 1. No answer: 0. Came off: 0.\n\
        1: Refused([hidden]), asked 1\n2: Worn { point: 7 }, asked 0\n3: Missing, asked 0\n\
        Shown on her: 1. In the saved outfit: 1. Without an item: 0.\n\
        Shown after: 0.0 s.\nEvidence { complete: true";
    assert!(lines.starts_with(counts), "{lines}");
    let shown = format!("{outfit:?} {lines}");
    for secret in ["Secret", "Cannot", "0000"] {
        assert!(!shown.contains(secret), "found {secret}");
    }
}
