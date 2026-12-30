// SPDX-License-Identifier: MPL-2.0
use super::{Found, SavedPiece, Source};
use crate::Uuid;
use roxmltree::Document;
use std::collections::BTreeMap;
use vesper_proto::{ItemId, WearItem};

const ORIGIN: &str = "http://127.0.0.1:9";
const OWNER: Uuid = Uuid::from_u128(0x11);
pub(crate) const ROOT: Uuid = Uuid::from_u128(0x100);
const OUTFIT: Uuid = Uuid::from_u128(0x146);
const ELSEWHERE: Uuid = Uuid::from_u128(0x1ff);
const BODY_PART: u8 = 13;
const OBJECT: u8 = 6;
const LINK: u8 = 24;
const FOLDER_LINK: u8 = 25;

pub(crate) struct Item {
    id: u128,
    parent: Uuid,
    kind: u8,
    used_as: u8,
    target: u128,
    pub name: &'static str,
}

impl Item {
    fn xml(&self) -> String {
        format!(
            "<map><key>agent_id</key><uuid>{OWNER}</uuid>\
             <key>asset_id</key><uuid>{}</uuid><key>created_at</key><integer>1</integer>\
             <key>desc</key><string>worn</string><key>flags</key><integer>7</integer>\
             <key>item_id</key><uuid>{}</uuid><key>name</key><string>{}</string>\
             <key>parent_id</key><uuid>{}</uuid><key>permissions</key><map>\
             <key>everyone_mask</key><integer/><key>group_mask</key><integer>1</integer>\
             <key>next_owner_mask</key><integer>-2147475456</integer></map>\
             <key>type</key><integer>{}</integer><key>inv_type</key><integer>{}</integer></map>",
            Uuid::from_u128(self.target),
            Uuid::from_u128(self.id),
            self.name,
            self.parent,
            self.kind,
            self.used_as,
        )
    }
}

pub(crate) fn link(id: u128, target: u128) -> Item {
    Item {
        id,
        parent: OUTFIT,
        kind: LINK,
        used_as: 6,
        target,
        name: "a link",
    }
}

pub(crate) fn object(id: u128) -> Item {
    Item {
        id,
        parent: ELSEWHERE,
        kind: OBJECT,
        used_as: 6,
        target: 0xa55e7,
        name: "an object",
    }
}

/// Answers like a region. The folder's answer lists what the caller puts there.
pub(crate) struct Inventory {
    pub origin: String,
    folder: Vec<Item>,
    items: BTreeMap<u128, Item>,
    /// How many lookups of items it answers before it fails.
    works_for: usize,
    asked: Vec<String>,
}

impl Inventory {
    pub fn new(folder: Vec<Item>, items: impl IntoIterator<Item = Item>) -> Self {
        Self {
            origin: ORIGIN.into(),
            folder,
            items: items.into_iter().map(|item| (item.id, item)).collect(),
            works_for: usize::MAX,
            asked: Vec::new(),
        }
    }

    pub fn answer(&mut self, path: &str, request: &str) -> String {
        self.asked.push(request.to_owned());
        let origin = &self.origin;
        match path {
            _ if request.contains("FetchInventoryDescendents2") => format!(
                "<llsd><map><key>FetchInventoryDescendents2</key><string>{origin}/folders</string>\
                 <key>FetchInventory2</key><string>{origin}/items</string></map></llsd>"
            ),
            "/folders" if request.contains(&ROOT.to_string()) => folder(
                ROOT,
                &format!(
                    "<key>categories</key><array>{}{}</array>",
                    category(ELSEWHERE, 5),
                    category(OUTFIT, 46)
                ),
            ),
            "/folders" => {
                let items: String = self.folder.iter().map(Item::xml).collect();
                folder(OUTFIT, &format!("<key>items</key><array>{items}</array>"))
            }
            "/items" => {
                if self.works_for == 0 {
                    return "<llsd><map><key>items</key><array/></map></llsd>".into();
                }
                self.works_for -= 1;
                let known = self.items.values().chain(&self.folder);
                let asked =
                    known.filter(|item| request.contains(&Uuid::from_u128(item.id).to_string()));
                let items: String = asked.map(Item::xml).collect();
                format!("<llsd><map><key>items</key><array>{items}</array></map></llsd>")
            }
            path => panic!("unexpected {path}"),
        }
    }

