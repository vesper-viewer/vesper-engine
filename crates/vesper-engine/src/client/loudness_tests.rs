// SPDX-License-Identifier: MPL-2.0
use super::{
    Conversation, Event, Heard, SAY, SHOUT, SendKind, Uuid, Volume, WHISPER, lock,
    support::{WAIT, enter_opensim, region_password},
};
use std::sync::mpsc::Receiver;

fn next_message(events: &Receiver<Event>, speaker: Uuid, line: &str) -> Option<Heard> {
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Message {
                from, text, heard, ..
            } => {
                assert_eq!((from.id, text.as_str()), (speaker, line));
                return heard;
            }
            Event::Closed(reason) => panic!("{reason:?}"),
            _ => {}
        }
    }
}

#[test]
#[ignore = "scripts/test-chat supplies the isolated region and disposable accounts"]
fn loudness_in_region() {
    let password = region_password();
    let (ada, ada_events, ada_id) = enter_opensim("Ada", &password).unwrap();
    let (ben, ben_events, ben_id) = enter_opensim("Ben", &password).unwrap();
    for (chat_type, line, volume) in [
        (WHISPER, "a whisper", Volume::Whisper),
        (SAY, "plain talk", Volume::Say),
        (SHOUT, "a shout", Volume::Shout),
    ] {
        {
            let mut state = lock(&ada.state);
            state
                .send_chat(chat_type, line, SendKind::Message, None)
                .unwrap();
            state.flush_and_wake();
        }
        let heard = next_message(&ben_events, ada_id, line);
        println!("Ada sent {line:?}. Ben heard {heard:?}");
        let fully = true;
        let visit = ben.visit().unwrap();
        assert_eq!(
            heard,
            Some(Heard {
                volume,
                fully,
                visit
            })
        );
    }
    ada.send(Conversation::Im(ben_id), "in private").unwrap();
    assert_eq!(next_message(&ben_events, ada_id, "in private"), None);
    for (client, events) in [(ada, ada_events), (ben, ben_events)] {
        client.log_out();
        while !matches!(events.recv_timeout(WAIT * 2).unwrap(), Event::Closed(_)) {}
    }
}
