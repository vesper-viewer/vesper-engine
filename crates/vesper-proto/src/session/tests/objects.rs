// SPDX-License-Identifier: MPL-2.0

use super::simulator::{alert, attached_to};
use super::teleport::Trip;
use crate::{Alert, AnnouncedObject, Event, Message, ObjectReport};

const KILL_OBJECT: u32 = 16;

fn reports(trip: &mut Trip) -> Vec<(i64, ObjectReport)> {
    let events = std::iter::from_fn(|| trip.viewer.poll_event());
    let reports = events.filter_map(|event| match event {
        Event::Objects {
            circuit,
            position,
            report,
        } => {
            assert_eq!(circuit, trip.old_circuit);
            Some((position, report))
        }
        _ => None,
    });
    reports.collect()
}

#[test]
fn everything_a_region_says_about_objects_is_reported_in_its_order() {
    let mut trip = Trip::active();
    let Message::ObjectUpdate(described) = attached_to(5) else {
        unreachable!()
    };
    let far = AnnouncedObject {
        number: 40,
        yours: false,
    };
    let said = [
        Message::ObjectUpdate(described.clone()),
        Message::ObjectUpdateCompressed {
            objects: described.clone(),
            unread: vec![far],
        },
        Message::ObjectUpdateCached(vec![far]),
        Message::KillObject(vec![9]),
        Message::Unknown {
            id: KILL_OBJECT,
            payload: vec![2],
        },
    ];
    for message in said {
        trip.old_says(message);
    }
    let heard = reports(&mut trip);
    let first = heard[0].0;
    assert_eq!(
        heard,
        [
            (first, ObjectReport::Described(described.clone())),
            (first + 1, ObjectReport::Described(described)),
            (first + 1, ObjectReport::Announced(vec![far])),
            (first + 2, ObjectReport::Announced(vec![far])),
            (first + 3, ObjectReport::Removed(vec![9])),
            (first + 4, ObjectReport::Unreadable),
        ]
    );

    trip.viewer.log_out(trip.now);
    trip.old_says(attached_to(5));
    assert_eq!(reports(&mut trip), []);
}

#[test]
fn an_alert_is_repeated_only_when_it_has_one_of_the_words() {
    let mut trip = Trip::active();
    let about = |trip: &Trip, alert: Alert| trip.viewer.alert_about(&alert, &["attach", "worn"]);
    let says = |text: &str| match alert(text) {
        Message::AlertMessage(alert) => alert,
        _ => unreachable!(),
    };
    assert_eq!(
        about(&trip, says("Cannot attach 10.0.0.1 here.")),
        Some("Cannot attach [hidden] here.".into())
    );
    assert_eq!(about(&trip, says("The region restarts soon.")), None);
    let notice = Alert {
        message: String::new(),
        notices: vec!["CantAttachThat".into()],
    };
    assert_eq!(about(&trip, notice), Some("no reason given".into()));

    trip.old_says(Message::CloseCircuit);
    assert_eq!(about(&trip, says("Cannot attach here.")), None);
}
