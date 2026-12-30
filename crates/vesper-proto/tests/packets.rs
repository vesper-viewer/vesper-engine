// SPDX-License-Identifier: MPL-2.0
use std::time::Duration;
use vesper_proto::{
    AgentData, Alert, AnnouncedObject, AvatarProperties, CoarseLocations, Error, Estate,
    InstantMessage, ItemId, MapBlock, Message, ObjectId, Packet, RegionHandshake, SceneObject,
    Session, SessionPass, WearItem,
};

const AGENT: AgentData = AgentData {
    agent_id: [0x11; 16],
    session_id: [0x22; 16],
};
const POSITION: [f32; 3] = [123.5, 45.25, 22.75];
const NAME: &str = "Zoë Resident";
const CHAT: &str = "Hello, 世界 🌙";

fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2));
    let pairs = hex.as_bytes().as_chunks::<2>().0.iter();
    pairs
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn read(hex: &str) -> Message {
    Packet::decode(&bytes(hex)).unwrap().message
}

fn sample(hex: &str, message: Message) -> Vec<u8> {
    let wire = bytes(hex);
    let mut expected = Packet::new(0x01020304, message);
    expected.reliable = !matches!(
        expected.message,
        Message::PacketAck(_) | Message::StartPingCheck { .. } | Message::CompletePingCheck { .. }
    );
    assert_eq!(Packet::decode(&wire).unwrap(), expected);
    assert_eq!(expected.encode().unwrap(), wire);
    for end in 0..wire.len() {
        let prefix = Packet::decode(&wire[..end]);
        let valid_legacy_end = match expected.message {
            Message::PacketAck(_) => end == 10,
            Message::LogoutReply { .. } => end == wire.len() - 33,
            Message::RegionHandshake(_) => end == wire.len() - 14,
            Message::ImprovedInstantMessage(_) => end == wire.len() - 4,
            Message::TeleportFailed { .. } => end == wire.len() - 1,
            Message::CoarseLocationUpdate(_) => end >= 8,
            // The last two bytes are one run of zeros.
            Message::AvatarSitResponse(_) => end >= 7 && end != wire.len() - 1,
            Message::AlertMessage(_) => end >= 10,
            Message::ObjectUpdateCached(_) | Message::KillObject(_) => end >= 7,
            _ => false,
        };
        assert_eq!(
            prefix.is_ok(),
            valid_legacy_end,
            "prefix {end} of {expected:?}"
        );
    }
    for bit in 0..wire.len() * 8 {
        let mut changed = wire.clone();
        changed[bit / 8] ^= 1 << (bit % 8);
        if let Ok(decoded) = Packet::decode(&changed) {
            let encoded = decoded.encode().unwrap();
            assert_eq!(Packet::decode(&encoded).unwrap().encode().unwrap(), encoded);
        }
    }
    wire
}

#[test]
fn acknowledgements_and_pings() {
    sample(
        "000102030400fffffffb027856341298badcfe",
        Message::PacketAck(vec![0x12345678, 0xfedcba98]),
    );
    sample(
        "000102030400018940302010",
        Message::StartPingCheck {
            ping_id: 137,
            oldest_unacked: 0x10203040,
        },
    );
    sample(
        "0001020304000289",
        Message::CompletePingCheck { ping_id: 137 },
    );
}

#[test]
fn circuit_and_movement() {
    sample(
        concat!(
            "400102030400ffff0003efcdab89222222222222222222222222222222221111",
            "1111111111111111111111111111",
        ),
        Message::UseCircuitCode {
            agent: AGENT,
            circuit_code: 0x89abcdef,
        },
    );
    sample(
        concat!(
            "400102030400ffff00f911111111111111111111111111111111222222222222",
            "22222222222222222222efcdab89",
        ),
        Message::CompleteAgentMovement {
            agent: AGENT,
            circuit_code: 0x89abcdef,
        },
    );
    sample(
        concat!(
            "400102030400ffff00fa11111111111111111111111111111111222222222222",
            "222222222222222222220000f742000035420000b641000000bf000000000000",
            "403f0005040000070600cdab896709005465737420312e3200",
        ),
        Message::AgentMovementComplete {
            agent: AGENT,
            position: POSITION,
            look_at: [-0.5, 0., 0.75],
            region_handle: 0x00060700_00040500,
            timestamp: 0x6789abcd,
            channel_version: "Test 1.2".into(),
        },
    );
}

