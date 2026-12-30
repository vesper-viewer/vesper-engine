// SPDX-License-Identifier: MPL-2.0
use crate::{
    Error,
    wire::{Reader, Writer, count, text},
};

pub type Uuid = [u8; 16];

/// The avatar and its session. `Debug` hides both.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AgentData {
    pub agent_id: Uuid,
    pub session_id: Uuid,
}

impl std::fmt::Debug for AgentData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AgentData([hidden])")
    }
}

impl AgentData {
    fn read(r: &mut Reader) -> Result<Self, Error> {
        Ok(Self {
            agent_id: r.array()?,
            session_id: r.array()?,
        })
    }

    fn write(&self, w: &mut Writer) {
        w.0.extend(self.agent_id);
        w.0.extend(self.session_id);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RegionHandshake {
    pub region_flags: u32,
    pub sim_access: u8,
    pub sim_name: String,
    pub sim_owner: Uuid,
    pub is_estate_manager: bool,
    pub water_height: f32,
    pub billable_factor: f32,
    pub cache_id: Uuid,
    pub terrain_base: [Uuid; 4],
    pub terrain_detail: [Uuid; 4],
    pub terrain_start_height: [f32; 4],
    pub terrain_height_range: [f32; 4],
    pub region_id: Uuid,
    pub cpu_class_id: i32,
    pub cpu_ratio: i32,
    pub colo_name: String,
    pub product_sku: String,
    pub product_name: String,
    /// Pairs of extended region flags and protocol bits, if the simulator sent RegionInfo4.
    pub region_info4: Option<Vec<(u64, u64)>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstantMessage {
    pub agent: AgentData,
    pub from_group: bool,
    pub to_agent_id: Uuid,
    pub parent_estate_id: u32,
    pub region_id: Uuid,
    pub position: [f32; 3],
    pub offline: u8,
    pub dialog: u8,
    pub id: Uuid,
    pub timestamp: u32,
    pub from_agent_name: String,
    pub message: String,
    pub binary_bucket: Vec<u8>,
    /// Older senders omit the estate block or stop before the metadata count.
    pub estate: Option<Estate>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Estate {
    pub estate_id: u32,
    pub metadata: Option<Vec<Vec<u8>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AvatarProperties {
    pub agent_id: Uuid,
    pub avatar_id: Uuid,
    pub image_id: Uuid,
    pub first_life_image_id: Uuid,
    pub partner_id: Uuid,
    pub about: String,
    pub first_life_about: String,
    pub born_on: String,
    pub profile_url: String,
    pub charter_member: Vec<u8>,
    pub flags: u32,
}

/// Where every avatar in the region is. Each position belongs to the avatar at the same index.
/// `Debug` hides them all.
#[derive(Clone, PartialEq, Eq)]
pub struct CoarseLocations {
    /// East and north in meters, then height in units of four meters.
    pub positions: Vec<[u8; 3]>,
    /// The index of the avatar who gets this message, or -1.
    pub you: i16,
    /// The index of an avatar being tracked, or -1.
    pub prey: i16,
    pub avatars: Vec<Uuid>,
}

impl std::fmt::Debug for CoarseLocations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CoarseLocations([hidden])")
    }
}

/// Names an object in a region. `Debug` hides it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ObjectId(pub Uuid);

impl std::fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ObjectId([hidden])")
    }
}

/// Names an item in an inventory. `Debug` hides it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ItemId(pub Uuid);

impl std::fmt::Debug for ItemId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ItemId([hidden])")
    }
}

/// An object or avatar as its region describes it, without looks or position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneObject {
    /// The region's own number for this object.
    pub number: u32,
    /// For an avatar, the avatar's ID.
    pub id: ObjectId,
    /// The number of what this is attached to, or zero. An avatar is attached to what it sits on,
    /// and what an avatar wears is attached to the avatar.
    pub parent: u32,
    /// For something worn, the place on the body with the two halves of the byte swapped.
    pub state: u8,
    /// For something worn, the inventory item it came from.
    pub item: Option<ItemId>,
}

/// An object that the region named and did not describe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnnouncedObject {
    pub number: u32,
    /// Whether the region says that this avatar owns it.
    pub yours: bool,
}

impl AnnouncedObject {
    /// LibreMetaverse's `PrimFlags.ObjectYouOwner`.
    const YOURS: u32 = 0x20;

    fn new(number: u32, flags: u32) -> Self {
        Self {
            number,
            yours: flags & Self::YOURS != 0,
        }
    }

    fn flags(self) -> [u8; 4] {
        (u32::from(self.yours) * Self::YOURS).to_le_bytes()
    }
}

/// An inventory item to wear, as the inventory describes it. `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct WearItem {
    pub item: ItemId,
    pub flags: u32,
    pub group_mask: u32,
    pub everyone_mask: u32,
    pub next_owner_mask: u32,
    pub name: String,
    pub description: String,
}

impl std::fmt::Debug for WearItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WearItem([hidden])")
    }
}

/// What a region tells the avatar. `Debug` hides it, because it can name objects and avatars.
#[derive(Clone, PartialEq, Eq)]
pub struct Alert {
    pub message: String,
    /// The names of the notices that a viewer can translate.
    pub notices: Vec<String>,
}

impl std::fmt::Debug for Alert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Alert([hidden])")
    }
}

impl Alert {
    /// Whether the text or the name of a notice has one of these lowercase words.
    pub(crate) fn has_word(&self, words: &[&str]) -> bool {
        let mut texts = std::iter::once(&self.message).chain(&self.notices);
        texts.any(|text| {
            let text = words_and_notice_name_parts(text);
            text.split(' ').any(|word| words.contains(&word))
        })
    }
}

fn words_and_notice_name_parts(text: &str) -> String {
    let mut words = String::new();
    let mut after_lowercase = false;
    for c in text.chars() {
        if !c.is_alphabetic() || (c.is_uppercase() && after_lowercase) {
            words.push(' ');
        }
        words.extend(c.to_lowercase().filter(|c| c.is_alphabetic()));
        after_lowercase = c.is_lowercase();
    }
    words
}

