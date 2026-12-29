// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::client::{
    SendKind,
    support::{enter_opensim, enter_opensim_with, region_password},
};

fn processor_time() -> Duration {
    let used = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    used.try_into().unwrap()
}

fn resident_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with("VmRSS"))
        .unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn ask_for_the_parcel(client: &Client) -> Instant {
    const PARCEL_PROPERTIES_REQUEST: u32 = 0xff0b;
    let mut state = lock(&client.state);
    let agent = state.link.as_ref().unwrap().agent;
    let mut payload = [agent.agent_id, agent.session_id].concat();
    payload.extend(1_i32.to_le_bytes());
    for edge in [0_f32, 0., 4., 4.] {
        payload.extend(edge.to_le_bytes());
    }
    payload.push(0);
    let request = Message::Unknown {
        id: PARCEL_PROPERTIES_REQUEST,
        payload,
    };
    state.send(request, SendKind::Silent).unwrap();
    state.flush_and_wake();
    Instant::now()
}

#[test]
#[ignore = "scripts/test-chat supplies the isolated region and disposable accounts"]
fn hold_in_region() {
    let password = region_password();
    let seconds = |name| std::env::var(name).map_or(0, |value| value.parse().unwrap());
    let hold = Duration::from_secs(seconds("VESPER_HOLD"));
    let listens = std::env::var_os("VESPER_DEAF").is_none();
    let (ada, ada_events) = Client::new();
    if listens {
        ada.listen_for_region_events();
    }
    let ada_id = enter_opensim_with(&ada, &ada_events, "Ada", &password).unwrap();
    let (ben, ben_events, ben_id) = enter_opensim("Ben", &password).unwrap();
    let exchange = |line: &str| {
        for (from, to, events, speaker) in [
            (&ada, ben_id, &ben_events, ada_id),
            (&ben, ada_id, &ada_events, ben_id),
        ] {
            from.send(Conversation::Im(to), line).unwrap();
            loop {
                let event = events.recv_timeout(WAIT).unwrap();
                assert!(!matches!(event, Event::Closed(_) | Event::Unconfirmed(_)));
                if matches!(event, Event::Message { from, text, .. } if from.id == speaker && text == line)
                {
                    break;
                }
            }
        }
    };
    exchange("before the wait");
    let names = || -> Vec<String> {
        let state = lock(&ada.state);
        state
            .region_events
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    };
    let entered = Instant::now();
    while listens && names().is_empty() {
        assert!(entered.elapsed() < WAIT, "no event arrived");
        thread::sleep(Duration::from_millis(1));
    }
    println!("Region events after {:?}: {:?}", entered.elapsed(), names());

    let (started, used, memory) = (Instant::now(), processor_time(), resident_kib());
    thread::sleep(hold);
    let used = processor_time() - used;
    let held = started.elapsed();
    if !hold.is_zero() {
        let share = used.as_secs_f64() / held.as_secs_f64() * 100.0;
        println!(
            "Held for {held:?} with listening {listens}. Two clients used {used:?}, {share:.4}% of \
             one core. Memory went from {memory} KiB to {} KiB",
            resident_kib()
        );
        assert!(share <= 1.0);
    }
    assert_eq!(std::sync::Arc::weak_count(&ada.state), usize::from(listens));
    if listens {
        let before = names().len();
        let asked = ask_for_the_parcel(&ada);
        while names().len() == before {
            assert!(asked.elapsed() < WAIT, "the queue went quiet");
            thread::sleep(Duration::from_millis(1));
        }
        println!(
            "{:?} arrived {:?} after the request",
            names().last(),
            asked.elapsed()
        );
    }
    exchange("after the wait");
    for (client, events) in [(ada, ada_events), (ben, ben_events)] {
        client.log_out();
        listener_is_gone(&client);
        let closed = events
            .iter()
            .find(|event| matches!(event, Event::Closed(_)));
        println!("{closed:?}");
        let reasons = [CloseReason::LoggedOut, CloseReason::LogoutUnconfirmed];
        assert!(reasons.map(Event::Closed).contains(&closed.unwrap()));
    }
}
