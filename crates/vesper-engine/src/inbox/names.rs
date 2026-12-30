// SPDX-License-Identifier: MPL-2.0
use super::{Query, Reply, child, field, granted, validate_seed};
use roxmltree::{Document, Node};
use std::sync::Arc;
#[cfg(feature = "display-names")]
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Names {
    pub worker: Option<Worker>,
    pub directory: Option<Directory>,
    pub unanswered_friends: Option<Vec<Uuid>>,
    pub waits_for_teleport: bool,
    #[cfg(feature = "display-names")]
    pub known: Known,
}

#[derive(Clone)]
pub(crate) struct Worker(Arc<()>);

impl Worker {
    pub fn new() -> Self {
        Self(Arc::new(()))
    }
}

impl Names {
    pub fn is_run_by(&self, worker: &Worker) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(&current.0, &worker.0))
    }

    #[cfg(feature = "region-events")]
    pub fn forget_region(&mut self) {
        self.worker = None;
        self.directory = None;
        self.waits_for_teleport = false;
    }
}

#[derive(Clone)]
pub(crate) struct Directory(String);

pub(crate) struct Row {
    pub id: Uuid,
    pub name: String,
    #[cfg(feature = "display-names")]
    pub username: Option<String>,
    #[cfg(feature = "display-names")]
    pub is_default: bool,
    #[cfg(feature = "display-names")]
    pub keep_for: Option<Duration>,
}