/// One region on the world map. Coordinates count regions, not meters.
#[derive(Clone, Debug, PartialEq)]
pub struct MapBlock {
    pub x: u16,
    pub y: u16,
    pub name: String,
    pub access: u8,
    pub region_flags: u32,
    pub water_height: u8,
    pub agents: u8,
    pub image_id: Uuid,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    PacketAck(Vec<u32>),
    StartPingCheck {
        ping_id: u8,
        oldest_unacked: u32,
    },
    CompletePingCheck {
        ping_id: u8,
    },
    UseCircuitCode {
        agent: AgentData,
        circuit_code: u32,
    },
    CompleteAgentMovement {
        agent: AgentData,
        circuit_code: u32,
    },
    AgentMovementComplete {
        agent: AgentData,
        position: [f32; 3],
        look_at: [f32; 3],
        region_handle: u64,
        timestamp: u32,
        channel_version: String,
    },
    RegionHandshake(Box<RegionHandshake>),
    RegionHandshakeReply {
        agent: AgentData,
        flags: u32,
    },
    LogoutRequest {
        agent: AgentData,
    },
    LogoutReply {
        agent: AgentData,
        inventory: Vec<Uuid>,
    },
    CloseCircuit,
    KickUser {
        target_ip: [u8; 4],
        target_port: u16,
        agent: AgentData,
        reason: String,
    },
    ChatFromViewer {
        agent: AgentData,
        message: String,
        chat_type: u8,
        channel: i32,
    },
    ChatFromSimulator {
        from_name: String,
        source_id: Uuid,
        owner_id: Uuid,
        source_type: u8,
        chat_type: u8,
        audible: u8,
        position: [f32; 3],
        message: String,
    },
    ImprovedInstantMessage(InstantMessage),
    RetrieveInstantMessages(AgentData),
    /// Asks for the avatar's own data and groups again. It changes nothing.
    AgentDataUpdateRequest(AgentData),
    UuidNameRequest(Vec<Uuid>),
    UuidNameReply(Vec<(Uuid, String, String)>),
    OnlineNotification(Vec<Uuid>),
    OfflineNotification(Vec<Uuid>),
    AvatarPropertiesRequest {
        agent: AgentData,
        avatar_id: Uuid,
    },
    AvatarPropertiesReply(AvatarProperties),
    /// The simulator fills in the request's flags, estate and god status itself.
    MapNameRequest {
        agent: AgentData,
        name: String,
    },
    MapBlockReply {
        agent_id: Uuid,
        flags: u32,
        regions: Vec<MapBlock>,
    },
    TeleportLocationRequest {
        agent: AgentData,
        region_handle: u64,
        position: [f32; 3],
        look_at: [f32; 3],
    },
    TeleportCancel(AgentData),
    TeleportFailed {
        agent_id: Uuid,
        reason: String,
    },
    /// Simulators send this unasked. An unreadable one decodes as an empty
    /// [`Unknown`](Self::Unknown). The circuit still counts and acknowledges it, and `Debug` cannot
    /// show who is where.
    CoarseLocationUpdate(CoarseLocations),
    /// Asks to sit on an object, at the seat position the object itself defines.
    AgentRequestSit {
        agent: AgentData,
        object: ObjectId,
    },
    /// Takes the seat that an [`AvatarSitResponse`](Self::AvatarSitResponse) offered.
    AgentSit(AgentData),
    /// The region offers a seat on this object. Where the seat and the camera go is left out.
    /// An unreadable one decodes like [`CoarseLocationUpdate`](Self::CoarseLocationUpdate).
    AvatarSitResponse(ObjectId),
    /// What the avatar's controls are doing and where the camera is, in meters from the region's
    /// corner. The avatar faces east and the view is as short as it can be.
    AgentUpdate {
        agent: AgentData,
        camera: [f32; 3],
        control_flags: u32,
    },
    /// How much of each kind of data the region may send, in bits per second. In order: resent
    /// packets, land, wind, clouds, objects, textures and assets.
    AgentThrottle {
        agent: AgentData,
        circuit_code: u32,
        rates: [f32; 7],
    },
    /// Simulators send this unasked. An unreadable one decodes like
    /// [`CoarseLocationUpdate`](Self::CoarseLocationUpdate).
    ObjectUpdate(Vec<SceneObject>),
    /// The same in another form. An object that cannot be read is only announced. An unreadable
    /// message decodes like [`CoarseLocationUpdate`](Self::CoarseLocationUpdate).
    ObjectUpdateCompressed {
        objects: Vec<SceneObject>,
        unread: Vec<AnnouncedObject>,
    },
    /// Objects that the region expects the avatar to remember from an earlier visit. An unreadable
    /// one decodes like [`CoarseLocationUpdate`](Self::CoarseLocationUpdate).
    ObjectUpdateCached(Vec<AnnouncedObject>),
    /// Asks the region to describe the objects with these numbers.
    RequestMultipleObjects {
        agent: AgentData,
        objects: Vec<u32>,
    },
    /// The objects with these numbers are gone. An unreadable one decodes like
    /// [`CoarseLocationUpdate`](Self::CoarseLocationUpdate).
    KillObject(Vec<u32>),
    /// Asks to wear an item where it was last worn, next to anything already there.
    RezSingleAttachmentFromInv {
        agent: AgentData,
        wear: WearItem,
    },
    /// The attachments that the region lists for an avatar, if it does. Linden Lab does not say
    /// whether the IDs name objects or inventory items. Looks are left out.
    /// An unreadable one decodes like [`CoarseLocationUpdate`](Self::CoarseLocationUpdate).
    AvatarAppearance {
        avatar: ObjectId,
        attachments: Option<Vec<ObjectId>>,
    },
    /// The region tells this avatar something. An unreadable one decodes like
    /// [`CoarseLocationUpdate`](Self::CoarseLocationUpdate).
    AlertMessage(Alert),
    /// The ID includes the frequency prefix. The payload excludes appended ACKs.
    Unknown {
        id: u32,
        payload: Vec<u8>,
    },
}

