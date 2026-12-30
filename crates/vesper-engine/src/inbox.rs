// SPDX-License-Identifier: MPL-2.0
mod names;
#[cfg(feature = "outfit")]
pub(crate) mod outfit;
mod picture;

pub(crate) use names::{Directory, Names, Row, Worker};

use crate::{Event, SendId, Uuid, login};
use roxmltree::Node;
#[cfg(feature = "region-events")]
use std::net::SocketAddrV4;
use std::{collections::BTreeMap, sync::mpsc::Sender, time::Duration};
use vesper_proto::CircuitId;

/// A login roster entry. Use the ID for conversations, even when two labels match.
/// `Debug` hides the ID and the names.
#[derive(Clone, PartialEq, Eq)]
pub struct Friend {
    pub id: Uuid,
    /// Account-name fallback for local clients. Absent on Second Life.
    pub account_name: Option<String>,
    /// On Second Life, show the full display name or a placeholder.
    /// Keep the ID out of the label.
    pub display_name: Option<String>,
    /// True only while the region reports the friend online.
    pub online: bool,
}

impl std::fmt::Debug for Friend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut friend = f.debug_struct("Friend");
        friend.field("online", &self.online).finish_non_exhaustive()
    }
}

#[derive(Default)]
pub(crate) struct Inbox {
    friends: Option<BTreeMap<Uuid, Entry>>,
    pub seed: Option<String>,
    pub origin: Option<String>,
    pub request: Option<SendId>,
    pub display_only: bool,
    pub names: Names,
    #[cfg(feature = "outfit")]
    pub inventory_root: Option<Uuid>,
}

struct Entry {
    friend: Friend,
    /// The latest position on each circuit. Positions compare within one circuit only, and a
    /// newer circuit knows better.
    positions: BTreeMap<CircuitId, i64>,
}

/// Where one region serves names, pictures and events. Keep it out of logs.
#[cfg(feature = "region-events")]
pub(crate) struct Services {
    origin: String,
    seed: String,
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
            positions: BTreeMap::new(),
        }
    }
}

pub(crate) fn child<'a>(node: Node<'a, 'a>, tag: &str) -> Option<Node<'a, 'a>> {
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

#[cfg(feature = "region-events")]
impl Services {
    pub fn event_source(&self) -> Option<crate::events::Source> {
        crate::events::Source::new(&self.origin, &self.seed)
    }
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
            display_only: false,
            names: Names::default(),
            #[cfg(feature = "outfit")]
            inventory_root: None,
        }
    }

    pub fn contains(&self, id: Uuid) -> bool {
        self.friends
            .as_ref()
            .is_some_and(|friends| friends.contains_key(&id))
    }

    pub fn picture_source(&self) -> Option<picture::Source> {
        picture::Source::new(self.origin.as_deref()?, self.seed.as_deref()?)
    }

    #[cfg(feature = "region-events")]
    pub fn event_source(&self) -> Option<crate::events::Source> {
        crate::events::Source::new(self.origin.as_deref()?, self.seed.as_deref()?)
    }

    /// Accepts the region a teleport leads to. A session on Second Life stays there, and a
    /// local one stays on this machine.
    #[cfg(feature = "region-events")]
    pub fn next_region(&self, simulator: SocketAddrV4, seed: &str) -> Option<Services> {
        let origin = if self.seed.as_deref().and_then(agni_origin).is_some() {
            crate::grid::permitted(simulator).then_some(())?;
            agni_origin(seed)?.to_owned()
        } else {
            simulator.ip().is_loopback().then_some(())?;
            let (scheme, rest) = seed.split_once("://")?;
            let origin = format!("{scheme}://{}", rest.split_once('/')?.0);
            let agni = validate_seed(&origin, seed)?;
            (!agni).then_some(origin)?
        };
        Some(Services {
            origin,
            seed: seed.to_owned(),
        })
    }

    #[cfg(feature = "region-events")]
    pub fn move_to(&mut self, services: Services) {
        self.origin = Some(services.origin);
        self.seed = Some(services.seed);
        self.names.forget_region();
    }

    /// A teleport ended. Only this circuit still reports who is online.
    #[cfg(feature = "region-events")]
    pub fn keep_circuit(&mut self, circuit: CircuitId) {
        for entry in self.friends.iter_mut().flat_map(BTreeMap::values_mut) {
            entry.positions.retain(|held, _| *held == circuit);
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
        position: (CircuitId, i64),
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
            let (circuit, order) = position;
            let last = entry.positions.last_key_value();
            if last.is_some_and(|(&circuit, &order)| (circuit, order) >= position) {
                continue;
            }
            entry.positions.insert(circuit, order);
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
        if self.display_only {
            return None;
        }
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
        if entry.friend.display_name.as_ref() == Some(&name) {
            return None;
        }
        entry.friend.display_name = Some(name);
        Some(entry.friend.clone())
    }
}

pub(crate) fn field<'a>(map: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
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

// Only login or a teleport may introduce a seed. An Agni seed may delegate to another
// simulator in the same grid. A fixture must stay on its exact origin.
fn agni_origin(url: &str) -> Option<&str> {
    let (authority, _) = url.strip_prefix("https://")?.split_once('/')?;
    let host = match authority.split_once(':') {
        None => authority,
        Some((host, "443" | "12043")) => host,
        _ => return None,
    };
    let label = host
        .strip_suffix(".agni.secondlife.io")
        .or_else(|| host.strip_suffix(".agni.lindenlab.com"))?;
    let suffix = label
        .strip_prefix("simhost-")
        .or_else(|| label.strip_prefix("sim"))?;
    if suffix.is_empty()
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let origin = &url[.."https://".len() + authority.len()];
    endpoint(url, origin)?;
    Some(origin)
}

