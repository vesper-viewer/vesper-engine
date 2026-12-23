// SPDX-License-Identifier: MPL-2.0
use crate::login::Grant;
use std::net::SocketAddrV4;

pub const ENDPOINT: &str = "https://login.agni.lindenlab.com/cgi-bin/login.cgi";

pub(crate) fn valid(grant: &Grant) -> bool {
    let agent = grant.pass.agent;
    permitted(grant.simulator)
        && grant.pass.circuit_code != 0
        && agent.agent_id != [0; 16]
        && agent.session_id != [0; 16]
        && agent.agent_id != agent.session_id
}

// Only the authenticated login response may select a simulator. Exclude IANA
// special-purpose IPv4 networks, multicast and ports outside the simulator range.
pub(crate) fn permitted(simulator: SocketAddrV4) -> bool {
    (12000..=29999).contains(&simulator.port())
        && !matches!(
            simulator.ip().octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 31, 196, _]
                | [192, 52, 193, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [192, 175, 48, _]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        )
}