#[test]
fn coarse_locations() {
    let locations = CoarseLocations {
        positions: vec![[128, 64, 5], [10, 20, 255]],
        you: 1,
        prey: -1,
        avatars: vec![[0x33; 16], [0x11; 16]],
    };
    let wire = sample(
        concat!(
            "400102030400ff06028040050a14ff0100ffff02333333333333333333333333",
            "3333333311111111111111111111111111111111",
        ),
        Message::CoarseLocationUpdate(locations.clone()),
    );
    let shown = format!("{:?}", Packet::decode(&wire).unwrap().message);
    assert_eq!(shown, "CoarseLocationUpdate(CoarseLocations([hidden]))");

    let unread = Message::Unknown {
        id: 0xff06,
        payload: Vec::new(),
    };
    for end in 8..wire.len() {
        assert_eq!(Packet::decode(&wire[..end]).unwrap().message, unread);
    }
}

#[test]
fn asking_for_a_seat() {
    let object = ObjectId([0xb0; 16]);
    sample(
        concat!(
            "c001020304000611111111111111111111111111111111222222222222222222",
            "22222222222222b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0000c",
        ),
        Message::AgentRequestSit {
            agent: AGENT,
            object,
        },
    );
    sample(
        concat!(
            "4001020304000711111111111111111111111111111111222222222222222222",
            "22222222222222",
        ),
        Message::AgentSit(AGENT),
    );
    sample(
        concat!(
            "c001020304000411111111111111111111111111111111222222222222222222",
            "22222222222222001c430002a0410002c8410002803f000e803f000e803f0002",
            "803f0002010002",
        ),
        Message::AgentUpdate {
            agent: AGENT,
            camera: [128., 20., 25.],
            control_flags: 0x0001_0000,
        },
    );
    sample(
        "c0010203040015b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b00032",
        Message::AvatarSitResponse(object),
    );
    assert_eq!(
        read(concat!(
            "c0010203040015b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b00100033f0006803e00",
            "083333333f0003c00006803f0003400006803f0001",
        )),
        Message::AvatarSitResponse(object)
    );
}

#[test]
fn how_much_a_region_may_send() {
    sample(
        concat!(
            "c00102030400ffff000151111111111111111111111111111111112222222222",
            "22222222222222222222227856341200041c0001401c460001401c460001401c",
            "460001401c46000180bb460001401c460001401c46",
        ),
        Message::AgentThrottle {
            agent: AGENT,
            circuit_code: 0x1234_5678,
            rates: [
                10_000., 10_000., 10_000., 10_000., 24_000., 10_000., 10_000.,
            ],
        },
    );
}

#[test]
fn alerts() {
    let alert = |notices| {
        Message::AlertMessage(Alert {
            message: "No room to sit here".into(),
            notices,
        })
    };
    sample(
        concat!(
            "400102030400ffff0086144e6f20726f6f6d20746f2073697420686572650001",
            "0c4e6f526f6f6d546f536974000000",
        ),
        alert(vec!["NoRoomToSit".into()]),
    );
    assert_eq!(
        read("400102030400ffff0086144e6f20726f6f6d20746f20736974206865726500"),
        alert(vec![])
    );
}

const SEATED_AVATAR_AND_SEAT: &str = concat!(
    "c001020304000c00010504000207060001ffff02090004111111111111111111",
    "111111111111110700032f0400016666e63e9a99193f3333f33f4c0505050505",
    "0505050505050505050505050505050505050505050505050505050505050505",
    "0505050505050505050505050505050505050505050505050505050505050505",
    "0505050505050534120002100003100001010001020001646400020102030405",
    "060703000104000105000103000109090901081c000146697273744e616d6520",
    "535452494e47205257205356204c6f7269000102000161620368690001010203",
    "0402750002010001666666666666666666666666666666667777777777777777",
    "77777777777777770002803f0100034000190a0004b0b0b0b0b0b0b0b0b0b0b0",
    "b0b0b0b0b00700032f0400016666e63e9a99193f3333f33f4c05050505050505",
    "0505050505050505050505050505050505050505050505050505050505050505",
    "0505050505050505050505050505050505050505050505050505050505050505",
    "0505050505000410000310000101000102000164640002010203040506070300",
    "0104000105000103000109090901080002020001616203686900010102030402",
    "7500020100016666666666666666666666666666666677777777777777777777",
    "7777777777770002803f010003400019",
);

