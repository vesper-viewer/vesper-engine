// SPDX-License-Identifier: MPL-2.0
use crate::{Event, SendId, Uuid, login};
use roxmltree::{Document, Node};
use std::{collections::BTreeMap, sync::mpsc::Sender};

/// A login roster entry. Use the ID for conversations, even when two labels match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Friend {
    pub id: Uuid,
    /// Fallback supplied by UUID lookup when the display name was unavailable.
    pub account_name: Option<String>,
    /// Prefer this label, then the account name, then the ID.
    pub display_name: Option<String>,
    /// True only while the region reports the friend online.
    pub online: bool,
}

#[derive(Default)]
pub(crate) struct Inbox {
    friends: Option<BTreeMap<Uuid, Entry>>,
    pub seed: Option<String>,
    pub origin: Option<String>,
    pub request: Option<SendId>,
}

struct Entry {
    friend: Friend,
    position: Option<i64>,
}

impl Entry {
    fn new(id: Uuid) -> Self {
        Self {
            friend: Friend {
                id,
                online: false,
                display_name: None,
                account_name: None,
            },
            position: None,
        }
    }
}

fn child<'a>(node: Node<'a, 'a>, tag: &str) -> Option<Node<'a, 'a>> {
    let mut matches = node.children().filter(|n| n.has_tag_name(tag));
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

fn buddy(row: Node) -> Option<Uuid> {
    let record = child(row, "struct")?;
    let mut fields = record.children().filter(|n| {
        n.has_tag_name("member") && child(*n, "name").and_then(|v| v.text()) == Some("buddy_id")
    });
    let value = child(fields.next()?, "value")?;
    if fields.next().is_some() {
        return None;
    }
    let scalar = value.first_element_child().unwrap_or(value);
    if scalar.next_sibling_element().is_some() || scalar.first_element_child().is_some() {
        return None;
    }
    Uuid::parse_str(scalar.text()?)
        .ok()
        .filter(|id| !id.is_nil())
}

impl Inbox {
    pub fn new(me: Uuid, list: Option<Node>, seed: Option<&str>) -> Self {
        let friends = list
            .and_then(|n| child(n, "array"))
            .and_then(|n| child(n, "data"))
            .map(|data| {
                data.children()
                    .filter(|n| n.has_tag_name("value"))
                    .filter_map(buddy)
                    .filter(|id| *id != me)
                    .map(|id| (id, Entry::new(id)))
                    .collect()
            });
        Self {
            friends,
            seed: seed.map(str::to_owned),
            origin: None,
            request: None,
        }
    }

    pub fn snapshot(&self) -> Option<Vec<Friend>> {
        self.friends
            .as_ref()
            .map(|friends| friends.values().map(|entry| entry.friend.clone()).collect())
    }

    pub fn presence(
        &mut self,
        ids: Vec<[u8; 16]>,
        position: i64,
        online: bool,
        events: &Sender<Event>,
    ) {
        let Some(friends) = &mut self.friends else {
            return;
        };
        for id in ids {
            let Some(entry) = friends.get_mut(&Uuid::from_bytes(id)) else {
                continue;
            };
            if entry.position.is_some_and(|last| last >= position) {
                continue;
            }
            entry.position = Some(position);
            if entry.friend.online != online {
                entry.friend.online = online;
                if self.request.is_some() {
                    _ = events.send(Event::FriendChanged(entry.friend.clone()));
                }
            }
        }
    }

    pub fn missing(&self) -> Vec<[u8; 16]> {
        self.friends
            .iter()
            .flat_map(|f| f.values())
            .filter(|e| e.friend.display_name.is_none())
            .map(|e| e.friend.id.into_bytes())
            .collect()
    }

    pub fn account(&mut self, id: Uuid, first: String, last: String) -> Option<Friend> {
        self.request?;
        let entry = self.friends.as_mut()?.get_mut(&id)?;
        if entry.friend.display_name.is_some()
            || entry.friend.account_name.is_some()
            || first.trim().is_empty()
        {
            return None;
        }
        entry.friend.account_name = Some(format!("{first} {last}").trim().to_owned());
        Some(entry.friend.clone())
    }

    pub fn name(&mut self, id: Uuid, name: String) -> Option<Friend> {
        let entry = self.friends.as_mut()?.get_mut(&id)?;
        entry.friend.display_name = Some(name);
        Some(entry.friend.clone())
    }
}

fn field<'a>(map: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    let mut keys = map
        .children()
        .filter(|n| n.has_tag_name("key") && n.text() == Some(name));
    let value = keys.next()?.next_sibling_element()?;
    keys.next().is_none().then_some(value)
}

fn endpoint<'a>(url: &'a str, origin: &str) -> Option<&'a str> {
    let path = url.strip_prefix(origin)?.strip_prefix('/')?;
    (!path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/')))
    .then_some(url)
}

fn xml(mut response: ureq::http::Response<ureq::Body>) -> Option<String> {
    if response.status() != 200 {
        return None;
    }
    response.body_mut().read_to_string().ok()
}

pub(crate) struct Directory {
    agent: ureq::Agent,
    url: String,
}

impl Directory {
    pub fn open(origin: &str, seed: &str) -> Option<Self> {
        let agent = login::agent(origin.split_once("://")?.0).ok()?;
        let response = agent
            .post(endpoint(seed, origin)?)
            .content_type("application/llsd+xml")
            .send("<llsd><array><string>GetDisplayNames</string></array></llsd>")
            .ok()?;
        let body = xml(response)?;
        let root = Document::parse(&body).ok()?;
        let map = child(root.root_element(), "map")?;
        let url = endpoint(field(map, "GetDisplayNames")?.text()?, origin)?.to_owned();
        Some(Self { agent, url })
    }

    pub fn lookup(&self, batch: &[Uuid]) -> Option<Vec<(Uuid, String)>> {
        let mut request = self.agent.get(&self.url);
        for id in batch {
            request = request.query("ids", id.to_string());
        }
        let body = xml(request.call().ok()?)?;
        let doc = Document::parse(&body).ok()?;
        let map = child(doc.root_element(), "map")?;
        let agents = field(map, "agents")?;
        let mut names = Vec::new();
        for row in agents.children().filter(|n| n.has_tag_name("map")) {
            if let Some(id) = field(row, "id")
                .and_then(|v| v.text())
                .and_then(|v| Uuid::parse_str(v).ok())
                && batch.contains(&id)
                && let Some(name) = field(row, "display_name")
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                names.push((id, name.to_owned()));
            }
        }
        Some(names)
    }
}
