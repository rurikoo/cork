use std::time::{Duration, Instant};

use super::xkb_fallback::is_modifier_scancode;

const MAX_REPEATS_PER_TICK: usize = 64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum KeyRepeatState {
    #[default]
    Idle,
    WaitingDelay {
        scancode: u32,
        next_fire: Instant,
    },
    Repeating {
        scancode: u32,
        next_fire: Instant,
        interval: Duration,
    },
}

impl KeyRepeatState {
    pub(crate) fn on_key_press(&mut self, scancode: u32, now: Instant, rate: i32, delay_ms: i32) {
        if rate <= 0 || is_modifier_scancode(scancode) {
            return;
        }
        let delay = Duration::from_millis(u64::from(delay_ms.max(0).unsigned_abs()));
        *self = Self::WaitingDelay {
            scancode,
            next_fire: now + delay,
        };
    }

    pub(crate) fn on_key_release(&mut self, scancode: u32) {
        match *self {
            Self::WaitingDelay { scancode: sc, .. } | Self::Repeating { scancode: sc, .. }
                if sc == scancode =>
            {
                *self = Self::Idle;
            }
            _ => {}
        }
    }

    pub(crate) fn stop(&mut self) {
        *self = Self::Idle;
    }

    pub(crate) fn next_timeout(self, now: Instant) -> Option<Duration> {
        match self {
            Self::Idle => None,
            Self::WaitingDelay { next_fire, .. } | Self::Repeating { next_fire, .. } => {
                Some(next_fire.saturating_duration_since(now))
            }
        }
    }

    pub(crate) fn tick(&mut self, now: Instant, rate: i32) -> Vec<u32> {
        if rate <= 0 {
            *self = Self::Idle;
            return Vec::new();
        }
        let interval = Duration::from_nanos(1_000_000_000 / u64::from(rate.unsigned_abs()));
        let mut fired = Vec::new();
        for _ in 0..MAX_REPEATS_PER_TICK {
            match *self {
                Self::Idle => break,
                Self::WaitingDelay {
                    scancode,
                    next_fire,
                } => {
                    if now < next_fire {
                        break;
                    }
                    fired.push(scancode);
                    *self = Self::Repeating {
                        scancode,
                        next_fire: next_fire + interval,
                        interval,
                    };
                }
                Self::Repeating {
                    scancode,
                    next_fire,
                    interval: cur_interval,
                } => {
                    if now < next_fire {
                        break;
                    }
                    fired.push(scancode);
                    *self = Self::Repeating {
                        scancode,
                        next_fire: next_fire + cur_interval,
                        interval: cur_interval,
                    };
                }
            }
        }
        if let Self::Repeating { next_fire, .. } = self
            && *next_fire <= now
        {
            *next_fire = now + interval;
        }
        fired
    }
}