#[cfg(any(
    all(feature = "unattended-login", target_os = "linux"),
    all(feature = "ios-login", unix)
))]
impl Inbox {
    pub fn use_agni_directory(&mut self) {
        self.display_only = true;
        self.origin = self
            .seed
            .as_deref()
            .and_then(agni_origin)
            .map(str::to_owned);
        if self.origin.is_none() {
            self.seed = None;
        }
    }
}

pub(crate) enum Query<'a> {
    Seed(&'a str),
    Names(&'a str, &'a [Uuid]),
}

pub(crate) struct Reply {
    pub body: String,
    #[cfg(feature = "display-names")]
    pub keep_for: Option<Duration>,
}

/// What a region shows can depend on the services asked for. OpenSimulator hides attachments with
/// animated mesh from a client that never named `ObjectAnimation`.
const SHOWS_ATTACHMENTS: &[&str] = if cfg!(feature = "outfit") {
    &["ObjectAnimation"]
} else {
    &[]
};

pub(crate) fn seed_request(services: &[&str]) -> String {
    let names = services.iter().chain(SHOWS_ATTACHMENTS);
    let names: String = names
        .map(|name| format!("<string>{name}</string>"))
        .collect();
    format!("<llsd><array>{names}</array></llsd>")
}

/// Asks a service that takes and gives LLSD.
#[cfg(any(feature = "outfit", feature = "region-events"))]
pub(crate) fn post(
    agent: &ureq::Agent,
    url: &str,
    request: &str,
    limit: Duration,
    longest_answer: u64,
) -> Result<String, ureq::Error> {
    /// Stopping interrupts a request, except while it looks up a name or connects.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
    let mut response = agent
        .post(url)
        .config()
        .timeout_global(Some(limit))
        .timeout_resolve(Some(CONNECT_TIMEOUT))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .build()
        .content_type("application/llsd+xml")
        .header("accept", "application/llsd+xml")
        .send(request)?;
    if response.status() != 200 {
        return Err(ureq::Error::StatusCode(response.status().as_u16()));
    }
    let answer = response
        .body_mut()
        .with_config()
        .limit(longest_answer)
        .read_to_vec()?;
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

pub(crate) fn fetch(query: Query<'_>, limit: Duration) -> Option<Reply> {
    let url = match query {
        Query::Seed(url) | Query::Names(url, _) => url,
    };
    let agent = login::agent(url.split_once("://")?.0).ok()?;
    let mut response = match query {
        Query::Seed(_) => agent
            .post(url)
            .config()
            .timeout_global(Some(limit))
            .build()
            .content_type("application/llsd+xml")
            .header("accept", "application/llsd+xml")
            .send(seed_request(&["GetDisplayNames"]))
            .ok()?,
        Query::Names(_, ids) => {
            let mut request = agent.get(url).header("accept", "application/llsd+xml");
            for id in ids {
                request = request.query("ids", id.to_string());
            }
            let request = request.config().timeout_global(Some(limit)).build();
            request.call().ok()?
        }
    };
    if response.status() != 200 {
        return None;
    }
    #[cfg(feature = "display-names")]
    let keep_for = {
        let values = response.headers().get_all("cache-control");
        let values = values.iter().filter_map(|value| value.to_str().ok());
        let age = response.headers().get("age").map(|age| age.to_str().ok());
        names::keep_for(values, age.map(Option::unwrap_or_default))
    };
    let body = response
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_to_string()
        .ok()?;
    Some(Reply {
        body,
        #[cfg(feature = "display-names")]
        keep_for,
    })
}

pub(crate) fn validate_seed(origin: &str, seed: &str) -> Option<bool> {
    endpoint(seed, origin)?;
    let agni = agni_origin(seed) == Some(origin);
    if !agni
        && !origin
            .split_once("://")?
            .1
            .parse::<std::net::SocketAddrV4>()
            .ok()?
            .ip()
            .is_loopback()
    {
        return None;
    }
    Some(agni)
}

pub(crate) fn granted<'a>(
    map: Node<'a, 'a>,
    name: &str,
    origin: &str,
    seed: &str,
) -> Option<&'a str> {
    let url = field(map, name)
        .filter(|n| n.has_tag_name("string") || n.has_tag_name("uri"))?
        .text()?;
    if agni_origin(seed).is_some() {
        agni_origin(url)?;
    } else {
        endpoint(url, origin)?;
    }
    Some(url)
}

#[cfg(all(test, feature = "region-events"))]
#[test]
fn a_second_life_session_moves_only_within_the_grid() {
    let seed = "https://simhost-a.agni.secondlife.io:12043/cap/next";
    let inbox = Inbox::new(
        Uuid::from_u128(1),
        None,
        Some("https://simhost-b.agni.secondlife.io:12043/cap/first"),
    );
    let next = |ip: [u8; 4], port, seed| {
        let simulator = SocketAddrV4::new(ip.into(), port);
        inbox.next_region(simulator, seed).is_some()
    };
    assert!(next([8, 8, 8, 8], 13000, seed));
    for (ip, port) in [
        ([127, 0, 0, 1], 13000),
        ([10, 0, 0, 1], 13000),
        ([169, 254, 169, 254], 13000),
        ([8, 8, 8, 8], 0),
        ([8, 8, 8, 8], 443),
    ] {
        assert!(!next(ip, port, seed), "{ip:?}:{port}");
    }
    for seed in [
        "http://simhost-a.agni.secondlife.io:12043/cap/next",
        "https://simhost-a.example.com:12043/cap/next",
        "https://127.0.0.1:12043/cap/next",
    ] {
        assert!(!next([8, 8, 8, 8], 13000, seed), "{seed}");
    }
}
