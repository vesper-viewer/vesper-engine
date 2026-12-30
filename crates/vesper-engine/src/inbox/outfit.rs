// SPDX-License-Identifier: MPL-2.0
#[cfg(test)]
pub(crate) mod tests;

use super::{Inbox, child, field, granted, validate_seed};
use crate::Uuid;
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, BTreeSet};
use vesper_proto::{ItemId, WearItem};

const FOLDERS: &str = "FetchInventoryDescendents2";
const ITEMS: &str = "FetchInventory2";

/// The folder that holds the saved outfit (OpenSimulator's `FolderType.CurrentOutfit`).
const CURRENT_OUTFIT: i64 = 46;
const OBJECT: i64 = 6;
const LINK: i64 = 24;
/// Clothing layers, animations and gestures, as a link names its target (OpenSimulator's
/// `InventoryType`). None of them is an attachment.
const NOT_ATTACHED: [i64; 3] = [18, 19, 20];

/// Second Life allows 38 attachments and a few dozen clothing layers.
const MAX_ENTRIES: usize = 512;
/// Second Life asks clients to keep requests short and gives no number.
const BATCH: usize = 50;
const MAX_TEXT: usize = 250;

/// One attachment in the saved outfit.
#[derive(Clone)]
pub(crate) struct SavedPiece {
    pub item: Uuid,
    /// The inventory's name for the item, or for the link when the item has none.
    pub name: String,
    pub found: Found,
}

#[derive(Clone)]
pub(crate) enum Found {
    Item(WearItem),
    /// The inventory answered, and it has no such item.
    Gone,
    Unanswered,
}

/// Where one region serves the inventory. Keep it out of logs.
pub(crate) struct Source {
    origin: String,
    seed: String,
    owner: Uuid,
    root: Uuid,
}

struct Entry {
    id: Uuid,
    parent: Option<Uuid>,
    /// The item that a link leads to.
    target: Option<Uuid>,
    kind: i64,
    used_as: Option<i64>,
    wear: WearItem,
}

impl Inbox {
    /// The login reply names the root folder in an array with one record.
    pub fn with_inventory(self, root: Option<Node>) -> Self {
        Self {
            inventory_root: root.and_then(root_folder),
            ..self
        }
    }

    pub fn outfit_source(&self, owner: Uuid) -> Option<Source> {
        let (origin, seed) = (self.origin.clone()?, self.seed.clone()?);
        validate_seed(&origin, &seed)?;
        Some(Source {
            origin,
            seed,
            owner,
            root: self.inventory_root?,
        })
    }
}

fn root_folder(list: Node) -> Option<Uuid> {
    let mut members = list.descendants().filter(|node| {
        let name = child(*node, "name").and_then(|name| name.text());
        node.has_tag_name("member") && name == Some("folder_id")
    });
    let value = child(members.next()?, "value")?;
    let scalar = value.first_element_child().unwrap_or(value);
    Uuid::parse_str(scalar.text()?.trim()).ok()
}

impl Source {
    pub fn scheme(&self) -> &str {
        self.seed.split_once("://").map_or("", |(scheme, _)| scheme)
    }

    /// Reads the names of the top folders, the outfit folder and the items that it names. None
    /// means that the outfit folder could not be read.
    pub fn read(
        &self,
        mut ask: impl FnMut(&str, &str) -> Option<String>,
    ) -> Option<Vec<SavedPiece>> {
        let (folders, item_service) = {
            let answer = ask(&self.seed, &super::seed_request(&[FOLDERS, ITEMS]))?;
            let document = Document::parse(&answer).ok()?;
            let map = child(document.root_element(), "map")?;
            let url = |name| granted(map, name, &self.origin, &self.seed).map(str::to_owned);
            (url(FOLDERS)?, url(ITEMS))
        };
        let answer = ask(&folders, &self.folder_request(self.root, false))?;
        let outfit = self.outfit_folder(&answer)?;
        let answer = ask(&folders, &self.folder_request(outfit, true))?;
        let mut known: BTreeMap<Uuid, Entry> = BTreeMap::new();
        let mut saved = Vec::new();
        folder(&answer, outfit, |folder| {
            let entries: Option<Vec<_>> = items(folder)?.map(Entry::read).collect();
            for entry in entries? {
                if entry.parent == Some(outfit) {
                    saved.push(entry);
                } else {
                    known.insert(entry.id, entry);
                }
            }
            Some(())
        })??;
        if saved.len() > MAX_ENTRIES {
            return None;
        }
        let mut met = BTreeSet::new();
        saved.retain(|entry| {
            let item = entry.leads_to();
            entry.may_be_attached() && (item.is_nil() || met.insert(item))
        });

        let links = saved.iter().filter(|entry| entry.target.is_some());
        let unknown: Vec<&Entry> = links
            .filter(|link| {
                let item = link.leads_to();
                !item.is_nil() && !known.contains_key(&item)
            })
            .collect();
        let mut absent = BTreeSet::new();
        for batch in unknown.chunks(BATCH) {
            // The first link is there for certain. An answer without it proves nothing.
            let proof = batch[0].id;
            let wanted = batch.iter().map(|link| link.leads_to());
            let request = self.item_request(std::iter::once(proof).chain(wanted));
            let answer = item_service.as_ref().and_then(|url| ask(url, &request));
            let found = answer.as_deref().and_then(items_in).unwrap_or_default();
            if found.contains_key(&proof) {
                let targets = batch.iter().map(|link| link.leads_to());
                absent.extend(targets.filter(|item| !found.contains_key(item)));
                known.extend(found.into_values().flatten().map(|entry| (entry.id, entry)));
            }
        }
        Some(
            saved
                .into_iter()
                .filter_map(|entry| entry.settle(&mut known, &absent))
                .collect(),
        )
    }

