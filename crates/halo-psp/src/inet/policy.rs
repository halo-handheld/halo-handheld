//! Decisions shared by the PSP socket adapter and the host regression tests.

use crate::adhoc::Error;
use halo_net::discovery::{ScanProgress, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Association {
    Fresh,
    Reused,
    Retrying,
}

impl Association {
    pub fn progress(self, ready: bool) -> ScanProgress {
        match (self, ready) {
            (Self::Retrying, false) => ScanProgress::Reconnecting,
            (Self::Retrying, true) => ScanProgress::Retrying,
            (_, false) => ScanProgress::JoiningNetwork,
            (_, true) => ScanProgress::Searching,
        }
    }

    // Only reset an inherited connection before the first room list. A port
    // refusal is evidence of a reachable machine, not a stalled Wi-Fi link.
    pub fn recover(&mut self, stage: Stage, ready: bool, error: Error) -> bool {
        if *self != Self::Reused || stage != Stage::Scanning || !ready {
            return false;
        }
        if matches!(
            error,
            Error::Timeout | Error::LinkLost | Error::Sdk("UDP send" | "UDP receive", 114..=118)
        ) {
            *self = Self::Retrying;
            return true;
        }
        false
    }
}

pub fn switch_profile(active: i32, selected: i32, explicit: bool) -> bool {
    explicit && active != selected
}

pub fn would_block(errno: i32) -> bool {
    // Some bridges expose BSD EWOULDBLOCK or a wrapped SCE errno.
    matches!(errno as u32, 0 | 11 | 35 | 0x8001000b)
}

pub fn retry_discovery(errno: i32, elapsed: u32, retries: u8) -> bool {
    // A connected UDP socket can surface an earlier ICMP or ARP settle error
    // (`EHOSTDOWN` = 117 on PSP BSD `arpresolve()`) on the next send/receive.
    // Allow a few fresh probes while Wi-Fi and ARP settle.
    elapsed < 3000 && retries < 4 && matches!(errno, 4 | 105 | 111 | 114 | 115 | 116 | 117 | 118)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inet_warm_recovery_runs_once_after_ordinary_retries() {
        for reason in [
            Error::Timeout,
            Error::LinkLost,
            Error::Sdk("UDP send", 117),
            Error::Sdk("UDP receive", 118),
        ] {
            let mut link = Association::Reused;
            assert_eq!(link.progress(true), ScanProgress::Searching);
            assert!(link.recover(Stage::Scanning, true, reason));
            assert_eq!(link.progress(false), ScanProgress::Reconnecting);
            assert_eq!(link.progress(true), ScanProgress::Retrying);
            assert!(!link.recover(Stage::Scanning, true, Error::Timeout));
        }
    }

    #[test]
    fn inet_preserves_live_rooms_and_does_not_reset_for_refused_ports() {
        let mut link = Association::Reused;
        for stage in [Stage::Rooms, Stage::Connecting, Stage::Connected] {
            assert!(!link.recover(stage, true, Error::Timeout));
        }
        for err in [
            Error::WlanOff,
            Error::Sdk("UDP receive", 111),
            Error::Sdk("UDP send", 9),
        ] {
            assert!(!link.recover(Stage::Scanning, true, err));
        }
        assert!(!link.recover(Stage::Scanning, false, Error::Timeout));
        assert_eq!(link, Association::Reused);
        let mut fresh = Association::Fresh;
        assert!(!fresh.recover(Stage::Scanning, true, Error::Timeout));
        assert_eq!(fresh.progress(false), ScanProgress::JoiningNetwork);
    }

    #[test]
    fn inet_reuses_auto_or_same_profile_only() {
        assert!(!switch_profile(3, 1, false));
        assert!(!switch_profile(3, 3, true));
        assert!(switch_profile(3, 1, true));
        assert!(switch_profile(0, 2, true));
    }

    #[test]
    fn inet_probe_retries_are_bounded_and_exclude_invalid_sockets() {
        for code in [0, 11, 35, 0x8001000bu32 as i32] {
            assert!(would_block(code));
        }
        for code in [4, 105, 111, 114, 115, 116, 117, 118] {
            assert!(!would_block(code));
            assert!(retry_discovery(code, 100, 0));
            assert!(!retry_discovery(code, 100, 4));
            assert!(!retry_discovery(code, 3000, 0));
        }
        for code in [9, 22, 121, 128] {
            assert!(!would_block(code));
            assert!(!retry_discovery(code, 0, 0));
        }
    }
}
