// SPDX-License-Identifier: MPL-2.0
//! Second Life UDP packets and the rules of a session that exchanges them. The caller owns the
//! socket, the login request and the clock.

mod circuit;
mod message;
mod outcomes;
mod session;
mod wire;

pub use message::{
    AgentData, Alert, AnnouncedObject, AvatarProperties, CoarseLocations, Estate, InstantMessage,
    ItemId, MapBlock, Message, ObjectId, RegionHandshake, SceneObject, Uuid, WearItem,
};
pub use outcomes::Outcomes;
pub use session::{
    AvatarReports, CircuitId, CloseReason, Event, ObjectReport, Seated, SendId, Session,
    SessionError, SessionPass, SitFailure, TeleportFailure,
};
use wire::{Reader, Writer, count};

const ZEROCODED: u8 = 0x80;
const RELIABLE: u8 = 0x40;
const RESENT: u8 = 0x20;
const APPENDED_ACKS: u8 = 0x10;
const MAX_DATAGRAM: usize = u16::MAX as usize - 20 - 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Truncated,
    InvalidZeroRun,
    InvalidMessageId,
    InvalidText,
    InvalidBoolean,
    InvalidAckCount,
    LengthOverflow,
    DatagramTooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LLUDP packet error: {self:?}")
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub sequence: u32,
    pub reliable: bool,
    pub resent: bool,
    pub zerocoded: bool,
    pub extra_header: Vec<u8>,
    pub message: Message,
    pub appended_acks: Vec<u32>,
}

impl Packet {
    /// Selects the message's usual zero coding. The caller sets reliability.
    pub fn new(sequence: u32, message: Message) -> Self {
        Self {
            sequence,
            reliable: false,
            resent: false,
            zerocoded: matches!(
                message,
                Message::ChatFromViewer { .. }
                    | Message::ImprovedInstantMessage(_)
                    | Message::AvatarPropertiesReply(_)
                    | Message::RegionHandshake(_)
                    | Message::RegionHandshakeReply { .. }
                    | Message::LogoutReply { .. }
                    | Message::AgentRequestSit { .. }
                    | Message::AvatarSitResponse(_)
                    | Message::AgentUpdate { .. }
                    | Message::AgentThrottle { .. }
                    | Message::ObjectUpdate(_)
                    | Message::RequestMultipleObjects { .. }
                    | Message::RezSingleAttachmentFromInv { .. }
                    | Message::AvatarAppearance { .. }
            ),
            extra_header: Vec::new(),
            message,
            appended_acks: Vec::new(),
        }
    }

    /// Reads one datagram. Both wire and expanded sizes must fit an IPv4 UDP payload.
    /// Unknown fields after the last known block are ignored for forward compatibility.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_DATAGRAM {
            return Err(Error::DatagramTooLarge);
        }
        let mut header = Reader(bytes);
        let flags = header.byte()?;
        let sequence = u32::from_be_bytes(header.array()?);
        let extra_len = usize::from(header.byte()?);
        let mut body = header.0;
        let mut appended_acks = Vec::new();
        if flags & APPENDED_ACKS != 0 {
            let (&n, rest) = body.split_last().ok_or(Error::Truncated)?;
            if n == 0 {
                return Err(Error::InvalidAckCount);
            }
            let start = rest
                .len()
                .checked_sub(usize::from(n) * 4)
                .ok_or(Error::Truncated)?;
            body = &rest[..start];
            let mut trailer = Reader(&rest[start..]);
            for _ in 0..n {
                appended_acks.push(u32::from_be_bytes(trailer.array()?));
            }
        }
        let zerocoded = flags & ZEROCODED != 0;
        let expanded;
        if zerocoded {
            expanded = expand(body, MAX_DATAGRAM - (bytes.len() - body.len()))?;
            body = &expanded;
        }
        let mut reader = Reader(body);
        let id = message::read_id(&mut reader)?;
        let extra_header = reader
            .0
            .split_off(..extra_len)
            .ok_or(Error::Truncated)?
            .to_vec();
        Ok(Self {
            sequence,
            reliable: flags & RELIABLE != 0,
            resent: flags & RESENT != 0,
            zerocoded,
            extra_header,
            message: Message::decode(id, reader)?,
            appended_acks,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut flags = 0;
        if self.zerocoded {
            flags |= ZEROCODED;
        }
        if self.reliable {
            flags |= RELIABLE;
        }
        if self.resent {
            flags |= RESENT;
        }
        if !self.appended_acks.is_empty() {
            flags |= APPENDED_ACKS;
        }
        let mut bytes = vec![flags];
        bytes.extend(self.sequence.to_be_bytes());
        bytes.push(count(self.extra_header.len())?);
        let n = count(self.appended_acks.len())?;
        let mut body = Writer(Vec::new());
        self.message.encode(&mut body, &self.extra_header)?;
        let overhead = bytes.len() + self.appended_acks.len() * 4 + usize::from(n != 0);
        if overhead + body.0.len() > MAX_DATAGRAM {
            return Err(Error::DatagramTooLarge);
        }
        if self.zerocoded {
            compress(&body.0, &mut bytes);
        } else {
            bytes.extend(body.0);
        }
        for ack in &self.appended_acks {
            bytes.extend(ack.to_be_bytes());
        }
        if n != 0 {
            bytes.push(n);
        }
        if bytes.len() > MAX_DATAGRAM {
            return Err(Error::DatagramTooLarge);
        }
        Ok(bytes)
    }
}

fn expand(bytes: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut output = Vec::new();
    let mut input = bytes.iter().copied();
    while let Some(byte) = input.next() {
        let len = if byte == 0 {
            match input.next() {
                None | Some(0) => return Err(Error::InvalidZeroRun),
                Some(n) => usize::from(n),
            }
        } else {
            1
        };
        if output.len() + len > limit {
            return Err(Error::DatagramTooLarge);
        }
        output.resize(output.len() + len, byte);
    }
    Ok(output)
}

fn compress(bytes: &[u8], output: &mut Vec<u8>) {
    let mut zeros = 0u8;
    for &byte in bytes {
        if zeros != 0 && (byte != 0 || zeros == u8::MAX) {
            output.extend([0, zeros]);
            zeros = 0;
        }
        if byte == 0 {
            zeros += 1;
        } else {
            output.push(byte);
        }
    }
    if zeros != 0 {
        output.extend([0, zeros]);
    }
}
