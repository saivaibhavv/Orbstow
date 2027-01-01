//! How long the work in the background leaves the service alone after a refusal. What the user
//! does is always tried at once, and when that works the rest is over as well.

use std::sync::Mutex;

use rand::Rng;

use super::{Access, DAY_MS};
use crate::util::now_ms;

const LONGEST_MS: i64 = 60 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The free requests of the day are used up. They come back at midnight UTC.
    Day,
    /// The service names a time.
    Seconds(u64),
    /// It is away, or does not know the key.
    Unknown,
}

#[derive(Default)]
struct State {
    until_ms: i64,
    tries: u32,
    /// Another service, or the same with a new key, starts afresh.
    of: Option<(String, String)>,
    why: Option<String>,
}

#[derive(Default)]
pub(super) struct Rest(Mutex<State>);

impl Rest {
    fn of(a: &Access) -> Option<(String, String)> {
        Some((a.url.clone(), a.key.clone()))
    }

    pub(super) fn works(&self) {
        *self.0.lock().unwrap() = State::default();
    }

    pub(super) fn refused(&self, a: &Access, r: Refusal, why: &str) {
        let now = now_ms();
        let mut s = self.0.lock().unwrap();
        // Requests that ran side by side fail together and count once.
        if s.of == Self::of(a) && now < s.until_ms && r == Refusal::Unknown {
            return;
        }
        if s.of != Self::of(a) {
            *s = State::default();
        }
        let wait = wait_ms(r, s.tries, now, rand::rng().random_range(0.0..1.0));
        *s = State {
            until_ms: now + wait,
            tries: s.tries + 1,
            of: Self::of(a),
            why: Some(why.into()),
        };
    }

    pub(super) fn is_on(&self, a: &Access) -> bool {
        let s = self.0.lock().unwrap();
        now_ms() < s.until_ms && s.of == Self::of(a)
    }

    /// For the window, when it is more than a hiccup.
    pub(super) fn why(&self, a: &Access) -> Option<String> {
        let s = self.0.lock().unwrap();
        let counts = s.of == Self::of(a) && (s.tries > 2 || s.until_ms - now_ms() > 5 * 60_000);
        s.why.clone().filter(|_| counts)
    }
}

/// When Cloudflare counts anew, on the clock of this PC.
pub(super) fn new_day() -> String {
    let next = now_ms() / DAY_MS * DAY_MS + DAY_MS;
    let at = chrono::DateTime::from_timestamp_millis(next).unwrap_or_default();
    at.with_timezone(&chrono::Local).format("%H:%M").to_string()
}

/// `chance` from 0 to 1 spreads the PCs of a user, so they do not all come back in the same second.
fn wait_ms(r: Refusal, tries: u32, now: i64, chance: f64) -> i64 {
    let (least, spread) = match r {
        Refusal::Day => (DAY_MS - now.rem_euclid(DAY_MS), 5 * 60_000),
        Refusal::Seconds(s) => (s as i64 * 1_000, 2_000),
        Refusal::Unknown => {
            let all = (30_000i64 << tries.min(8)).min(LONGEST_MS);
            (all / 2, all / 2)
        }
    };
    least + (spread as f64 * chance) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_and_a_used_up_day_ends_at_midnight_utc() {
        let noon = 20_000 * DAY_MS + DAY_MS / 2;
        assert_eq!(wait_ms(Refusal::Day, 0, noon, 0.0), DAY_MS / 2);
        assert_eq!(wait_ms(Refusal::Seconds(7), 3, noon, 0.0), 7_000);
        let w = |tries| wait_ms(Refusal::Unknown, tries, noon, 1.0);
        assert_eq!([w(0), w(1), w(2), w(20)], [30_000, 60_000, 120_000, LONGEST_MS]);
        assert_eq!(wait_ms(Refusal::Unknown, 1, noon, 0.0), 30_000);
    }

    #[test]
    fn a_new_key_or_an_answer_ends_the_rest() {
        let a = |key: &str| Access {
            url: "https://x".into(),
            key: key.into(),
        };
        let r = Rest::default();
        r.refused(&a("1"), Refusal::Day, "used up");
        assert!(r.is_on(&a("1")) && !r.is_on(&a("2")));
        assert_eq!(r.why(&a("1")).as_deref(), Some("used up"));
        r.works();
        assert!(!r.is_on(&a("1")) && r.why(&a("1")).is_none());
    }
}