#[test]
fn what_an_avatar_is_attached_to() {
    let avatar = SceneObject {
        number: 9,
        id: ObjectId(AGENT.agent_id),
        parent: 0x1234,
        state: 0,
        item: None,
    };
    let seat = SceneObject {
        number: 10,
        id: ObjectId([0xb0; 16]),
        parent: 0,
        state: 0,
        item: None,
    };
    let message = read(SEATED_AVATAR_AND_SEAT);
    assert_eq!(message, Message::ObjectUpdate(vec![avatar, seat]));
    let sent = Packet::new(1, message.clone()).encode().unwrap();
    assert_eq!(Packet::decode(&sent).unwrap().message, message);

    let wire = bytes(SEATED_AVATAR_AND_SEAT);
    for end in 7..wire.len() {
        match Packet::decode(&wire[..end]) {
            Ok(packet) => assert_eq!(
                packet.message,
                Message::Unknown {
                    id: 12,
                    payload: Vec::new()
                }
            ),
            Err(error) => assert_eq!(error, Error::InvalidZeroRun),
        }
    }
}

fn announced(number: u32, yours: bool) -> AnnouncedObject {
    AnnouncedObject { number, yours }
}

fn badge() -> SceneObject {
    SceneObject {
        number: 0x0102,
        id: ObjectId([0xb0; 16]),
        parent: 9,
        state: 0x62,
        item: Some(ItemId([0xa5; 16])),
    }
}

const BADGE_ITEM: &[u8] = b"AttachItemID STRING RW SV a5a5a5a5-a5a5-a5a5-a5a5-a5a5a5a5a5a5\0";

/// Every optional part that OpenSimulator can put before the name values.
fn compressed_badge(name_values: &[u8]) -> Vec<u8> {
    let mut data = [0xb0; 16].to_vec();
    data.extend([0x02, 0x01, 0, 0, 9, 0x62]);
    data.extend([7; 42]);
    data.extend(0x3be_u32.to_le_bytes());
    data.extend([7; 16 + 12]);
    data.extend([9, 0, 0, 0]);
    data.push(7);
    data.extend(b"Text\0");
    data.extend([7; 4]);
    data.extend(b"https://example.invalid\0");
    data.extend([7; 86]);
    data.extend([2, 0x30, 0, 3, 0, 0, 0, 7, 7, 7, 0x20, 0, 0, 0, 0, 0]);
    data.extend([7; 25]);
    data.extend(name_values);
    data.extend([7; 60]);
    data
}

fn compressed_update(blocks: &[&[u8]]) -> Vec<u8> {
    let mut wire = bytes("4001020304000d");
    wire.extend([7; 10]);
    wire.push(blocks.len().try_into().unwrap());
    for data in blocks {
        wire.extend([0x20, 7, 7, 7]);
        wire.extend(u16::try_from(data.len()).unwrap().to_le_bytes());
        wire.extend(*data);
    }
    wire
}

#[test]
fn what_an_avatar_wears() {
    let named = compressed_badge(&[b"Title STRING RW SV Boss\n", BADGE_ITEM].concat());
    let nameless = compressed_badge(b"AttachItemID STRING RW SV nothing\0");
    let wire = compressed_update(&[&named, &named[..60], &nameless]);
    let without_item = SceneObject {
        item: None,
        ..badge()
    };
    let message = Packet::decode(&wire).unwrap().message;
    assert_eq!(
        message,
        Message::ObjectUpdateCompressed {
            objects: vec![badge(), without_item.clone()],
            unread: vec![announced(0x0102, true)],
        }
    );
    for message in [message, Message::ObjectUpdate(vec![badge(), without_item])] {
        let sent = Packet::new(1, message.clone()).encode().unwrap();
        assert_eq!(Packet::decode(&sent).unwrap().message, message);
    }
    let unreadable = compressed_update(&[&named[..18]]);
    assert_eq!(
        Packet::decode(&unreadable).unwrap().message,
        Message::Unknown {
            id: 13,
            payload: Vec::new()
        }
    );
}

#[test]
fn objects_by_number() {
    sample(
        concat!(
            "4001020304000e0000000000000000000002",
            "020100000000000020000000",
            "030000000000000000000000"
        ),
        Message::ObjectUpdateCached(vec![announced(0x0102, true), announced(3, false)]),
    );
    sample(
        "40010203040010020201000003000000",
        Message::KillObject(vec![0x0102, 3]),
    );
    sample(
        concat!(
            "c0010203 0400ff03",
            "11111111111111111111111111111111",
            "22222222222222222222222222222222",
            "02 0001 0201 0003 03 0003"
        )
        .replace(' ', "")
        .as_str(),
        Message::RequestMultipleObjects {
            agent: AGENT,
            objects: vec![0x0102, 3],
        },
    );
}

