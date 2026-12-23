// SPDX-License-Identifier: MPL-2.0
//! Terminal input shared by the Linux rehearsal and supervised check.
use nix::{
    poll::{PollFd, PollFlags, poll},
    sys::termios::{LocalFlags, SetArg::TCSAFLUSH, tcgetattr, tcsetattr},
};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::{fd::AsFd, unix::fs::OpenOptionsExt},
};
use vesper_engine::LoginError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Confirmation(&'static str),
    Username(&'static str),
    Password(&'static str),
    Code,
}

impl Field {
    pub fn read(self, cancelled: impl Fn() -> bool) -> Result<String, LoginError> {
        self.input(cancelled)
            .ok()
            .flatten()
            .ok_or(LoginError::Cancelled)
    }

    fn input(self, cancelled: impl Fn() -> bool) -> io::Result<Option<String>> {
        let mut tty = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open("/dev/tty")?;
        let original = tcgetattr(&tty)?;
        let mut mode = original.clone();
        let hidden = matches!(self, Self::Password(_));
        mode.local_flags
            .insert(LocalFlags::ICANON | LocalFlags::ISIG);
        mode.local_flags.set(LocalFlags::ECHO, !hidden);
        mode.local_flags.remove(LocalFlags::ECHONL);
        // Set echo before showing the label. Discard typeahead across fields.
        tcsetattr(&tty, TCSAFLUSH, &mode)?;
        let result = (|| {
            let label = match self {
                Self::Confirmation(s) | Self::Username(s) | Self::Password(s) => s,
                Self::Code => "Verification code (six digits): ",
            };
            tty.write_all(label.as_bytes())?;
            // Linux canonical input returns a single line of up to 4096 bytes.
            let mut line = [0; 4096];
            while !cancelled() {
                let mut fds = [PollFd::new(tty.as_fd(), PollFlags::POLLIN)];
                if poll(&mut fds, 100u16)? == 0 {
                    continue;
                }
                let n = tty.read(&mut line)?;
                if cancelled() || n <= 1 || n == line.len() || line[n - 1] != b'\n' {
                    return Ok(None);
                }
                return Ok(String::from_utf8(line[..n - 1].to_vec()).ok());
            }
            Ok(None)
        })();
        tcsetattr(&tty, TCSAFLUSH, &original)?;
        if hidden {
            writeln!(tty)?;
        }
        result
    }
}
