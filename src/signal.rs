//! `ctrlc` runs the handler on its own thread, so the flag is a plain [`AtomicBool`].
//! Ctrl-C never kills edda directly: the next [`Interrupt::check`] raises
//! [`ErrorCode::E_INTERRUPTED`] and edda chooses exit 130.

use std::ffi::OsStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::error::{Error, ErrorCode, Result};

/// Test-only (A24): pause before dispatching so a test can send a real SIGINT.
const TEST_BLOCK_MS: &str = "EDDA_TEST_BLOCK_MS";

const TEST_BLOCK_POLL: Duration = Duration::from_millis(5);

/// A process can have only one Ctrl-C handler, so it is installed once and shared.
static REGISTRATION: OnceLock<std::result::Result<Interrupt, String>> = OnceLock::new();

#[derive(Clone, Default)]
pub struct Interrupt(Arc<AtomicBool>);

impl Interrupt {
    pub fn install() -> Result<Self> {
        REGISTRATION
            .get_or_init(|| {
                let interrupt = Interrupt::default();
                let flag = interrupt.0.clone();
                ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))
                    .map(|()| interrupt)
                    .map_err(|err| err.to_string())
            })
            .clone()
            .map_err(|reason| {
                Error::new(
                    ErrorCode::E_ERROR,
                    format!("could not install the interrupt handler: {reason}"),
                )
            })
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn check(&self) -> Result<()> {
        if self.is_set() {
            Err(Error::new(ErrorCode::E_INTERRUPTED, "interrupted (SIGINT)"))
        } else {
            Ok(())
        }
    }

    #[cfg(test)]
    pub fn for_testing() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn trigger(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Test-only (A24): with `EDDA_TEST_BLOCK_MS` set, wait that long before dispatching,
/// aborting as soon as an interrupt arrives. Unset, it returns immediately.
pub fn block_when_requested(interrupt: &Interrupt) -> Result<()> {
    let Some(raw) = std::env::var_os(TEST_BLOCK_MS) else {
        return Ok(());
    };
    let millis = parse_block_ms(&raw).map_err(|reason| {
        Error::with_hint(
            ErrorCode::E_ERROR,
            reason,
            format!("{TEST_BLOCK_MS} is a test-only hook; unset it"),
        )
    })?;

    let deadline = Instant::now() + Duration::from_millis(millis);
    while Instant::now() < deadline {
        interrupt.check()?;
        std::thread::sleep(TEST_BLOCK_POLL);
    }
    Ok(())
}

fn parse_block_ms(raw: &OsStr) -> std::result::Result<u64, String> {
    raw.to_str()
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| {
            format!(
                "`{TEST_BLOCK_MS}={}` is not a number of milliseconds",
                raw.to_string_lossy()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_returns_interrupted_after_trigger() {
        let interrupt = Interrupt::for_testing();
        assert!(interrupt.check().is_ok(), "a fresh checkpoint is not set");

        interrupt.trigger();

        let err = interrupt
            .check()
            .expect_err("a triggered checkpoint must raise");
        assert_eq!(err.code, ErrorCode::E_INTERRUPTED);
        assert_eq!(err.code.as_i32(), 130);
    }

    #[test]
    fn interrupt_code_is_130() {
        assert_eq!(ErrorCode::E_INTERRUPTED.as_i32(), 130);
    }

    #[test]
    fn trigger_is_repeatable_and_seen_by_is_set() {
        let interrupt = Interrupt::for_testing();
        assert!(!interrupt.is_set());

        interrupt.trigger();
        interrupt.trigger();

        assert!(interrupt.is_set());
        assert!(interrupt.check().is_err());
    }

    #[test]
    fn checkpoints_do_not_share_their_flags() {
        let triggered = Interrupt::for_testing();
        let untouched = Interrupt::for_testing();

        triggered.trigger();

        assert!(untouched.check().is_ok(), "a checkpoint leaked its flag");
    }

    #[test]
    fn block_ms_hook_accepts_only_a_count() {
        assert_eq!(parse_block_ms(OsStr::new("250")).unwrap(), 250);
        assert_eq!(parse_block_ms(OsStr::new("0")).unwrap(), 0);
        for raw in ["", "abc", "-1", "1.5"] {
            assert!(
                parse_block_ms(OsStr::new(raw)).is_err(),
                "`{raw}` is not a millisecond count"
            );
        }
    }

    #[test]
    fn install_is_idempotent_and_shares_one_flag() -> Result<()> {
        let first = Interrupt::install()?;
        let second = Interrupt::install()?;

        assert!(Arc::ptr_eq(&first.0, &second.0));
        assert!(!first.is_set());
        Ok(())
    }
}
