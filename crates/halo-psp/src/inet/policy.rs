//! Decisions shared by the PSP socket adapter and the host regression tests.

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