const START_PING: u32 = 1;
const COMPLETE_PING: u32 = 2;
const AGENT_UPDATE: u32 = 4;
const REQUEST_SIT: u32 = 6;
const SIT: u32 = 7;
pub(crate) const OBJECT_UPDATE: u32 = 12;
pub(crate) const OBJECT_UPDATE_COMPRESSED: u32 = 13;
pub(crate) const OBJECT_UPDATE_CACHED: u32 = 14;
pub(crate) const OBJECT_UPDATE_SHORT: u32 = 15;
pub(crate) const KILL_OBJECT: u32 = 16;
pub(crate) const SIT_RESPONSE: u32 = 21;
const REQUEST_OBJECTS: u32 = 0xff03;
const COARSE_LOCATIONS: u32 = 0xff06;
const USE_CIRCUIT: u32 = 0xffff_0003;
const VIEWER_CHAT: u32 = 0xffff_0050;
const THROTTLE: u32 = 0xffff_0051;
const SIM_CHAT: u32 = 0xffff_008b;
const ALERT: u32 = 0xffff_0086;
const HANDSHAKE: u32 = 0xffff_0094;
const HANDSHAKE_REPLY: u32 = 0xffff_0095;
const TELEPORT_REQUEST: u32 = 0xffff_003f;
const TELEPORT_CANCEL: u32 = 0xffff_0048;
const TELEPORT_FAILED: u32 = 0xffff_004a;
const KICK: u32 = 0xffff_00a3;
const APPEARANCE: u32 = 0xffff_009e;
const PROFILE_REQUEST: u32 = 0xffff_00a9;
const PROFILE_REPLY: u32 = 0xffff_00ab;
const COMPLETE_MOVEMENT: u32 = 0xffff_00f9;
const MOVEMENT_COMPLETE: u32 = 0xffff_00fa;
const LOGOUT: u32 = 0xffff_00fc;
const LOGOUT_REPLY: u32 = 0xffff_00fd;
const IM: u32 = 0xffff_00fe;
const NAME_REQUEST: u32 = 0xffff_00eb;
const NAME_REPLY: u32 = 0xffff_00ec;
const RETRIEVE: u32 = 0xffff_00ff;
const ONLINE: u32 = 0xffff_0142;
const OFFLINE: u32 = 0xffff_0143;
const AGENT_DATA_REQUEST: u32 = 0xffff_0182;
const WEAR_ITEM: u32 = 0xffff_018b;
const MAP_NAME_REQUEST: u32 = 0xffff_0198;
const MAP_BLOCK_REPLY: u32 = 0xffff_0199;
const ACK: u32 = 0xffff_fffb;
const CLOSE: u32 = 0xffff_fffd;

/// Wear an item where it was last worn, and leave on what is there (OpenSimulator's
/// `RezSingleAttachmentFromInventory`, LibreMetaverse's `ATTACHMENT_ADD`).
const ADD_AT_LAST_POINT: u8 = 0x80;

/// Enough for the region to report the avatar herself, and it reports few other objects.
/// OpenSimulator treats it as 32 (`ScenePresence.DrawDistance`).
const VIEW_METERS: f32 = 1.;

pub(crate) fn read_id(r: &mut Reader) -> Result<u32, Error> {
    let id = match r.byte()? {
        0xff => match r.byte()? {
            0xff => 0xffff_0000 | u32::from(u16::from_be_bytes(r.array()?)),
            byte => 0xff00 | u32::from(byte),
        },
        byte => u32::from(byte),
    };
    match id {
        0 | 0xff00 | 0xffff_0000 => Err(Error::InvalidMessageId),
        _ => Ok(id),
    }
}