    fn read(&mut self) -> Option<Vec<SavedPiece>> {
        source().read(|url, request| Some(self.answer(url.strip_prefix(ORIGIN)?, request)))
    }

    fn found(&mut self) -> Vec<(u128, &'static str)> {
        let pieces = self.read().unwrap().into_iter().map(|piece| {
            let found = match piece.found {
                Found::Item(wear) => {
                    assert_eq!(wear.item, ItemId(piece.item.into_bytes()));
                    assert_eq!(wear.name, piece.name);
                    "item"
                }
                Found::Gone => "gone",
                Found::Unanswered => "unanswered",
            };
            (piece.item.as_u128(), found)
        });
        pieces.collect()
    }
}

fn source() -> Source {
    Source {
        origin: ORIGIN.into(),
        seed: format!("{ORIGIN}/seed"),
        owner: OWNER,
        root: ROOT,
    }
}

fn category(id: Uuid, kind: u8) -> String {
    format!(
        "<map><key>category_id</key><uuid>{id}</uuid><key>name</key><string>x</string>\
         <key>parent_id</key><uuid>{ROOT}</uuid><key>type_default</key><integer>{kind}</integer></map>"
    )
}

fn folder(id: Uuid, contents: &str) -> String {
    format!(
        "<llsd><map><key>folders</key><array><map><key>folder_id</key><uuid>{id}</uuid>\
         {contents}</map></array></map></llsd>"
    )
}

#[test]
fn links_lead_to_attachments_and_nothing_else_is_kept() {
    let clothes = Item {
        used_as: 18,
        ..link(3, 0x3a)
    };
    let body = Item {
        kind: BODY_PART,
        ..object(0x4a)
    };
    let folder_link = Item {
        kind: FOLDER_LINK,
        ..link(5, 0x5a)
    };
    let direct = Item {
        parent: OUTFIT,
        ..object(0x6a)
    };
    let mut inventory = Inventory::new(
        vec![
            link(1, 0x1a),
            object(0x2a),
            link(2, 0x2a),
            clothes,
            link(4, 0x4a),
            folder_link,
            direct,
        ],
        [object(0x1a), body],
    );
    let found = [(0x1a, "item"), (0x2a, "item"), (0x6a, "item")];
    assert_eq!(inventory.found(), found);
    let [seed, root, outfit, items] = &inventory.asked[..] else {
        panic!("{:?}", inventory.asked);
    };
    assert!(seed.contains("<string>ObjectAnimation</string>"));
    assert!(root.contains("<key>fetch_items</key><boolean>false</boolean>"));
    assert!(outfit.contains(&OUTFIT.to_string()));
    let asks_for = |id| items.contains(&Uuid::from_u128(id).to_string());
    assert!(asks_for(0x1a) && asks_for(0x4a));
    assert!(!asks_for(0x2a), "the folder's answer had it");
    assert!(!asks_for(0x3a) && !asks_for(0x5a), "not an attachment");

    let pieces = inventory.read().unwrap();
    let Found::Item(wear) = &pieces[0].found else {
        panic!("the item is there");
    };
    let expected = WearItem {
        item: ItemId(Uuid::from_u128(0x1a).into_bytes()),
        flags: 7,
        group_mask: 1,
        everyone_mask: 0,
        next_owner_mask: 0x8000_2000,
        name: "an object".into(),
        description: "worn".into(),
    };
    assert!(*wear == expected);
}

