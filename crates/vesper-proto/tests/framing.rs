// SPDX-License-Identifier: MPL-2.0
use vesper_proto::{Error, Message, Packet};

#[test]
fn unknown_message_retains_delivery_information() {
    let wire = [
        0xf0, 1, 2, 3, 4, 2, 0xff, 0x42, 9, 0, 3, 5, 0, 0, 1, 2, 0x78, 0x56, 0x34, 0x12, 2,
    ];
    let packet = Packet {
        sequence: 0x01020304,
        reliable: true,
        resent: true,
        zerocoded: true,
        extra_header: vec![9, 0],
        message: Message::Unknown {
            id: 0xff42,
            payload: vec![0, 0, 5],
        },
        appended_acks: vec![0x102, 0x78563412],
    };
    assert_eq!(Packet::decode(&wire), Ok(packet.clone()));
    assert_eq!(packet.encode().unwrap(), wire);
}

#[test]
fn extensions_do_not_hide_the_original_message() {
    let wire = [0, 1, 2, 3, 4, 0, 2, 137, 99];
    assert_eq!(
        Packet::decode(&wire).unwrap().message,
        Message::CompletePingCheck { ping_id: 137 }
    );
    let ack = [0, 1, 2, 3, 4, 0, 255, 255, 255, 251];
    assert_eq!(
        Packet::decode(&ack).unwrap().message,
        Message::PacketAck(vec![])
    );
}

#[test]
fn malformed_frames_return_errors() {
    for (wire, error) in [
        (&[0, 0, 0, 0, 1, 2, 2, 3][..], Error::Truncated),
        (&[0x80, 0, 0, 0, 1, 0, 2, 0], Error::InvalidZeroRun),
        (&[0x80, 0, 0, 0, 1, 0, 2, 0, 0], Error::InvalidZeroRun),
        (&[0x10, 0, 0, 0, 1, 0, 2, 1, 0], Error::InvalidAckCount),
        (&[0x10, 0, 0, 0, 1, 0, 2, 1, 255], Error::Truncated),
        (
            &[0x90, 0, 0, 0, 1, 0, 2, 0, 1, 2, 3, 4, 1],
            Error::InvalidZeroRun,
        ),
        (
            &[0, 0, 0, 0, 1, 0, 255, 255, 0, 139, 1, 255],
            Error::InvalidText,
        ),
        (
            &[0, 0, 0, 0, 1, 0, 255, 255, 0, 139, 255, 1],
            Error::Truncated,
        ),
        (
            &[0, 0, 0, 0, 1, 0, 255, 255, 255, 251, 2, 1, 2, 3, 4],
            Error::Truncated,
        ),
    ] {
        assert_eq!(Packet::decode(wire), Err(error), "{wire:?}");
    }
}

#[test]
fn zero_runs_split_at_255_and_expansion_is_bounded() {
    let mut wire = vec![0x80, 0, 0, 0, 1, 0, 3, 0, 255, 0, 1];
    let packet = Packet::decode(&wire).unwrap();
    assert_eq!(
        packet.message,
        Message::Unknown {
            id: 3,
            payload: vec![0; 256]
        }
    );
    assert_eq!(packet.encode().unwrap(), wire);
    wire.extend([0, 255].repeat(256));
    assert_eq!(Packet::decode(&wire), Err(Error::DatagramTooLarge));
    assert_eq!(Packet::decode(&[0; 65508]), Err(Error::DatagramTooLarge));
}

#[test]
fn encoder_never_wraps_field_lengths() {
    let mut packet = Packet::new(1, Message::PacketAck(vec![1; 255]));
    packet.appended_acks = vec![1; 255];
    packet.extra_header = vec![1; 255];
    assert_eq!(Packet::decode(&packet.encode().unwrap()).unwrap(), packet);
    packet.appended_acks.push(1);
    assert_eq!(packet.encode(), Err(Error::LengthOverflow));
    packet.appended_acks.clear();
    packet.extra_header.push(1);
    assert_eq!(packet.encode(), Err(Error::LengthOverflow));
    packet.extra_header.clear();
    packet.message = Message::PacketAck(vec![0; 256]);
    assert_eq!(packet.encode(), Err(Error::LengthOverflow));
    packet.message = Message::ChatFromViewer {
        agent: vesper_proto::AgentData {
            agent_id: [1; 16],
            session_id: [2; 16],
        },
        message: "x".repeat(65535),
        chat_type: 1,
        channel: 0,
    };
    assert_eq!(packet.encode(), Err(Error::LengthOverflow));
}

#[test]
fn all_ack_counts_keep_the_trailer_out_of_the_body() {
    for n in 1..=u8::MAX {
        let mut wire = vec![0x90, 0, 0, 0, 1, 0, 2, 0, 1];
        let acks: Vec<u32> = (1..=u32::from(n)).collect();
        wire.extend(acks.iter().flat_map(|ack| ack.to_be_bytes()));
        wire.push(n);
        let packet = Packet::decode(&wire).unwrap();
        assert_eq!(packet.message, Message::CompletePingCheck { ping_id: 0 });
        assert_eq!(packet.appended_acks, acks);
        for len in 0..usize::from(n) * 4 {
            let mut truncated = wire[..9 + len].to_vec();
            truncated.push(n);
            assert!(
                Packet::decode(&truncated).is_err(),
                "count {n}, length {len}"
            );
        }
    }
}

#[test]
fn random_datagrams_never_panic_or_change_sequence() {
    let mut state = 0x4f6c_6976_6521_1234_u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        (state >> 32) as u32
    };
    for _ in 0..8192 {
        let len = next() % 1501;
        let wire: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        if let Ok(packet) = Packet::decode(&wire) {
            assert_eq!(packet.sequence.to_be_bytes(), wire[1..5]);
            let encoded = packet.encode().unwrap();
            assert_eq!(Packet::decode(&encoded).unwrap().encode().unwrap(), encoded);
        }
    }
}