impl Message {
    pub(crate) fn decode(id: u32, mut r: Reader) -> Result<Self, Error> {
        Ok(match id {
            ACK => Self::PacketAck(if r.0.is_empty() {
                Vec::new()
            } else {
                r.blocks(|r| r.u32())?
            }),
            START_PING => Self::StartPingCheck {
                ping_id: r.byte()?,
                oldest_unacked: r.u32()?,
            },
            COMPLETE_PING => Self::CompletePingCheck { ping_id: r.byte()? },
            USE_CIRCUIT => Self::UseCircuitCode {
                circuit_code: r.u32()?,
                agent: AgentData {
                    session_id: r.array()?,
                    agent_id: r.array()?,
                },
            },
            COMPLETE_MOVEMENT => Self::CompleteAgentMovement {
                agent: AgentData::read(&mut r)?,
                circuit_code: r.u32()?,
            },
            MOVEMENT_COMPLETE => Self::AgentMovementComplete {
                agent: AgentData::read(&mut r)?,
                position: r.floats()?,
                look_at: r.floats()?,
                region_handle: u64::from_le_bytes(r.array()?),
                timestamp: r.u32()?,
                channel_version: text(r.long()?)?,
            },
            HANDSHAKE => Self::RegionHandshake(Box::new(RegionHandshake::read(&mut r)?)),
            HANDSHAKE_REPLY => Self::RegionHandshakeReply {
                agent: AgentData::read(&mut r)?,
                flags: r.u32()?,
            },
            LOGOUT => Self::LogoutRequest {
                agent: AgentData::read(&mut r)?,
            },
            LOGOUT_REPLY => Self::LogoutReply {
                agent: AgentData::read(&mut r)?,
                inventory: if r.0.is_empty() {
                    Vec::new()
                } else {
                    r.blocks(|r| r.array())?
                },
            },
            CLOSE => Self::CloseCircuit,
            KICK => Self::KickUser {
                target_ip: r.array()?,
                target_port: u16::from_be_bytes(r.array()?),
                agent: AgentData::read(&mut r)?,
                reason: text(r.long()?)?,
            },
            VIEWER_CHAT => Self::ChatFromViewer {
                agent: AgentData::read(&mut r)?,
                message: text(r.long()?)?,
                chat_type: r.byte()?,
                channel: i32::from_le_bytes(r.array()?),
            },
            SIM_CHAT => Self::ChatFromSimulator {
                from_name: text(r.short()?)?,
                source_id: r.array()?,
                owner_id: r.array()?,
                source_type: r.byte()?,
                chat_type: r.byte()?,
                audible: r.byte()?,
                position: r.floats()?,
                message: text(r.long()?)?,
            },
            PROFILE_REQUEST => Self::AvatarPropertiesRequest {
                agent: AgentData::read(&mut r)?,
                avatar_id: r.array()?,
            },
            PROFILE_REPLY => Self::AvatarPropertiesReply(AvatarProperties {
                agent_id: r.array()?,
                avatar_id: r.array()?,
                image_id: r.array()?,
                first_life_image_id: r.array()?,
                partner_id: r.array()?,
                about: text(r.long()?)?,
                first_life_about: text(r.short()?)?,
                born_on: text(r.short()?)?,
                profile_url: text(r.short()?)?,
                charter_member: r.short()?.to_vec(),
                flags: r.u32()?,
            }),
            RETRIEVE => Self::RetrieveInstantMessages(AgentData::read(&mut r)?),
            AGENT_DATA_REQUEST => Self::AgentDataUpdateRequest(AgentData::read(&mut r)?),
            NAME_REQUEST => Self::UuidNameRequest(r.blocks(Reader::array)?),
            NAME_REPLY => Self::UuidNameReply(
                r.blocks(|r| Ok((r.array()?, text(r.short()?)?, text(r.short()?)?)))?,
            ),
            ONLINE => Self::OnlineNotification(r.blocks(Reader::array)?),
            OFFLINE => Self::OfflineNotification(r.blocks(Reader::array)?),
            IM => Self::ImprovedInstantMessage(InstantMessage::read(&mut r)?),
            MAP_NAME_REQUEST => {
                let agent = AgentData::read(&mut r)?;
                let _filled_in_by_the_simulator: [u8; 9] = r.array()?;
                Self::MapNameRequest {
                    agent,
                    name: text(r.short()?)?,
                }
            }
            MAP_BLOCK_REPLY => Self::MapBlockReply {
                agent_id: r.array()?,
                flags: r.u32()?,
                regions: r.blocks(MapBlock::read)?,
            },
            TELEPORT_REQUEST => Self::TeleportLocationRequest {
                agent: AgentData::read(&mut r)?,
                region_handle: u64::from_le_bytes(r.array()?),
                position: r.floats()?,
                look_at: r.floats()?,
            },
            TELEPORT_CANCEL => Self::TeleportCancel(AgentData::read(&mut r)?),
            TELEPORT_FAILED => Self::TeleportFailed {
                agent_id: r.array()?,
                reason: text(r.short()?)?,
            },
            REQUEST_SIT => {
                let agent = AgentData::read(&mut r)?;
                let object = ObjectId(r.array()?);
                let _the_object_decides_where: [f32; 3] = r.floats()?;
                Self::AgentRequestSit { agent, object }
            }
            SIT => Self::AgentSit(AgentData::read(&mut r)?),
            AGENT_UPDATE => {
                let agent = AgentData::read(&mut r)?;
                let _rotations_and_state: [u8; 25] = r.array()?;
                let camera = r.floats()?;
                let _camera_axes_and_view: [u8; 40] = r.array()?;
                let control_flags = r.u32()?;
                let _flags = r.byte()?;
                Self::AgentUpdate {
                    agent,
                    camera,
                    control_flags,
                }
            }
            THROTTLE => {
                let agent = AgentData::read(&mut r)?;
                let circuit_code = r.u32()?;
                let _generation = r.u32()?;
                Self::AgentThrottle {
                    agent,
                    circuit_code,
                    rates: Reader(r.short()?).floats()?,
                }
            }
            REQUEST_OBJECTS => Self::RequestMultipleObjects {
                agent: AgentData::read(&mut r)?,
                objects: r.blocks(|r| {
                    let _describe_in_full = r.byte()?;
                    r.u32()
                })?,
            },
            WEAR_ITEM => Self::RezSingleAttachmentFromInv {
                agent: AgentData::read(&mut r)?,
                wear: WearItem::read(&mut r)?,
            },
            COARSE_LOCATIONS
            | SIT_RESPONSE
            | OBJECT_UPDATE
            | OBJECT_UPDATE_COMPRESSED
            | OBJECT_UPDATE_CACHED
            | KILL_OBJECT
            | APPEARANCE
            | ALERT => Self::read_unasked(id, r).unwrap_or(Self::Unknown {
                id,
                payload: Vec::new(),
            }),
            id => Self::Unknown {
                id,
                payload: r.0.to_vec(),
            },
        })
    }

    fn read_unasked(id: u32, mut r: Reader) -> Result<Self, Error> {
        Ok(match id {
            COARSE_LOCATIONS => Self::CoarseLocationUpdate(CoarseLocations::read(&mut r)?),
            SIT_RESPONSE => {
                let object = ObjectId(r.array()?);
                let _seat_and_camera: [u8; 50] = r.array()?;
                Self::AvatarSitResponse(object)
            }
            OBJECT_UPDATE => {
                let _region_and_time_dilation: [u8; 10] = r.array()?;
                Self::ObjectUpdate(r.blocks(SceneObject::read)?)
            }
            OBJECT_UPDATE_COMPRESSED => {
                let _region_and_time_dilation: [u8; 10] = r.array()?;
                let (mut objects, mut unread) = (Vec::new(), Vec::new());
                r.blocks(|r| {
                    let flags = r.u32()?;
                    let data = r.long()?;
                    match SceneObject::read_compressed(&mut Reader(data)) {
                        Ok(object) => objects.push(object),
                        Err(_) => {
                            let mut start = Reader(data);
                            let _id: Uuid = start.array()?;
                            unread.push(AnnouncedObject::new(start.u32()?, flags));
                        }
                    }
                    Ok(())
                })?;
                Self::ObjectUpdateCompressed { objects, unread }
            }
            OBJECT_UPDATE_CACHED => {
                let _region_and_time_dilation: [u8; 10] = r.array()?;
                Self::ObjectUpdateCached(r.blocks(|r| {
                    let number = r.u32()?;
                    let _checksum = r.u32()?;
                    Ok(AnnouncedObject::new(number, r.u32()?))
                })?)
            }
            KILL_OBJECT => Self::KillObject(r.blocks(Reader::u32)?),
            APPEARANCE => {
                let avatar = ObjectId(r.array()?);
                let _is_trial = r.byte()?;
                let _looks = (r.long()?, r.short()?);
                let _version = r.blocks(Reader::array::<9>)?;
                let _hover = r.blocks(Reader::array::<12>)?;
                let attachments = if r.0.is_empty() {
                    None
                } else {
                    Some(r.blocks(|r| {
                        let id = ObjectId(r.array()?);
                        let _point = r.byte()?;
                        Ok(id)
                    })?)
                };
                Self::AvatarAppearance {
                    avatar,
                    attachments,
                }
            }
            _ => Self::AlertMessage(Alert {
                message: text(r.short()?)?,
                notices: if r.0.is_empty() {
                    Vec::new()
                } else {
                    r.blocks(|r| {
                        let name = text(r.short()?)?;
                        r.short()?;
                        Ok(name)
                    })?
                },
            }),
        })
    }

