// A deadline limits one wait attempt, never the lifetime of either front.
use std::time::{Duration, Instant};

pub(super) fn wait(
    wanted: u32,
    seen: impl Fn() -> u32,
    mut pump: impl FnMut(i32) -> Result<bool, String>,
) -> Result<(), String> {
    let until = Instant::now() + Duration::from_millis(100);
    while seen() & wanted != wanted {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || !pump(left.as_nanos().div_ceil(1_000_000) as i32)? {
            return Err(format!("flip pending seen={} wanted={wanted}", seen()));
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Retry {
    failures: u32,
    next: Option<Instant>,
}

impl Retry {
    pub(super) fn ready(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    pub(super) fn fail(&mut self, now: Instant) -> u64 {
        // Retry an isolated error immediately. Bound repeated failed probes.
        let ms = match self.failures {
            0 => 0,
            n => 16 << (n - 1).min(6),
        };
        self.failures = self.failures.saturating_add(1);
        self.next = Some(now + Duration::from_millis(ms));
        ms
    }

    pub(super) fn success(&mut self) -> u32 {
        std::mem::take(self).failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn either_order_and_single_panel() {
        for (wanted, first) in [(3, 1), (3, 2), (1, 1)] {
            let bits = Cell::new(0);
            wait(
                wanted,
                || bits.get(),
                |ms| {
                    assert!((1..=100).contains(&ms));
                    bits.set(if bits.get() == 0 { first } else { 3 });
                    Ok(true)
                },
            )
            .unwrap();
            assert_eq!(bits.get(), wanted);
        }
    }

    #[test]
    fn incomplete_pair_survives_timeout_and_error() {
        for first in [1, 2] {
            let bits = Cell::new(first);
            assert!(wait(3, || bits.get(), |_| Ok(false)).is_err());
            assert!(wait(3, || bits.get(), |_| Err("fd".into())).is_err());
            wait(
                3,
                || bits.get(),
                |_| {
                    bits.set(bits.get() | (3 ^ first));
                    Ok(true)
                },
            )
            .unwrap();
        }
    }

    #[test]
    fn isolated_and_persistent_failures_recover() {
        let mut r = Retry::default();
        let t = Instant::now();
        assert_eq!(r.fail(t), 0);
        assert!(r.ready(t));
        for _ in 0..100 {
            assert!(r.fail(t) <= 1024);
        }
        assert!(!r.ready(t));
        assert!(r.ready(t + Duration::from_millis(1024)));
        assert_eq!(r.success(), 101);
        assert_eq!(r.fail(t), 0);
    }
}
