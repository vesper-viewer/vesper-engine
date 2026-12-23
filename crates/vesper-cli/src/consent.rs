// SPDX-License-Identifier: MPL-2.0
use crate::prompt::Field;
use vesper_engine::{
    LoginError, Uuid, VIEWER_VERSION,
    supervised::{CHANNEL, ENDPOINT},
};

pub fn no_arguments(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(), &'static str> {
    match args.next() {
        None => Ok(()),
        Some(_) => Err("No arguments accepted."),
    }
}

pub fn confirm(peer: Option<Uuid>, read: impl FnOnce(Field) -> Result<String, LoginError>) -> bool {
    let (action, notice) = match peer {
        None => ("SIGN IN ONCE", "The assigned simulator receives your avatar, session and circuit IDs\n\
                 over UDP for entry and immediate logout. No chat, saved login or automatic terms acceptance.\n\
                 Continue only if you have approval and agree to the applicable terms.".to_owned()),
        Some(id) => ("CHAT ONCE", format!("Your avatar, session and circuit IDs and chat travel over UDP\n\
                 to the assigned simulator. Nearby is public. Direct IMs go only to {id}.\n\
                 Others may keep messages. No saved login, transcript, inbox retrieval or automatic terms acceptance.\n\
                 Continue only with approval, a consenting peer and agreement to the applicable terms.")),
    };
    read(Field::Confirmation(format!(
        "{CHANNEL} {VIEWER_VERSION} (private test)\n\
         One real Second Life sign-in at {ENDPOINT}\n\
         Sends your account name, password digest, a code if requested, viewer and Linux versions,\n\
         address width, and hashes of the default network interface MAC and a disk UUID to Linden Lab.\n\
         Your IP is visible. {notice}\n\
         https://lindenlab.com/tos\nhttps://lindenlab.com/legal/second-life-terms-and-conditions\n\
         https://go.secondlife.com/corporate/third-party-viewers\n\
         Only the password is hidden. Empty input cancels. Do not retry an uncertain result.\n\
         Type {action} to continue: "
    ))).is_ok_and(|answer| answer == action)
}