    pub(crate) fn encode(&self, w: &mut Writer, extra_header: &[u8]) -> Result<(), Error> {
        let start = |w: &mut Writer, id: u32| {
            let bytes = id.to_be_bytes();
            let prefix = match id {
                1..=0xfe => &bytes[3..],
                0xff01..=0xfffe => &bytes[2..],
                _ => &bytes[..],
            };
            w.0.extend(prefix);
            w.0.extend(extra_header);
        };
        match self {
            Self::PacketAck(acks) => {
                start(w, ACK);
                w.0.push(count(acks.len())?);
                for ack in acks {
                    w.0.extend(ack.to_le_bytes());
                }
            }
            Self::StartPingCheck {
                ping_id,
                oldest_unacked,
            } => {
                start(w, START_PING);
                w.0.push(*ping_id);
                w.0.extend(oldest_unacked.to_le_bytes());
            }
            Self::CompletePingCheck { ping_id } => {
                start(w, COMPLETE_PING);
                w.0.push(*ping_id);
            }
            Self::UseCircuitCode {
                agent,
                circuit_code,
            } => {
                start(w, USE_CIRCUIT);
                w.0.extend(circuit_code.to_le_bytes());
                w.0.extend(agent.session_id);
                w.0.extend(agent.agent_id);
            }
            Self::CompleteAgentMovement {
                agent,
                circuit_code,
            } => {
                start(w, COMPLETE_MOVEMENT);
                agent.write(w);
                w.0.extend(circuit_code.to_le_bytes());
            }
            Self::AgentMovementComplete {
                agent,
                position,
                look_at,
                region_handle,
                timestamp,
                channel_version,
            } => {
                start(w, MOVEMENT_COMPLETE);
                agent.write(w);
                w.floats(position);
                w.floats(look_at);
                w.0.extend(region_handle.to_le_bytes());
                w.0.extend(timestamp.to_le_bytes());
                w.text(channel_version, true)?;
            }
            Self::RegionHandshake(region) => {
                start(w, HANDSHAKE);
                region.write(w)?;
            }
            Self::RegionHandshakeReply { agent, flags } => {
                start(w, HANDSHAKE_REPLY);
                agent.write(w);
                w.0.extend(flags.to_le_bytes());
            }
            Self::LogoutRequest { agent } => {
                start(w, LOGOUT);
                agent.write(w);
            }
            Self::LogoutReply { agent, inventory } => {
                start(w, LOGOUT_REPLY);
                agent.write(w);
                w.0.push(count(inventory.len())?);
                w.0.extend(inventory.as_flattened());
            }
            Self::CloseCircuit => start(w, CLOSE),
            Self::KickUser {
                target_ip,
                target_port,
                agent,
                reason,
            } => {
                start(w, KICK);
                w.0.extend(target_ip);
                w.0.extend(target_port.to_be_bytes());
                agent.write(w);
                w.text(reason, true)?;
            }
            Self::ChatFromViewer {
                agent,
                message,
                chat_type,
                channel,
            } => {
                start(w, VIEWER_CHAT);
                agent.write(w);
                w.text(message, true)?;
                w.0.push(*chat_type);
                w.0.extend(channel.to_le_bytes());
            }
            Self::ChatFromSimulator {
                from_name,
                source_id,
                owner_id,
                source_type,
                chat_type,
                audible,
                position,
                message,
            } => {
                start(w, SIM_CHAT);
                w.text(from_name, false)?;
                w.0.extend(source_id);
                w.0.extend(owner_id);
                w.0.extend([*source_type, *chat_type, *audible]);
                w.floats(position);
                w.text(message, true)?;
            }
            Self::AvatarPropertiesRequest { agent, avatar_id } => {
                start(w, PROFILE_REQUEST);
                agent.write(w);
                w.0.extend(avatar_id);
            }
            Self::AvatarPropertiesReply(profile) => {
                start(w, PROFILE_REPLY);
                w.0.extend(profile.agent_id);
                w.0.extend(profile.avatar_id);
                w.0.extend(profile.image_id);
                w.0.extend(profile.first_life_image_id);
                w.0.extend(profile.partner_id);
                w.text(&profile.about, true)?;
                w.text(&profile.first_life_about, false)?;
                w.text(&profile.born_on, false)?;
                w.text(&profile.profile_url, false)?;
                w.0.push(count(profile.charter_member.len())?);
                w.0.extend(&profile.charter_member);
                w.0.extend(profile.flags.to_le_bytes());
            }
            Self::RetrieveInstantMessages(agent) => {
                start(w, RETRIEVE);
                agent.write(w);
            }
            Self::AgentDataUpdateRequest(agent) => {
                start(w, AGENT_DATA_REQUEST);
                agent.write(w);
            }
            Self::UuidNameReply(names) => {
                start(w, NAME_REPLY);
                w.0.push(count(names.len())?);
                for (id, first, last) in names {
                    w.0.extend(id);
                    w.text(first, false)?;
                    w.text(last, false)?;
                }
            }
            Self::UuidNameRequest(ids)
            | Self::OnlineNotification(ids)
            | Self::OfflineNotification(ids) => {
                start(
                    w,
                    match self {
                        Self::UuidNameRequest(_) => NAME_REQUEST,
                        Self::OnlineNotification(_) => ONLINE,
                        _ => OFFLINE,
                    },
                );
                w.0.push(count(ids.len())?);
                for id in ids {
                    w.0.extend(id);
                }
            }
            Self::ImprovedInstantMessage(im) => {
                start(w, IM);
                im.write(w)?;
            }
            Self::MapNameRequest { agent, name } => {
                start(w, MAP_NAME_REQUEST);
                agent.write(w);
                w.0.extend([0; 9]);
                w.text(name, false)?;
            }
            Self::MapBlockReply {
                agent_id,
                flags,
                regions,
            } => {
                start(w, MAP_BLOCK_REPLY);
                w.0.extend(agent_id);
                w.0.extend(flags.to_le_bytes());
                w.0.push(count(regions.len())?);
                for region in regions {
                    region.write(w)?;
                }
            }
            Self::TeleportLocationRequest {
                agent,
                region_handle,
                position,
                look_at,
            } => {
                start(w, TELEPORT_REQUEST);
                agent.write(w);
                w.0.extend(region_handle.to_le_bytes());
                w.floats(position);
                w.floats(look_at);
            }
            Self::TeleportCancel(agent) => {
                start(w, TELEPORT_CANCEL);
                agent.write(w);
            }
            Self::TeleportFailed { agent_id, reason } => {
                start(w, TELEPORT_FAILED);
                w.0.extend(agent_id);
                w.text(reason, false)?;
                w.0.push(0);
            }
            Self::CoarseLocationUpdate(locations) => {
                start(w, COARSE_LOCATIONS);
                locations.write(w)?;
            }
            Self::AgentRequestSit { agent, object } => {
                start(w, REQUEST_SIT);
                agent.write(w);
                w.0.extend(object.0);
                w.floats(&[0.; 3]);
            }
            Self::AgentSit(agent) => {
                start(w, SIT);
                agent.write(w);
            }
            Self::AvatarSitResponse(object) => {
                start(w, SIT_RESPONSE);
                w.0.extend(object.0);
                w.0.extend([0; 50]);
            }
            Self::AgentUpdate {
                agent,
                camera,
                control_flags,
            } => {
                start(w, AGENT_UPDATE);
                agent.write(w);
                let (body, head) = ([0.; 3], [0.; 3]);
                w.floats(&[body, head].concat());
                w.0.push(0);
                w.floats(camera);
                let (ahead, left, up) = ([1., 0., 0.], [0., 1., 0.], [0., 0., 1.]);
                w.floats(&[ahead, left, up].concat());
                w.floats(&[VIEW_METERS]);
                w.0.extend(control_flags.to_le_bytes());
                w.0.push(0);
            }
            Self::AgentThrottle {
                agent,
                circuit_code,
                rates,
            } => {
                start(w, THROTTLE);
                agent.write(w);
                w.0.extend(circuit_code.to_le_bytes());
                w.0.extend([0; 4]);
                w.0.push(count(size_of_val(rates))?);
                w.floats(rates);
            }
            Self::ObjectUpdate(objects) => {
                start(w, OBJECT_UPDATE);
                w.0.extend([0; 10]);
                w.0.push(count(objects.len())?);
                for object in objects {
                    object.write(w)?;
                }
            }
            Self::ObjectUpdateCompressed { objects, unread } => {
                start(w, OBJECT_UPDATE_COMPRESSED);
                w.0.extend([0; 10]);
                w.0.push(count(objects.len() + unread.len())?);
                for object in objects {
                    w.0.extend([0; 4]);
                    w.binary(&object.compressed())?;
                }
                for object in unread {
                    w.0.extend(object.flags());
                    w.binary(&[&[0; 16][..], &object.number.to_le_bytes()].concat())?;
                }
            }
            Self::ObjectUpdateCached(objects) => {
                start(w, OBJECT_UPDATE_CACHED);
                w.0.extend([0; 10]);
                w.0.push(count(objects.len())?);
                for object in objects {
                    w.0.extend(object.number.to_le_bytes());
                    w.0.extend([0; 4]);
                    w.0.extend(object.flags());
                }
            }
            Self::KillObject(numbers) => {
                start(w, KILL_OBJECT);
                w.0.push(count(numbers.len())?);
                for number in numbers {
                    w.0.extend(number.to_le_bytes());
                }
            }
            Self::RequestMultipleObjects { agent, objects } => {
                start(w, REQUEST_OBJECTS);
                agent.write(w);
                w.0.push(count(objects.len())?);
                for number in objects {
                    w.0.push(0);
                    w.0.extend(number.to_le_bytes());
                }
            }
            Self::RezSingleAttachmentFromInv { agent, wear } => {
                start(w, WEAR_ITEM);
                agent.write(w);
                wear.write(agent, w)?;
            }
            Self::AvatarAppearance {
                avatar,
                attachments,
            } => {
                start(w, APPEARANCE);
                w.0.extend(avatar.0);
                w.0.extend([0; 6]);
                if let Some(listed) = attachments {
                    w.0.push(count(listed.len())?);
                    for id in listed {
                        w.0.extend(id.0);
                        w.0.push(0);
                    }
                }
            }
            Self::AlertMessage(Alert { message, notices }) => {
                start(w, ALERT);
                w.text(message, false)?;
                w.0.push(count(notices.len())?);
                for name in notices {
                    w.text(name, false)?;
                    w.0.push(0);
                }
                w.0.push(0);
            }
            Self::Unknown { id, payload } => {
                match *id {
                    AGENT_UPDATE | REQUEST_SIT | SIT | USE_CIRCUIT | VIEWER_CHAT | THROTTLE
                    | SIM_CHAT | HANDSHAKE | HANDSHAKE_REPLY | KICK | COMPLETE_MOVEMENT
                    | MOVEMENT_COMPLETE | LOGOUT | LOGOUT_REPLY | IM | ACK | PROFILE_REQUEST
                    | PROFILE_REPLY | NAME_REQUEST | NAME_REPLY | RETRIEVE | AGENT_DATA_REQUEST
                    | ONLINE | OFFLINE | CLOSE | MAP_NAME_REQUEST | MAP_BLOCK_REPLY
                    | TELEPORT_REQUEST | TELEPORT_CANCEL | TELEPORT_FAILED | REQUEST_OBJECTS
                    | WEAR_ITEM => {
                        return Err(Error::InvalidMessageId);
                    }
                    3..=0xfe | 0xff01..=0xfffe | 0xffff_0001.. => start(w, *id),
                    _ => return Err(Error::InvalidMessageId),
                }
                if payload.len() > crate::MAX_DATAGRAM {
                    return Err(Error::DatagramTooLarge);
                }
                w.0.extend(payload);
            }
        }
        Ok(())
    }
}