fn hat() -> WearItem {
    WearItem {
        item: ItemId([0xa5; 16]),
        flags: 1,
        group_mask: 2,
        everyone_mask: 3,
        next_owner_mask: 0x0008_e000,
        name: "Hat".into(),
        description: "Red".into(),
    }
}

#[test]
fn asking_to_wear_an_item() {
    sample(
        concat!(
            "c0010203 0400ffff 018b",
            "11111111111111111111111111111111",
            "22222222222222222222222222222222",
            "a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5",
            "11111111111111111111111111111111",
            "80 01 0003 02 0003 03 0004 e008 0001",
            "04 486174 0001 04 526564 0001"
        )
        .replace(' ', "")
        .as_str(),
        Message::RezSingleAttachmentFromInv {
            agent: AGENT,
            wear: hat(),
        },
    );
}

#[test]
fn which_attachments_an_appearance_lists() {
    let mut wire = bytes("400102030400ffff009e");
    wire.extend([0x11; 16]);
    wire.push(0);
    wire.extend([3, 0, 7, 7, 7]);
    wire.extend([2, 7, 7]);
    wire.push(1);
    wire.extend([7; 9]);
    wire.push(1);
    wire.extend([7; 12]);
    let read = |wire: &[u8]| Packet::decode(wire).unwrap().message;
    let appearance = |attachments| Message::AvatarAppearance {
        avatar: ObjectId([0x11; 16]),
        attachments,
    };
    assert_eq!(read(&wire), appearance(None));
    let listed = Some(vec![ObjectId([7; 16]); 2]);
    wire.push(2);
    wire.extend([7; 34]);
    assert_eq!(read(&wire), appearance(listed.clone()));
    for message in [None, Some(vec![]), listed].map(appearance) {
        let sent = Packet::new(1, message.clone()).encode().unwrap();
        assert_eq!(read(&sent), message);
    }
}

#[test]
fn debug_output_names_no_object_or_avatar() {
    let shown = format!("{:?}", read(SEATED_AVATAR_AND_SEAT));
    assert_eq!(
        shown,
        "ObjectUpdate([\
         SceneObject { number: 9, id: ObjectId([hidden]), parent: 4660, state: 0, item: None }, \
         SceneObject { number: 10, id: ObjectId([hidden]), parent: 0, state: 0, item: None }])"
    );
    let badge = format!("{:?}", Message::ObjectUpdate(vec![badge()]));
    assert!(badge.contains("item: Some(ItemId([hidden]))"), "{badge}");
    assert_eq!(format!("{:?}", hat()), "WearItem([hidden])");
    let sit = format!("{:?}", Message::AgentSit(AGENT));
    assert_eq!(sit, "AgentSit(AgentData([hidden]))");
    let alert = Alert {
        message: "No room to sit on b0b0b0b0-b0b0-b0b0-b0b0-b0b0b0b0b0b0".into(),
        notices: vec![],
    };
    let alert = format!("{:?}", Message::AlertMessage(alert));
    assert_eq!(alert, "AlertMessage(Alert([hidden]))");
    let mut session = Session::new();
    session.start_login().unwrap();
    let pass = SessionPass {
        agent: AGENT,
        circuit_code: 1,
    };
    session.login_succeeded(pass, Duration::ZERO).unwrap();
    assert_eq!(format!("{session:?}"), "Session([hidden])");
}

#[test]
fn region_handshake() {
    sample(
        concat!(
            "c00102030400ffff000194674523811505c38e6c650001333333333333333333",
            "33333333333333010002a4410002a03f55555555555555555555555555555555",
            "0010010101010101010101010101010101010202020202020202020202020202",
            "0202030303030303030303030303030303030404040404040404040404040404",
            "0404050505050505050505050505050505050606060606060606060606060606",
            "0606070707070707070707070707070707070002803f00034000024040000280",
            "400002a0400002c0400002e04000034144444444444444444444444444444444",
            "7b0003c801000205456173740001034131000105546573740001016745238102",
            "0003030003010003",
        ),
        Message::RegionHandshake(Box::new(RegionHandshake {
            region_flags: 0x81234567,
            sim_access: 21,
            sim_name: "Île".into(),
            sim_owner: [0x33; 16],
            is_estate_manager: true,
            water_height: 20.5,
            billable_factor: 1.25,
            cache_id: [0x55; 16],
            terrain_base: [[0; 16], [1; 16], [2; 16], [3; 16]],
            terrain_detail: [[4; 16], [5; 16], [6; 16], [7; 16]],
            terrain_start_height: [1., 2., 3., 4.],
            terrain_height_range: [5., 6., 7., 8.],
            region_id: [0x44; 16],
            cpu_class_id: 123,
            cpu_ratio: 456,
            colo_name: "East".into(),
            product_sku: "A1".into(),
            product_name: "Test".into(),
            region_info4: Some(vec![(0x2_81234567, 0x1_00000003)]),
        })),
    );
    sample(
        concat!(
            "c00102030400ffff000195111111111111111111111111111111112222222222",
            "2222222222222222222222050003",
        ),
        Message::RegionHandshakeReply {
            agent: AGENT,
            flags: 5,
        },
    );
}