#[test]
fn an_item_is_gone_only_if_the_inventory_answered() {
    let broken = || vec![link(1, 0x1a), link(2, 0x2a), link(3, 0), link(4, 0x2a)];
    let mut inventory = Inventory::new(broken(), [object(0x1a)]);
    let found = [(0x1a, "item"), (0x2a, "gone"), (0, "gone")];
    assert_eq!(inventory.found(), found);
    assert_eq!(inventory.read().unwrap()[1].name, "a link");

    let mut silent = Inventory::new(broken(), [object(0x1a)]);
    silent.works_for = 0;
    let found = [(0x1a, "unanswered"), (0x2a, "unanswered"), (0, "gone")];
    assert_eq!(silent.found(), found);
}

#[test]
fn an_item_that_cannot_be_read_is_not_gone() {
    let mut inventory = Inventory::new(vec![link(1, 0x1a), link(2, 0x2a)], [object(0x1a)]);
    let source = source();
    let read = source.read(|url, request| {
        let answer = inventory.answer(url.strip_prefix(ORIGIN)?, request);
        Some(answer.replace("<key>type</key><integer>6</integer>", ""))
    });
    let found = read.unwrap().into_iter().map(|piece| piece.found);
    let found: Vec<_> = found.collect();
    assert!(matches!(found[..], [Found::Unanswered, Found::Gone]));
}

#[test]
fn a_large_outfit_is_read_in_parts_and_a_huge_one_is_not() {
    let links = |count| (1..=count).map(|id| link(id, id + 0x1000)).collect();
    let objects = |count| (1..=count).map(|id| object(id + 0x1000));
    let mut large = Inventory::new(links(512), objects(512));
    large.works_for = 10;
    let found = large.found();
    assert_eq!(found.len(), 512);
    assert!(found[..500].iter().all(|(_, found)| *found == "item"));
    assert!(found[500..].iter().all(|(_, found)| *found == "unanswered"));
    assert_eq!(large.asked.len(), 3 + 11);
    assert!(Inventory::new(links(513), objects(513)).read().is_none());
}

#[test]
fn an_answer_without_the_folder_is_no_empty_outfit() {
    let source = source();
    let mut inventory = Inventory::new(vec![link(1, 0x1a)], []);
    for broken in 0..3 {
        for answer in [
            None,
            Some("not XML".to_owned()),
            Some("<llsd><map/></llsd>".to_owned()),
            Some(folder(ELSEWHERE, "")),
            Some(folder(OUTFIT, "")),
            Some(folder(OUTFIT, "<key>items</key><array><map/></array>")),
        ] {
            let mut requests = 0;
            let read = source.read(|url, request| {
                requests += 1;
                if requests == broken + 1 {
                    answer.clone()
                } else {
                    Some(inventory.answer(url.strip_prefix(ORIGIN)?, request))
                }
            });
            assert!(read.is_none());
            assert_eq!(requests, broken + 1);
        }
    }
}

#[test]
fn a_foreign_address_is_not_asked() {
    let source = source();
    let mut requests = 0;
    let read = source.read(|_, _| {
        requests += 1;
        Some(
            "<llsd><map><key>FetchInventoryDescendents2</key>\
             <string>http://192.0.2.1/folders</string></map></llsd>"
                .into(),
        )
    });
    assert!(read.is_none());
    assert_eq!(requests, 1);
}

#[test]
fn the_login_reply_names_the_root_folder() {
    let root = |list: &str| {
        let document = Document::parse(list).unwrap();
        super::root_folder(document.root_element())
    };
    for value in [format!("<string>{ROOT}</string>"), ROOT.to_string()] {
        let list = format!(
            "<value><array><data><value><struct><member><name>folder_id</name>\
             <value>{value}</value></member></struct></value></data></array></value>"
        );
        assert_eq!(root(&list), Some(ROOT));
    }
    assert_eq!(root("<value><array><data/></array></value>"), None);
}
