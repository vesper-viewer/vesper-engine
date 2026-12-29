// SPDX-License-Identifier: MPL-2.0
use super::{Client, Event, Message, SendId, SendKind, Uuid, lock};
use std::{
    sync::{
        Arc,
        mpsc::{Sender, channel},
    },
    thread,
    time::Duration,
};

const MAX_PENDING: usize = 4;
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureError {
    NotActive,
    NotFriend,
    Busy,
    Unavailable,
}

impl std::fmt::Display for PictureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotActive => "the friend list is not active",
            Self::NotFriend => "the avatar is not on the friend list",
            Self::Busy => "a picture request is already pending or all slots are busy",
            Self::Unavailable => "the picture is unavailable",
        })
    }
}

impl std::error::Error for PictureError {}

pub(super) struct Pending {
    pub request: SendId,
    pub reply: Option<(SendId, Sender<Uuid>)>,
}

enum Row {
    Friend,
    Direct,
}

impl Client {
    /// Request a picture only while this friend is visible. Keep the placeholder until
    /// the matching event. Each client has four slots. Logout discards results,
    /// but transfers in progress keep their slots until they finish or time out.
    pub fn request_friend_picture(&self, avatar: Uuid) -> Result<SendId, PictureError> {
        self.picture(avatar, Row::Friend)
    }

    /// Request the visible peer of a one-to-one avatar conversation after starting the inbox.
    /// The caller owns conversation history and must verify the peer, including for restored
    /// chats. The result uses the same [`Event::FriendPicture`] and limits as a friend lookup.
    pub fn request_im_picture(&self, peer: Uuid) -> Result<SendId, PictureError> {
        self.picture(peer, Row::Direct)
    }

    fn picture(&self, avatar: Uuid, row: Row) -> Result<SendId, PictureError> {
        let mut state = lock(&self.state);
        let agent = state.link.as_ref().ok_or(PictureError::NotActive)?.agent;
        if state.inbox.request.is_none() {
            return Err(PictureError::NotActive);
        }
        if matches!(row, Row::Friend) && !state.inbox.contains(avatar) {
            return Err(PictureError::NotFriend);
        }
        if avatar.is_nil() || avatar.as_bytes() == &agent.agent_id {
            return Err(PictureError::Unavailable);
        }
        if state.picture_workers >= MAX_PENDING || state.pictures.contains_key(&avatar) {
            return Err(PictureError::Busy);
        }
        let source = state
            .inbox
            .picture_source()
            .ok_or(PictureError::Unavailable)?;
        let request = state
            .session
            .capability_request()
            .map_err(|_| PictureError::NotActive)?;
        state.pictures.insert(
            avatar,
            Pending {
                request,
                reply: None,
            },
        );
        let shared = Arc::downgrade(&self.state);
        state.picture_workers += 1;
        let worker = thread::Builder::new().spawn(move || {
            let current = || {
                shared.upgrade().is_some_and(|s| {
                    lock(&s)
                        .pictures
                        .get(&avatar)
                        .is_some_and(|p| p.request == request)
                })
            };
            let legacy = || {
                let shared = shared.upgrade()?;
                let mut state = lock(&shared);
                if state.pictures.get(&avatar)?.request != request {
                    return None;
                }
                let id = state
                    .send(
                        Message::AvatarPropertiesRequest {
                            agent,
                            avatar_id: avatar.into_bytes(),
                        },
                        SendKind::Silent,
                    )
                    .ok()?;
                let (reply, metadata) = channel();
                state.pictures.get_mut(&avatar)?.reply = Some((id, reply));
                state.flush_and_wake();
                drop(state);
                metadata.recv_timeout(REPLY_TIMEOUT).ok()
            };
            let image = source.load(avatar, current, legacy);
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let mut state = lock(&shared);
            if state.crashed {
                return;
            }
            state.picture_workers -= 1;
            if state
                .pictures
                .get(&avatar)
                .is_some_and(|p| p.request == request)
            {
                state.pictures.remove(&avatar);
                _ = state.events.send(Event::FriendPicture {
                    request,
                    avatar,
                    image,
                });
            }
        });
        if worker.is_err() {
            state.picture_workers -= 1;
            state.pictures.remove(&avatar);
            return Err(PictureError::Unavailable);
        }
        Ok(request)
    }
}
