// SPDX-License-Identifier: MPL-2.0
//! One interactive Linux login followed immediately by logout.
use std::process::ExitCode;

#[cfg(target_os = "linux")]
#[path = "../prompt.rs"]
mod prompt;

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("This private sign-in check requires Linux.");
    ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use std::sync::atomic::{AtomicBool, Ordering};
    static CANCELLED: AtomicBool = AtomicBool::new(false);
    if std::env::args_os().len() != 1 {
        eprintln!("No arguments accepted.");
        return ExitCode::FAILURE;
    }
    if ctrlc::set_handler(|| CANCELLED.store(true, Ordering::SeqCst)).is_err() {
        eprintln!("Cannot handle cancellation. Nothing sent.");
        return ExitCode::FAILURE;
    }
    let cancelled = || CANCELLED.load(Ordering::SeqCst);
    let tty = terminal::Terminal {
        cancelled,
        read: |field: prompt::Field| field.read(cancelled).ok(),
    };
    let result = vesper_engine::supervised::sign_in_and_out(&tty).and_then(terminal::report);
    match result {
        Ok(status) => {
            println!("{status}");
            ExitCode::SUCCESS
        }
        Err(status) => {
            eprintln!("{status}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
mod terminal {
    use crate::prompt::Field;
    use std::io::{self, Write};
    use vesper_engine::{
        Credentials, LoginError, VIEWER_VERSION,
        supervised::{CHANNEL, ENDPOINT, Outcome, Prompts},
    };

    pub(super) struct Terminal<R, C> {
        pub read: R,
        pub cancelled: C,
    }

    impl<R: Fn(Field) -> Option<String>, C: Fn() -> bool> Terminal<R, C> {
        fn input(&self, field: Field) -> Result<String, LoginError> {
            if self.cancelled() {
                return Err(LoginError::Cancelled);
            }
            (self.read)(field)
                .filter(|s| !s.is_empty())
                .ok_or(LoginError::Cancelled)
        }
    }

    impl<R: Fn(Field) -> Option<String>, C: Fn() -> bool> Prompts for Terminal<R, C> {
        fn cancelled(&self) -> bool {
            (self.cancelled)()
        }

        fn confirm(&self) -> bool {
            if writeln!(io::stderr(),
                "{CHANNEL} {VIEWER_VERSION} (private test)\n\
                 One real Second Life sign-in at {ENDPOINT}\n\
                 Sends your account name, password digest, a code if requested, viewer and Linux versions,\n\
                 address width, and hashes of the default network interface MAC and a disk UUID to Linden Lab.\n\
                 Your IP is visible. The assigned simulator receives your avatar, session and circuit IDs\n\
                 over UDP for entry and immediate logout. No chat, saved login or automatic terms acceptance.\n\
                 Continue only if you have approval and agree to the applicable terms.\n\
                 https://lindenlab.com/tos\nhttps://lindenlab.com/legal/second-life-terms-and-conditions\n\
                 https://go.secondlife.com/corporate/third-party-viewers\n\
                 Only the password is hidden. Empty input cancels. Do not retry an uncertain result."
            ).is_err() { return false; }
            self.input(Field::Confirmation("Type SIGN IN ONCE to continue: "))
                .as_deref()
                .is_ok_and(|s| s == "SIGN IN ONCE")
        }

        fn credentials(&self) -> Result<Credentials, LoginError> {
            let name = self.input(Field::Username("Username (single name or first.last): "))?;
            let (first, last) = name.split_once(['.', ' ']).unwrap_or((&name, "Resident"));
            if first.is_empty()
                || last.is_empty()
                || last.contains(['.', ' '])
                || name.chars().any(char::is_control)
            {
                return Err(LoginError::Cancelled);
            }
            Ok(Credentials {
                first_name: first.into(),
                last_name: last.into(),
                password: self.input(Field::Password("Password: "))?,
            })
        }

        fn code(&self) -> Result<String, LoginError> {
            self.input(Field::Code)
        }
    }

    pub(super) fn report(outcome: Outcome) -> Result<&'static str, &'static str> {
        match outcome {
            Outcome::Confirmed { challenged: true } => {
                Ok("Login accepted after a code. Logout confirmed.")
            }
            Outcome::Confirmed { challenged: false } => {
                Ok("Login accepted without a code. Logout confirmed.")
            }
            Outcome::Unconfirmed => Err(
                "Login accepted. Logout unconfirmed. Check account status before any further attempt.",
            ),
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::terminal::{Terminal, report};
    use crate::prompt::Field;
    use std::cell::RefCell;
    use vesper_engine::supervised::{Outcome, Prompts};

    #[test]
    fn only_the_password_uses_the_hidden_field() {
        let answers =
            RefCell::new(["SIGN IN ONCE", "Test.Example", "synthetic", "012345"].into_iter());
        let terminal = Terminal {
            read: |field: Field| {
                let answer = answers.borrow_mut().next()?;
                assert_eq!(matches!(field, Field::Password(_)), answer == "synthetic");
                Some(answer.to_owned())
            },
            cancelled: || false,
        };
        assert!(terminal.confirm());
        let login = terminal.credentials().unwrap();
        assert!(
            login.first_name == "Test"
                && login.last_name == "Example"
                && login.password == "synthetic"
        );
        assert!(terminal.code().unwrap() == "012345");
        assert!(answers.borrow_mut().next().is_none());
        assert!(
            report(Outcome::Confirmed { challenged: true })
                .unwrap()
                .contains("after a code")
        );
        assert!(
            report(Outcome::Confirmed { challenged: false })
                .unwrap()
                .contains("without a code")
        );
        assert!(report(Outcome::Unconfirmed).is_err());
    }

    #[test]
    fn decline_empty_input_and_cancellation_stop_the_prompts() {
        let declined = Terminal {
            read: |_: Field| Some("yes".into()),
            cancelled: || false,
        };
        assert!(!declined.confirm());
        let empty = Terminal {
            read: |_: Field| Some(String::new()),
            cancelled: || false,
        };
        assert!(empty.credentials().is_err() && empty.code().is_err());
        let cancelled = Terminal {
            read: |_: Field| -> Option<String> { panic!("unexpected read") },
            cancelled: || true,
        };
        assert!(cancelled.credentials().is_err() && cancelled.code().is_err());
    }
}