#[test]
fn leaving_a_region() {
    sample(
        concat!(
            "400102030400ffff00fc11111111111111111111111111111111222222222222",
            "22222222222222222222",
        ),
        Message::LogoutRequest { agent: AGENT },
    );
    sample(
        concat!(
            "c00102030400ffff0001fd111111111111111111111111111111112222222222",
            "2222222222222222222222026666666666666666666666666666666677777777",
            "777777777777777777777777",
        ),
        Message::LogoutReply {
            agent: AGENT,
            inventory: vec![[0x66; 16], [0x77; 16]],
        },
    );
    sample("400102030400fffffffd", Message::CloseCircuit);
    sample(
        concat!(
            "400102030400ffff00a300000000000011111111111111111111111111111111",
            "22222222222222222222222222222222040042796500",
        ),
        Message::KickUser {
            target_ip: [0; 4],
            target_port: 0,
            agent: AGENT,
            reason: "Bye".into(),
        },
    );
}

#[test]
fn nearby_chat() {
    sample(
        concat!(
            "c00102030400ffff000150111111111111111111111111111111112222222222",
            "222222222222222222222213000148656c6c6f2c20e4b896e7958c20f09f8c99",
            "0001017929edff",
        ),
        Message::ChatFromViewer {
            agent: AGENT,
            message: CHAT.into(),
            chat_type: 1,
            channel: -1234567,
        },
    );
    sample(
        concat!(
            "400102030400ffff008b0e5a6fc3ab205265736964656e740033333333333333",
            "333333333333333333555555555555555555555555555555550200010000f742",
            "000035420000b641130048656c6c6f2c20e4b896e7958c20f09f8c9900",
        ),
        Message::ChatFromSimulator {
            from_name: NAME.into(),
            source_id: [0x33; 16],
            owner_id: [0x55; 16],
            source_type: 2,
            chat_type: 0,
            audible: 1,
            position: POSITION,
            message: CHAT.into(),
        },
    );
}

#[test]
fn instant_message() {
    let mut wire = sample(
        concat!(
            "c00102030400ffff0001fe111111111111111111111111111111112222222222",
            "2222222222222222222222000133333333333333333333333333333333785634",
            "12444444444444444444444444444444440002f742000235420002b641010001",
            "88888888888888888888888888888888cdab89670e5a6fc3ab20526573696465",
            "6e7400010c000150726976c3a920f09f8c8a0001050002ff0001807e78563412",
        ),
        Message::ImprovedInstantMessage(InstantMessage {
            agent: AGENT,
            from_group: false,
            to_agent_id: [0x33; 16],
            parent_estate_id: 0x12345678,
            region_id: [0x44; 16],
            position: POSITION,
            offline: 1,
            dialog: 0,
            id: [0x88; 16],
            timestamp: 0x6789abcd,
            from_agent_name: NAME.into(),
            message: "Privé 🌊".into(),
            binary_bucket: vec![0, 255, 0, 128, 126],
            estate: Some(Estate {
                estate_id: 0x12345678,
                metadata: None,
            }),
        }),
    );

    wire.extend([2, 2, 0, 2, 0xff, 0, 2]);
    let extended = Packet::decode(&wire).unwrap();
    let Message::ImprovedInstantMessage(im) = &extended.message else {
        panic!()
    };
    assert_eq!(
        im.estate.as_ref().unwrap().metadata,
        Some(vec![vec![0, 255], vec![]])
    );
    assert_eq!(extended.encode().unwrap(), wire);
    wire.pop();
    assert!(Packet::decode(&wire).is_err());
}

