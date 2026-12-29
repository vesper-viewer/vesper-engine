// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{Visit, client::support::logout_reply};

fn chat_from_ben(line: &str) -> Message {
    let ben = Uuid::from_u128(3).into_bytes();
    Message::ChatFromSimulator {
        from_name: "Ben Resident".into(),
        source_id: ben,
        owner_id: ben,
        source_type: 1,
        chat_type: 1,
        audible: 1,
        position: [0.; 3],
        message: line.into(),
    }
}

impl Trip {
    /// The visit on which she hears Ben say this. Skips the outcomes of her own messages.
    fn heard(&self, line: &str) -> Visit {
        loop {
            match self.next() {
                Event::Message { text, heard, .. } => {
                    assert_eq!(text, line);
                    return heard.unwrap().visit;
                }
                Event::Unconfirmed(_) => {}
                other => panic!("{other:?}"),
            }
        }
    }

    fn harbor_hears_chat(&mut self, line: &str) {
        let said = self.harbor_hears();
        assert!(matches!(said, Message::ChatFromViewer { message, .. } if message == line));
    }
}

#[test]
fn an_answer_goes_only_to_the_region_where_the_question_was_heard() {
    let mut trip = Trip::start();
    trip.harbor_says(chat_from_ben("Where are you going?"));
    let harbor = trip.heard("Where are you going?");
    assert_eq!(trip.client.visit(), Some(harbor));
    let sent = trip.client.send_in(harbor, "To Mesa").unwrap();
    trip.harbor_hears_chat("To Mesa");
    assert_eq!(trip.next(), Event::Acknowledged(sent));

    let (_, request) = trip.ask();
    trip.client.send_in(harbor, "Leaving").unwrap();
    trip.harbor_hears_chat("Leaving");
    trip.agree();
    let open = receive_reliable(&trip.mesa.socket);
    reply(&trip.mesa.socket, 40, chat_from_ben("Too early"));
    while !matches!(trip.next(), Event::Acknowledged(_)) {}
    let mesa = trip.heard("Too early");
    assert_ne!(mesa, harbor);
    assert_eq!(trip.client.visit(), Some(harbor));
    for visit in [harbor, mesa] {
        let between = trip.client.send_in(visit, "between");
        assert_eq!(between, Err(SendError::NotActive));
    }

    let mesa_socket = &trip.mesa.socket;
    reply(mesa_socket, 41, Message::PacketAck(vec![open.sequence]));
    receive_reliable(mesa_socket);
    greet(mesa_socket, "Mesa");
    while trip.next() != arrived(request, "Mesa") {}
    assert_eq!(trip.client.visit(), Some(mesa));
    let late = trip.client.send_in(harbor, "late");
    assert_eq!(late, Err(SendError::LeftRegion));
    trip.client.send_in(mesa, "after").unwrap();
    while !matches!(
        receive_reliable(&trip.mesa.socket).message,
        Message::ChatFromViewer { message, .. } if message == "after"
    ) {}
}

#[test]
fn a_refused_teleport_does_not_end_the_visit() {
    let mut trip = Trip::start();
    let visit = trip.client.visit().unwrap();
    let (_, request) = trip.ask();
    trip.agree();
    receive_reliable(&trip.mesa.socket);
    let between = trip.client.send_in(visit, "between");
    assert_eq!(between, Err(SendError::NotActive));
    trip.harbor_says(Message::TeleportFailed {
        agent_id: AGENT.agent_id,
        reason: "Region full".into(),
    });
    let refused = TeleportFailure::Refused("Region full".into());
    while trip.next() != failed(request, refused.clone()) {}
    assert_eq!(trip.client.visit(), Some(visit));
    assert!(trip.client.send_in(visit, "still here").is_ok());
}

#[test]
fn a_visit_is_over_after_logout_and_means_nothing_to_another_client() {
    let ada = Trip::start();
    let ben = Trip::start();
    let visit = ada.client.visit().unwrap();
    let refused = |client: &Client, visit| {
        assert_eq!(client.send_in(visit, "stray"), Err(SendError::LeftRegion));
    };
    refused(&ben.client, visit);
    refused(&ada.client, Visit::default());
    refused(&Client::new().0, visit);
    assert_eq!(
        ada.client.send_in(visit, &"a".repeat(1024)),
        Err(SendError::TooLong)
    );

    ada.client.log_out();
    assert_eq!(ada.client.visit(), None);
    let closing = ada.client.send_in(visit, "closing");
    assert_eq!(closing, Err(SendError::NotActive));
    receive_reliable(&ada.harbor.socket);
    logout_reply(&ada.harbor.socket);
    assert_eq!(ada.next(), Event::Closed(CloseReason::LoggedOut));
    refused(&ada.client, visit);
}