    fn outfit_folder(&self, answer: &str) -> Option<Uuid> {
        folder(answer, self.root, |folder| {
            let folders = field(folder, "categories")?;
            folders.children().find_map(|child| {
                let is_outfit = number(child, "type_default") == Some(CURRENT_OUTFIT);
                let id = id(child, "category_id").or_else(|| id(child, "folder_id"));
                id.filter(|_| is_outfit)
            })
        })?
    }

    fn folder_request(&self, folder: Uuid, items: bool) -> String {
        let folders = !items;
        format!(
            "<llsd><map><key>folders</key><array><map>\
             <key>folder_id</key><uuid>{folder}</uuid>\
             <key>owner_id</key><uuid>{}</uuid>\
             <key>fetch_folders</key><boolean>{folders}</boolean>\
             <key>fetch_items</key><boolean>{items}</boolean>\
             <key>sort_order</key><integer>1</integer>\
             </map></array></map></llsd>",
            self.owner
        )
    }

    fn item_request(&self, items: impl Iterator<Item = Uuid>) -> String {
        let owner = self.owner;
        let items: String = items
            .map(|item| {
                format!(
                    "<map><key>owner_id</key><uuid>{owner}</uuid>\
                     <key>item_id</key><uuid>{item}</uuid></map>"
                )
            })
            .collect();
        format!(
            "<llsd><map><key>agent_id</key><uuid>{owner}</uuid>\
             <key>items</key><array>{items}</array></map></llsd>"
        )
    }
}

impl Entry {
    fn read(map: Node) -> Option<Self> {
        let id = id(map, "item_id")?;
        let kind = number(map, "type")?;
        let permissions = field(map, "permissions").filter(|node| node.has_tag_name("map"));
        let mask = |name| permissions.and_then(|map| bits(map, name)).unwrap_or(0);
        let text = |name| {
            let text = field(map, name).and_then(|node| node.text());
            let text = text.unwrap_or_default();
            text[..text.floor_char_boundary(MAX_TEXT)].to_owned()
        };
        Some(Self {
            id,
            parent: self::id(map, "parent_id"),
            target: if kind == LINK {
                Some(self::id(map, "asset_id").unwrap_or_default())
            } else {
                None
            },
            kind,
            used_as: number(map, "inv_type"),
            wear: WearItem {
                item: ItemId(id.into_bytes()),
                flags: bits(map, "flags").unwrap_or(0),
                group_mask: mask("group_mask"),
                everyone_mask: mask("everyone_mask"),
                next_owner_mask: mask("next_owner_mask"),
                name: text("name"),
                description: text("desc"),
            },
        })
    }

    fn may_be_attached(&self) -> bool {
        match self.kind {
            OBJECT => true,
            LINK => self
                .used_as
                .is_none_or(|kind| !NOT_ATTACHED.contains(&kind)),
            _ => false,
        }
    }

    fn leads_to(&self) -> Uuid {
        self.target.unwrap_or(self.id)
    }

    fn settle(
        self,
        known: &mut BTreeMap<Uuid, Self>,
        absent: &BTreeSet<Uuid>,
    ) -> Option<SavedPiece> {
        let item = self.leads_to();
        let link = self.wear.name.clone();
        let target = if self.target.is_some() {
            known.remove(&item)
        } else {
            Some(self)
        };
        let (name, found) = match target {
            Some(target) if target.kind == OBJECT => {
                (target.wear.name.clone(), Found::Item(target.wear))
            }
            Some(_) => return None,
            None if item.is_nil() || absent.contains(&item) => (link, Found::Gone),
            None => (link, Found::Unanswered),
        };
        Some(SavedPiece { item, name, found })
    }
}

/// Reads the folder with this ID from an answer that can hold several.
fn folder<T>(answer: &str, wanted: Uuid, read: impl FnOnce(Node) -> T) -> Option<T> {
    let document = Document::parse(answer).ok()?;
    let folders = field(child(document.root_element(), "map")?, "folders")?;
    let folder = folders
        .children()
        .find(|folder| id(*folder, "folder_id") == Some(wanted))?;
    Some(read(folder))
}

/// The items in an answer. None for one that is there and cannot be read.
fn items_in(answer: &str) -> Option<BTreeMap<Uuid, Option<Entry>>> {
    let document = Document::parse(answer).ok()?;
    let items = items(child(document.root_element(), "map")?)?;
    Some(
        items
            .filter_map(|item| Some((id(item, "item_id")?, Entry::read(item))))
            .collect(),
    )
}

fn items<'a>(map: Node<'a, 'a>) -> Option<impl Iterator<Item = Node<'a, 'a>>> {
    let items = field(map, "items").filter(|items| items.has_tag_name("array"))?;
    Some(items.children().filter(Node::is_element))
}

fn id(map: Node, name: &str) -> Option<Uuid> {
    let value = field(map, name)?;
    match value.text() {
        Some(text) => Uuid::parse_str(text.trim()).ok(),
        None => value.has_tag_name("uuid").then(Uuid::nil),
    }
}

/// An empty integer means zero.
fn number(map: Node, name: &str) -> Option<i64> {
    let value = field(map, name)?;
    match value.text() {
        Some(text) => text.trim().parse().ok(),
        None => value.has_tag_name("integer").then_some(0),
    }
}

/// These fields have 32 bits, and the sign is one of them.
fn bits(map: Node, name: &str) -> Option<u32> {
    let value = number(map, name)?;
    let signed = i32::try_from(value).ok().map(i32::cast_unsigned);
    signed.or_else(|| value.try_into().ok())
}