#[test]
fn avatar_properties() {
    sample(
        concat!(
            "400102030400ffff00a911111111111111111111111111111111222222222222",
            "2222222222222222222233333333333333333333333333333333",
        ),
        Message::AvatarPropertiesRequest {
            agent: AGENT,
            avatar_id: [0x33; 16],
        },
    );
    sample(
        concat!(
            "c00102030400ffff0001ab111111111111111111111111111111113333333333",
            "3333333333333333333333444444444444444444444444444444445555555555",
            "5555555555555555555555666666666666666666666666666666660800014869",
            "20f09f8c8a0001064f74686572000109312f322f323032300001086578616d70",
            "6c650001030100010278563412",
        ),
        Message::AvatarPropertiesReply(AvatarProperties {
            agent_id: AGENT.agent_id,
            avatar_id: [0x33; 16],
            image_id: [0x44; 16],
            first_life_image_id: [0x55; 16],
            partner_id: [0x66; 16],
            about: "Hi 🌊".into(),
            first_life_about: "Other".into(),
            born_on: "1/2/2020".into(),
            profile_url: "example".into(),
            charter_member: vec![1, 0, 2],
            flags: 0x12345678,
        }),
    );
}

#[test]
fn presence_and_offline_retrieval() {
    sample(
        "400102030400ffff00ff1111111111111111111111111111111122222222222222222222222222222222",
        Message::RetrieveInstantMessages(AGENT),
    );
    sample(
        "400102030400ffff0142021111111111111111111111111111111122222222222222222222222222222222",
        Message::OnlineNotification(vec![[0x11; 16], [0x22; 16]]),
    );
    sample(
        "400102030400ffff01430122222222222222222222222222222222",
        Message::OfflineNotification(vec![[0x22; 16]]),
    );
}

#[test]
fn asking_for_groups() {
    sample(
        "400102030400ffff01821111111111111111111111111111111122222222222222222222222222222222",
        Message::AgentDataUpdateRequest(AGENT),
    );
}

#[test]
fn account_name_lookup() {
    sample(
        "400102030400ffff00eb0122222222222222222222222222222222",
        Message::UuidNameRequest(vec![[0x22; 16]]),
    );
    sample(
        "400102030400ffff00ec01222222222222222222222222222222220441646100095265736964656e7400",
        Message::UuidNameReply(vec![([0x22; 16], "Ada".into(), "Resident".into())]),
    );
}

#[test]
fn finding_a_region_by_name() {
    sample(
        concat!(
            "400102030400ffff019811111111111111111111111111111111222222222222",
            "222222222222222222220000000000000000000b4d6f6f6e20436166c3a900",
        ),
        Message::MapNameRequest {
            agent: AGENT,
            name: "Moon Café".into(),
        },
    );
    sample(
        concat!(
            "400102030400ffff0199111111111111111111111111111111110200000002e8",
            "03e90307486172626f72000d0403020114033333333333333333333333333333",
            "33330000000007686172626f7200ff0000000000000000000000000000000000",
            "0000000000",
        ),
        Message::MapBlockReply {
            agent_id: AGENT.agent_id,
            flags: 2,
            regions: vec![
                MapBlock {
                    x: 1000,
                    y: 1001,
                    name: "Harbor".into(),
                    access: 13,
                    region_flags: 0x01020304,
                    water_height: 20,
                    agents: 3,
                    image_id: [0x33; 16],
                },
                MapBlock {
                    x: 0,
                    y: 0,
                    name: "harbor".into(),
                    access: 255,
                    region_flags: 0,
                    water_height: 0,
                    agents: 0,
                    image_id: [0; 16],
                },
            ],
        },
    );
}

#[test]
fn teleport_request_cancel_and_failure() {
    sample(
        concat!(
            "400102030400ffff003f11111111111111111111111111111111222222222222",
            "2222222222222222222200e9030000e803000000f742000035420000b6410000",
            "803f0000000000000000",
        ),
        Message::TeleportLocationRequest {
            agent: AGENT,
            region_handle: 0x0003e800_0003e900,
            position: POSITION,
            look_at: [1., 0., 0.],
        },
    );
    sample(
        concat!(
            "400102030400ffff004811111111111111111111111111111111222222222222",
            "22222222222222222222",
        ),
        Message::TeleportCancel(AGENT),
    );
    sample(
        concat!(
            "400102030400ffff004a111111111111111111111111111111110c526567696f",
            "6e2066756c6c0000",
        ),
        Message::TeleportFailed {
            agent_id: AGENT.agent_id,
            reason: "Region full".into(),
        },
    );
}