impl Directory {
    pub fn open(
        origin: &str,
        seed: &str,
        fetch: &mut impl FnMut(Query<'_>) -> Option<Reply>,
    ) -> Option<Self> {
        let agni = validate_seed(origin, seed)?;
        let reply = fetch(Query::Seed(seed))?;
        let root = Document::parse(&reply.body).ok()?;
        let map = child(root.root_element(), "map")?;
        let url = granted(map, "GetDisplayNames", origin, seed)?;
        Some(Self(if agni {
            format!("{}/", url.trim_end_matches('/'))
        } else {
            url.to_owned()
        }))
    }

    pub fn lookup(
        &self,
        batch: &[Uuid],
        fetch: &mut impl FnMut(Query<'_>) -> Option<Reply>,
    ) -> Option<Vec<Row>> {
        let reply = fetch(Query::Names(&self.0, batch))?;
        let doc = Document::parse(&reply.body).ok()?;
        let map = child(doc.root_element(), "map")?;
        let agents = field(map, "agents")?;
        if !agents.has_tag_name("array") {
            return None;
        }
        let mut rows: Vec<(Uuid, Option<Row>)> = Vec::new();
        for node in agents.children().filter(|n| n.has_tag_name("map")) {
            let Some(row) = Row::read(node).filter(|row| batch.contains(&row.id)) else {
                continue;
            };
            #[cfg(feature = "display-names")]
            let row = Row {
                keep_for: row.keep_for.into_iter().chain(reply.keep_for).min(),
                ..row
            };
            if let Some((_, prior)) = rows.iter_mut().find(|(seen, _)| *seen == row.id) {
                *prior = prior.take().and_then(|prior| prior.agree(row));
            } else {
                rows.push((row.id, Some(row)));
            }
        }
        Some(rows.into_iter().filter_map(|(_, row)| row).collect())
    }
}

impl Row {
    #[cfg(not(feature = "display-names"))]
    fn agree(self, other: Self) -> Option<Self> {
        (self.name == other.name).then_some(self)
    }

    #[cfg(feature = "display-names")]
    fn agree(self, other: Self) -> Option<Self> {
        let same = (&self.name, self.is_default) == (&other.name, other.is_default);
        let same_username = self.username == other.username;
        same.then(|| Self {
            keep_for: self.keep_for.min(other.keep_for),
            username: self.username.filter(|_| same_username),
            ..self
        })
    }

    fn read(node: Node<'_, '_>) -> Option<Self> {
        let id = Uuid::parse_str(field(node, "id")?.text()?).ok()?;
        Some(Self {
            id,
            name: Self::name(node, "display_name")?,
            #[cfg(feature = "display-names")]
            username: Self::name(node, "username"),
            #[cfg(feature = "display-names")]
            is_default: field(node, "is_display_name_default")
                .filter(|value| value.has_tag_name("boolean"))
                .and_then(|value| value.text())
                .is_some_and(|text| matches!(text.trim(), "1" | "true")),
            #[cfg(feature = "display-names")]
            keep_for: field(node, "display_name_expires")
                .map(|date| date.text().and_then(time_until).unwrap_or_default()),
        })
    }

    fn name(node: Node<'_, '_>, key: &str) -> Option<String> {
        let name = field(node, key)
            .filter(|v| v.has_tag_name("string") && v.first_element_child().is_none())?
            .text()?
            .trim();
        let usable = !name.is_empty()
            && !name.chars().any(char::is_control)
            && Uuid::parse_str(name).is_err();
        usable.then(|| name.to_owned())
    }
}

#[cfg(feature = "display-names")]
#[derive(Default)]
pub(crate) struct Known(BTreeMap<Uuid, (crate::AvatarName, Duration)>);

#[cfg(feature = "display-names")]
impl Known {
    const MAX_NAMES: usize = 1000;
    const MAX_NAME_BYTES: usize = 255;

    pub fn get(&self, avatar: Uuid, now: Duration) -> Option<crate::AvatarName> {
        let (name, until) = self.0.get(&avatar)?;
        (*until > now).then(|| name.clone())
    }

    pub fn keep(&mut self, avatar: Uuid, name: crate::AvatarName, until: Duration, now: Duration) {
        self.0.remove(&avatar);
        let too_long = |name: &str| name.len() > Self::MAX_NAME_BYTES;
        if until <= now
            || too_long(name.display_name.text())
            || name.username.as_deref().is_some_and(too_long)
        {
            return;
        }
        if self.0.len() >= Self::MAX_NAMES {
            self.0.retain(|_, (_, until)| *until > now);
        }
        if self.0.len() >= Self::MAX_NAMES {
            let next = self.0.iter().min_by_key(|(_, (_, until))| *until);
            if let Some(next) = next.map(|(&avatar, _)| avatar) {
                self.0.remove(&next);
            }
        }
        self.0.insert(avatar, (name, until));
    }
}

/// LLSD dates are always UTC.
#[cfg(feature = "display-names")]
fn time_until(date: &str) -> Option<Duration> {
    let date = date.trim();
    let date = date.strip_suffix('Z').unwrap_or(date);
    let date = date.strip_suffix("+00:00").unwrap_or(date);
    let (day, time) = date.split_once('T').unwrap_or((date, "00:00:00"));
    let (time, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let [year, month, day] = numbers(day, '-')?;
    let [hour, minute, second] = numbers(time, ':')?;
    if !(1970..10_000).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
        || !is_number(fraction)
    {
        return None;
    }
    let days = days_since_1970(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(Duration::from_secs(seconds).saturating_sub(now))
}

#[cfg(feature = "display-names")]
fn days_since_1970(year: u64, month: u64, day: u64) -> u64 {
    let (year_from_march, month_from_march) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let leap_days = year_from_march / 4 - year_from_march / 100 + year_from_march / 400;
    let days = year_from_march * 365 + leap_days + (month_from_march * 153 + 2) / 5 + day - 1;
    days - 719_468
}

#[cfg(feature = "display-names")]
fn days_in_month(year: u64, month: u64) -> u64 {
    let next = days_since_1970(year + month / 12, month % 12 + 1, 1);
    next - days_since_1970(year, month, 1)
}

#[cfg(feature = "display-names")]
fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(feature = "display-names")]
fn numbers(text: &str, separator: char) -> Option<[u64; 3]> {
    let parts: Option<Vec<_>> = text
        .split(separator)
        .map(|part| is_number(part).then(|| part.parse().ok())?)
        .collect();
    parts?.try_into().ok()
}

/// How long HTTP allows an answer to be reused, after the time it already spent in a cache.
#[cfg(feature = "display-names")]
pub(super) fn keep_for<'a>(
    cache_control: impl Iterator<Item = &'a str>,
    age: Option<&str>,
) -> Option<Duration> {
    let seconds = |text: &str| text.parse().map(Duration::from_secs);
    let mut lasts = None;
    for directive in cache_control.flat_map(|value| value.split(',')) {
        let directive = directive.trim().to_ascii_lowercase();
        if directive == "no-store" || directive == "no-cache" {
            return Some(Duration::ZERO);
        }
        if let Some(value) = directive.strip_prefix("max-age=") {
            let value = seconds(value.trim_matches('"')).unwrap_or_default();
            lasts = Some(lasts.map_or(value, |lasts: Duration| lasts.min(value)));
        }
    }
    let age = age.map(|age| seconds(age.trim()).unwrap_or(Duration::MAX));
    lasts.map(|lasts| lasts.saturating_sub(age.unwrap_or_default()))
}

#[cfg(all(test, feature = "display-names"))]
mod tests {
    use super::*;
    use crate::{AvatarName, DisplayName};

    #[test]
    fn the_shorter_of_two_expiries_counts_and_an_unreadable_one_keeps_nothing() {
        let expires = |date: &str, keep_for| {
            let id = Uuid::from_u128(7);
            let reply = Reply {
                body: format!(
                    "<llsd><map><key>agents</key><array><map><key>id</key><uuid>{id}</uuid>\
                     <key>display_name</key><string>Ada</string>{date}</map></array></map></llsd>"
                ),
                keep_for,
            };
            let mut reply = Some(reply);
            let rows = Directory(String::new()).lookup(&[id], &mut |_| reply.take());
            rows.unwrap()[0].keep_for
        };
        let day = Duration::from_secs(86_400);
        let date = |text: &str| format!("<key>display_name_expires</key><date>{text}</date>");
        assert_eq!(expires("", None), None);
        assert_eq!(expires("", Some(day)), Some(day));
        for past in [
            "2006-02-01T14:29:53.43Z",
            "2010-04-16",
            "soon",
            "",
            "2030-13-01",
            "9999-02-29",
            "9999-04-31T00:00:00Z",
            "9999-01-00",
            "9999-01-01T00:00:00.invalid",
            "+9999-01-01",
        ] {
            assert_eq!(
                expires(&date(past), Some(day)),
                Some(Duration::ZERO),
                "{past}"
            );
        }
        for far in [
            "9999-02-28T00:00:00Z",
            "9996-02-29T00:00:00Z",
            "9999-12-31",
            "9999-02-28T00:00:00.142178+00:00Z",
            "9999-02-28T00:00:00+00:00",
        ] {
            assert_eq!(expires(&date(far), Some(day)), Some(day), "{far}");
            assert!(
                expires(&date(far), None).unwrap() > day * 365 * 7000,
                "{far}"
            );
        }
    }

    #[test]
    fn repeated_rows_count_only_if_they_agree_and_then_for_the_shorter_time() {
        let id = Uuid::from_u128(7);
        let read = |rows: [(&str, &str); 2]| {
            let rows = rows.map(|(default, expires)| {
                format!(
                    "<map><key>id</key><uuid>{id}</uuid><key>display_name</key>\
                     <string>Ada</string><key>is_display_name_default</key>\
                     <boolean>{default}</boolean><key>display_name_expires</key>\
                     <date>{expires}</date></map>"
                )
            });
            let mut reply = Some(Reply {
                body: format!(
                    "<llsd><map><key>agents</key><array>{}</array></map></llsd>",
                    rows.concat()
                ),
                keep_for: None,
            });
            let rows = Directory(String::new()).lookup(&[id], &mut |_| reply.take());
            rows.unwrap().pop().map(|row| row.keep_for)
        };
        let [later, past] = ["9999-01-01", "2010-01-01"];
        assert_eq!(read([("0", later), ("1", later)]), None);
        for rows in [[("0", later), ("0", past)], [("0", past), ("0", later)]] {
            assert_eq!(read(rows), Some(Some(Duration::ZERO)));
        }
    }

    #[test]
    fn a_date_counts_days_from_the_calendar() {
        let minutes = |date| {
            let base = time_until("9000-01-01").unwrap();
            let gap = time_until(date).unwrap().abs_diff(base);
            (gap.as_secs() + 30) / 60
        };
        for (date, days) in [("9000-02-28", 58), ("9000-03-01", 59), ("9001-01-01", 365)] {
            assert_eq!(minutes(date), days * 1440, "{date}");
        }
        assert_eq!(minutes("9000-01-01T01:02:00Z"), 62);
        let leap = time_until("8000-03-01").unwrap() - time_until("8000-02-28").unwrap();
        assert_eq!((leap.as_secs() + 30) / 86_400, 2);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let known = time_until("2100-01-01T00:00:00Z").unwrap() + now;
        assert!(known.as_secs().abs_diff(4_102_444_800) <= 1);
    }

    #[test]
    fn http_can_forbid_or_limit_keeping_an_answer() {
        let seconds = |value: &str| keep_for([value].into_iter(), None).map(|time| time.as_secs());
        assert_eq!(seconds("private"), None);
        assert_eq!(seconds("private, Max-Age=300"), Some(300));
        assert_eq!(seconds("max-age=300, no-store"), Some(0));
        assert_eq!(seconds("no-cache"), Some(0));
        assert_eq!(seconds("max-age=later"), Some(0));
        assert_eq!(seconds("max-age=0, max-age=30"), Some(0));
        let aged = |age| keep_for(["max-age=30"].into_iter(), Some(age));
        assert_eq!(aged("10"), Some(Duration::from_secs(20)));
        for stale in ["40", "old", ""] {
            assert_eq!(aged(stale), Some(Duration::ZERO), "{stale}");
        }
        assert_eq!(keep_for(std::iter::empty(), Some("10")), None);
    }

    #[test]
    fn known_names_expire_and_stay_bounded() {
        let mut known = Known::default();
        let second = Duration::from_secs;
        let name = |text: &str, username: &str| AvatarName {
            display_name: DisplayName::Chosen(text.into()),
            username: Some(username.into()),
        };
        for avatar in 1..=1500 {
            let until = second(10_000 - avatar as u64);
            known.keep(
                Uuid::from_u128(avatar),
                name("Ada", "ada"),
                until,
                second(1),
            );
        }
        assert_eq!(known.0.len(), 1000);
        assert!(known.get(Uuid::from_u128(1), second(1)).is_some());
        assert_eq!(known.get(Uuid::from_u128(1), second(9999)), None);
        let long = "a".repeat(256);
        for (text, username, until) in [
            (long.as_str(), "ada", 9000),
            ("Ada", long.as_str(), 9000),
            ("Ada", "ada", 1),
        ] {
            let name = name(text, username);
            known.keep(Uuid::from_u128(1), name, second(until), second(1));
            assert_eq!(known.get(Uuid::from_u128(1), Duration::ZERO), None);
        }
    }
}