impl InstantMessage {
    fn read(r: &mut Reader) -> Result<Self, Error> {
        Ok(Self {
            agent: AgentData::read(r)?,
            from_group: r.boolean()?,
            to_agent_id: r.array()?,
            parent_estate_id: r.u32()?,
            region_id: r.array()?,
            position: r.floats()?,
            offline: r.byte()?,
            dialog: r.byte()?,
            id: r.array()?,
            timestamp: r.u32()?,
            from_agent_name: text(r.short()?)?,
            message: text(r.long()?)?,
            binary_bucket: r.long()?.to_vec(),
            estate: if r.0.is_empty() {
                None
            } else {
                Some(Estate {
                    estate_id: r.u32()?,
                    metadata: if r.0.is_empty() {
                        None
                    } else {
                        Some(r.blocks(|r| Ok(r.long()?.to_vec()))?)
                    },
                })
            },
        })
    }

    fn write(&self, w: &mut Writer) -> Result<(), Error> {
        self.agent.write(w);
        w.0.push(u8::from(self.from_group));
        w.0.extend(self.to_agent_id);
        w.0.extend(self.parent_estate_id.to_le_bytes());
        w.0.extend(self.region_id);
        w.floats(&self.position);
        w.0.extend([self.offline, self.dialog]);
        w.0.extend(self.id);
        w.0.extend(self.timestamp.to_le_bytes());
        w.text(&self.from_agent_name, false)?;
        w.text(&self.message, true)?;
        w.binary(&self.binary_bucket)?;
        if let Some(estate) = &self.estate {
            w.0.extend(estate.estate_id.to_le_bytes());
            if let Some(blocks) = &estate.metadata {
                w.0.push(count(blocks.len())?);
                for block in blocks {
                    w.binary(block)?;
                }
            }
        }
        Ok(())
    }
}

