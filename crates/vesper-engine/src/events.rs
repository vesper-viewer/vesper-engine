// SPDX-License-Identifier: MPL-2.0

#[cfg(test)]
pub(crate) mod tests;

use crate::inbox::{self, child, field};
use roxmltree::{Document, Node};
use std::{
    ops::ControlFlow,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
use ureq::Agent;

const _: () = assert!(
    log::STATIC_MAX_LEVEL as usize <= log::LevelFilter::Info as usize,
    "debug and trace logging in the HTTP client would expose service addresses and private chat"
);

const CAPABILITY: &str = "EventQueueGet";
const SEED_TIMEOUT: Duration = Duration::from_secs(30);
/// Second Life answers an idle request after 30 seconds and OpenSimulator after 58.
const POLL_TIMEOUT: Duration = Duration::from_secs(90);
/// Stopping interrupts a request, except while it looks up a name or connects.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER: u64 = 1024 * 1024;

const FIRST_PAUSE: Duration = Duration::from_secs(1);
/// Second Life gives up on a teleport about 17 seconds after it queues the result.
const LONGEST_PAUSE: Duration = Duration::from_secs(8);

pub(crate) struct RegionEvent<'a> {
    pub name: &'a str,
    pub body: Node<'a, 'a>,
}

pub(crate) struct Source {
    origin: String,
    seed: String,
}

struct Queue {
    url: String,
    last: Option<i32>,
}

enum Step {
    Opened(Queue),
    Ended,
    Delivered,
    Nothing,
}

pub(crate) fn listen<T>(
    agent: &Agent,
    source: &Source,
    line: &Receiver<T>,
    mut deliver: impl FnMut(&[RegionEvent<'_>]),
) {
    let mut queue: Option<Queue> = None;
    let mut pace = Pace(FIRST_PAUSE);
    while !stopped(line) {
        let started = Instant::now();
        let step = match &mut queue {
            None => source.open(agent),
            Some(queue) => queue.poll(agent, &mut deliver),
        };
        match step {
            Step::Opened(opened) => {
                queue = Some(opened);
                continue;
            }
            Step::Delivered => {
                pace = Pace(FIRST_PAUSE);
                continue;
            }
            Step::Ended => queue = None,
            Step::Nothing => {}
        }
        if wait(line, pace.pause_after(started.elapsed())).is_break() {
            return;
        }
    }
}

struct Pace(Duration);

impl Pace {
    fn pause_after(&mut self, taken: Duration) -> Duration {
        let pause = self.0.saturating_sub(taken);
        self.0 = if taken >= LONGEST_PAUSE {
            FIRST_PAUSE
        } else {
            (self.0 * 2).min(LONGEST_PAUSE)
        };
        pause
    }
}

pub(crate) fn stopped<T>(line: &Receiver<T>) -> bool {
    wait(line, Duration::ZERO).is_break()
}

fn wait<T>(line: &Receiver<T>, time: Duration) -> ControlFlow<()> {
    match line.recv_timeout(time) {
        Err(RecvTimeoutError::Timeout) => ControlFlow::Continue(()),
        Ok(_) | Err(RecvTimeoutError::Disconnected) => ControlFlow::Break(()),
    }
}

impl Source {
    pub fn new(origin: &str, seed: &str) -> Option<Self> {
        inbox::validate_seed(origin, seed)?;
        Some(Self {
            origin: origin.to_owned(),
            seed: seed.to_owned(),
        })
    }

    pub fn scheme(&self) -> &str {
        self.seed.split_once("://").map_or("", |(scheme, _)| scheme)
    }

    fn open(&self, agent: &Agent) -> Step {
        self.capability(agent, CAPABILITY)
            .map_or(Step::Nothing, |url| Step::Opened(Queue { url, last: None }))
    }

    fn capability(&self, agent: &Agent, name: &str) -> Option<String> {
        let request = format!("<llsd><array><string>{name}</string></array></llsd>");
        let answer = post(agent, &self.seed, &request, SEED_TIMEOUT).ok()?;
        let document = Document::parse(&answer).ok()?;
        let map = child(document.root_element(), "map")?;
        inbox::granted(map, name, &self.origin, &self.seed).map(str::to_owned)
    }

    #[cfg(feature = "conferences")]
    pub fn ask(&self, name: &str, request: &str, wanted: impl Fn() -> bool) -> Option<String> {
        let agent = crate::login::agent(self.scheme()).ok()?;
        let url = self.capability(&agent, name).filter(|_| wanted())?;
        post(&agent, &url, request, SEED_TIMEOUT).ok()
    }
}

impl Queue {
    fn poll(&mut self, agent: &Agent, deliver: &mut impl FnMut(&[RegionEvent<'_>])) -> Step {
        let ack = self.last.unwrap_or_default();
        let request = format!(
            "<llsd><map><key>ack</key><integer>{ack}</integer>\
             <key>done</key><boolean>false</boolean></map></llsd>"
        );
        match post(agent, &self.url, &request, POLL_TIMEOUT) {
            Ok(answer) => self.read(&answer, deliver).unwrap_or(Step::Nothing),
            Err(ureq::Error::StatusCode(404 | 410)) => Step::Ended,
            Err(_) => Step::Nothing,
        }
    }

    /// Numbering can restart, so only the number just handled marks a repeat.
    fn read(&mut self, answer: &str, deliver: &mut impl FnMut(&[RegionEvent<'_>])) -> Option<Step> {
        let document = Document::parse(answer).ok()?;
        let map = child(document.root_element(), "map")?;
        let id = field(map, "id").filter(|id| id.has_tag_name("integer"))?;
        let id = id.text().map_or(Some(0), |id| id.trim().parse().ok())?;
        if self.last == Some(id) {
            return None;
        }
        let batch: Vec<_> = field(map, "events")
            .filter(|events| events.has_tag_name("array"))?
            .children()
            .filter_map(event)
            .collect();
        if !batch.is_empty() {
            deliver(&batch);
        }
        self.last = Some(id);
        (!batch.is_empty()).then_some(Step::Delivered)
    }
}

fn event<'a>(node: Node<'a, 'a>) -> Option<RegionEvent<'a>> {
    let name = field(node, "message").filter(|name| name.has_tag_name("string"))?;
    Some(RegionEvent {
        name: name.text()?,
        body: field(node, "body")?,
    })
}

fn post(agent: &Agent, url: &str, request: &str, limit: Duration) -> Result<String, ureq::Error> {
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
        .limit(MAX_ANSWER)
        .read_to_vec()?;
    Ok(String::from_utf8_lossy(&answer).into_owned())
}