impl CoarseLocations {
    fn read(r: &mut Reader) -> Result<Self, Error> {
        Ok(Self {
            positions: r.blocks(Reader::array)?,
            you: i16::from_le_bytes(r.array()?),
            prey: i16::from_le_bytes(r.array()?),
            avatars: r.blocks(Reader::array)?,
        })
    }

    fn write(&self, w: &mut Writer) -> Result<(), Error> {
        w.0.push(count(self.positions.len())?);
        w.0.extend(self.positions.as_flattened());
        w.0.extend(self.you.to_le_bytes());
        w.0.extend(self.prey.to_le_bytes());
        w.0.push(count(self.avatars.len())?);
        w.0.extend(self.avatars.as_flattened());
        Ok(())
    }
}

/// Which parts a compressed description has (LibreMetaverse's `CompressedFlags`).
mod compressed {
    pub const SCRATCH_PAD: u32 = 0x01;
    pub const TREE: u32 = 0x02;
    pub const TEXT: u32 = 0x04;
    pub const PARTICLES: u32 = 0x08;
    pub const SOUND: u32 = 0x10;
    pub const PARENT: u32 = 0x20;
    pub const SPIN: u32 = 0x80;
    pub const NAME_VALUES: u32 = 0x100;
    pub const MEDIA: u32 = 0x200;
}

const WORN_ITEM: &str = "AttachItemID";

impl SceneObject {
    fn read(r: &mut Reader) -> Result<Self, Error> {
        let number = r.u32()?;
        let state = r.byte()?;
        let id = ObjectId(r.array()?);
        let _kind_and_scale: [u8; 19] = r.array()?;
        let _motion = r.short()?;
        let parent = r.u32()?;
        let _flags_and_shape: [u8; 27] = r.array()?;
        let _textures = (r.long()?, r.short()?);
        let item = worn_item(r.long()?);
        let _data = r.long()?;
        let _floating_text = (r.short()?, r.array::<4>()?);
        let _media_particles_and_extras = (r.short()?, r.short()?, r.short()?);
        let _sound_owner_and_joint: [u8; 66] = r.array()?;
        Ok(Self {
            number,
            id,
            parent,
            state,
            item,
        })
    }

    fn write(&self, w: &mut Writer) -> Result<(), Error> {
        w.0.extend(self.number.to_le_bytes());
        w.0.push(self.state);
        w.0.extend(self.id.0);
        w.0.extend([0; 20]);
        w.0.extend(self.parent.to_le_bytes());
        w.0.extend([0; 27 + 3]);
        w.binary(&self.item.map(name_value).unwrap_or_default())?;
        w.0.extend([0; 2 + 5 + 3 + 66]);
        Ok(())
    }

    fn read_compressed(r: &mut Reader) -> Result<Self, Error> {
        let id = ObjectId(r.array()?);
        let number = r.u32()?;
        let _kind = r.byte()?;
        let state = r.byte()?;
        let _checksum_material_scale_and_place: [u8; 42] = r.array()?;
        let parts = r.u32()?;
        let has = |part| parts & part != 0;
        let _owner: Uuid = r.array()?;
        if has(compressed::SPIN) {
            r.array::<12>()?;
        }
        let parent = if has(compressed::PARENT) { r.u32()? } else { 0 };
        if has(compressed::TREE) {
            r.byte()?;
        } else if has(compressed::SCRATCH_PAD) {
            r.short()?;
        }
        if has(compressed::TEXT) {
            r.until_zero()?;
            r.array::<4>()?;
        }
        if has(compressed::MEDIA) {
            r.until_zero()?;
        }
        if has(compressed::PARTICLES) {
            r.array::<86>()?;
        }
        for _extra in 0..r.byte()? {
            let _kind: [u8; 2] = r.array()?;
            let length = usize::try_from(r.u32()?).map_err(|_| Error::Truncated)?;
            r.0.split_off(..length).ok_or(Error::Truncated)?;
        }
        if has(compressed::SOUND) {
            r.array::<25>()?;
        }
        let item = if has(compressed::NAME_VALUES) {
            worn_item(r.until_zero()?)
        } else {
            None
        };
        Ok(Self {
            number,
            id,
            parent,
            state,
            item,
        })
    }

    fn compressed(&self) -> Vec<u8> {
        let mut bytes = self.id.0.to_vec();
        bytes.extend(self.number.to_le_bytes());
        bytes.extend([0, self.state]);
        bytes.extend([0; 42]);
        let named = self.item.map_or(0, |_| compressed::NAME_VALUES);
        bytes.extend((compressed::PARENT | named).to_le_bytes());
        bytes.extend([0; 16]);
        bytes.extend(self.parent.to_le_bytes());
        bytes.push(0);
        bytes.extend(self.item.map(name_value).unwrap_or_default());
        bytes
    }
}

/// The name values hold one per line, such as `AttachItemID STRING RW SV <item ID>`.
fn worn_item(name_values: &[u8]) -> Option<ItemId> {
    let text = std::str::from_utf8(name_values).ok()?;
    let line = text.trim_end_matches('\0').lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next()? == WORN_ITEM).then_some(words.next_back()?)
    })?;
    let digits = line.replace('-', "");
    let is_id = line.len() == 36 && digits.len() == 32 && !digits.starts_with('+');
    let id = u128::from_str_radix(&digits, 16).ok().filter(|_| is_id)?;
    Some(ItemId(id.to_be_bytes()))
}

fn name_value(ItemId(id): ItemId) -> Vec<u8> {
    let digits: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
    let groups = [
        &digits[..8],
        &digits[8..12],
        &digits[12..16],
        &digits[16..20],
        &digits[20..],
    ];
    format!("{WORN_ITEM} STRING RW SV {}\0", groups.join("-")).into_bytes()
}

impl WearItem {
    fn read(r: &mut Reader) -> Result<Self, Error> {
        let item = ItemId(r.array()?);
        let _owner: Uuid = r.array()?;
        let _point = r.byte()?;
        Ok(Self {
            item,
            flags: r.u32()?,
            group_mask: r.u32()?,
            everyone_mask: r.u32()?,
            next_owner_mask: r.u32()?,
            name: text(r.short()?)?,
            description: text(r.short()?)?,
        })
    }

    fn write(&self, owner: &AgentData, w: &mut Writer) -> Result<(), Error> {
        w.0.extend(self.item.0);
        w.0.extend(owner.agent_id);
        w.0.push(ADD_AT_LAST_POINT);
        for number in [
            self.flags,
            self.group_mask,
            self.everyone_mask,
            self.next_owner_mask,
        ] {
            w.0.extend(number.to_le_bytes());
        }
        w.text(&self.name, false)?;
        w.text(&self.description, false)
    }
}

impl MapBlock {
    fn read(r: &mut Reader) -> Result<Self, Error> {
        Ok(Self {
            x: u16::from_le_bytes(r.array()?),
            y: u16::from_le_bytes(r.array()?),
            name: text(r.short()?)?,
            access: r.byte()?,
            region_flags: r.u32()?,
            water_height: r.byte()?,
            agents: r.byte()?,
            image_id: r.array()?,
        })
    }

    fn write(&self, w: &mut Writer) -> Result<(), Error> {
        w.0.extend(self.x.to_le_bytes());
        w.0.extend(self.y.to_le_bytes());
        w.text(&self.name, false)?;
        w.0.push(self.access);
        w.0.extend(self.region_flags.to_le_bytes());
        w.0.extend([self.water_height, self.agents]);
        w.0.extend(self.image_id);
        Ok(())
    }
}

impl RegionHandshake {
    fn read(r: &mut Reader) -> Result<Self, Error> {
        Ok(Self {
            region_flags: r.u32()?,
            sim_access: r.byte()?,
            sim_name: text(r.short()?)?,
            sim_owner: r.array()?,
            is_estate_manager: r.boolean()?,
            water_height: r.float()?,
            billable_factor: r.float()?,
            cache_id: r.array()?,
            terrain_base: [r.array()?, r.array()?, r.array()?, r.array()?],
            terrain_detail: [r.array()?, r.array()?, r.array()?, r.array()?],
            terrain_start_height: r.floats()?,
            terrain_height_range: r.floats()?,
            region_id: r.array()?,
            cpu_class_id: i32::from_le_bytes(r.array()?),
            cpu_ratio: i32::from_le_bytes(r.array()?),
            colo_name: text(r.short()?)?,
            product_sku: text(r.short()?)?,
            product_name: text(r.short()?)?,
            region_info4: if r.0.is_empty() {
                None
            } else {
                Some(r.blocks(|r| {
                    Ok((
                        u64::from_le_bytes(r.array()?),
                        u64::from_le_bytes(r.array()?),
                    ))
                })?)
            },
        })
    }

    fn write(&self, w: &mut Writer) -> Result<(), Error> {
        w.0.extend(self.region_flags.to_le_bytes());
        w.0.push(self.sim_access);
        w.text(&self.sim_name, false)?;
        w.0.extend(self.sim_owner);
        w.0.push(u8::from(self.is_estate_manager));
        w.floats(&[self.water_height, self.billable_factor]);
        w.0.extend(self.cache_id);
        w.0.extend(self.terrain_base.as_flattened());
        w.0.extend(self.terrain_detail.as_flattened());
        w.floats(&self.terrain_start_height);
        w.floats(&self.terrain_height_range);
        w.0.extend(self.region_id);
        w.0.extend(self.cpu_class_id.to_le_bytes());
        w.0.extend(self.cpu_ratio.to_le_bytes());
        w.text(&self.colo_name, false)?;
        w.text(&self.product_sku, false)?;
        w.text(&self.product_name, false)?;
        if let Some(blocks) = &self.region_info4 {
            w.0.push(count(blocks.len())?);
            for (flags, protocols) in blocks {
                w.0.extend(flags.to_le_bytes());
                w.0.extend(protocols.to_le_bytes());
            }
        }
        Ok(())
    }
}
