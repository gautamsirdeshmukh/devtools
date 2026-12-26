//! Walking a role's fallback chain.
//!
//! A model that is denied, not found or unavailable moves to the next hop at once. A throttled
//! hop is retried with exponential backoff up to [`Throttle::retries`] times, then the next hop
//! is tried. All throttle waiting in one job, across the whole chain, is capped at
//! [`Throttle::budget`]; once it is spent, the chain jumps straight to its last hop, and a
//! throttled last hop ends the walk.

use std::time::Duration;

/// The throttle policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Throttle {
    /// Retries of one hop before moving on.
    pub retries: u32,
    /// The first backoff; each retry of the same hop doubles it.
    pub backoff: Duration,
    /// The most a job waits on throttling, in total.
    pub budget: Duration,
}

impl Default for Throttle {
    fn default() -> Self {
        Self {
            retries: 3,
            backoff: Duration::from_secs(30),
            budget: Duration::from_secs(600),
        }
    }
}

/// Where a job is in its chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    hops: usize,
    hop: usize,
    retries: u32,
    waited: Duration,
    policy: Throttle,
}

impl Chain {
    /// The start of a chain of `hops` hops.
    #[must_use]
    pub fn new(hops: usize, policy: Throttle) -> Self {
        Self {
            hops,
            hop: 0,
            retries: 0,
            waited: Duration::ZERO,
            policy,
        }
    }

    /// The hop to run.
    #[must_use]
    pub fn hop(&self) -> usize {
        self.hop
    }

    /// The throttle time spent so far.
    #[must_use]
    pub fn waited(&self) -> Duration {
        self.waited
    }

    /// The current hop can't run: moves to the next one. `false` when there is none.
    pub fn unavailable(&mut self) -> bool {
        self.retries = 0;
        self.hop += 1;
        self.hop < self.hops
    }

    /// The current hop was throttled: returns how long to wait before running [`Chain::hop`]
    /// again (which may now be a later hop), or `None` when the walk is over.
    pub fn throttled(&mut self) -> Option<Duration> {
        let last = self.hops.saturating_sub(1);
        let remaining = self.policy.budget.saturating_sub(self.waited);
        if remaining.is_zero() || self.retries >= self.policy.retries {
            if self.hop >= last {
                return None;
            }
            self.hop = if remaining.is_zero() {
                last
            } else {
                self.hop + 1
            };
            self.retries = 0;
            return Some(Duration::ZERO);
        }
        let wait = self
            .policy
            .backoff
            .saturating_mul(1 << self.retries.min(16))
            .min(remaining);
        self.retries += 1;
        self.waited += wait;
        Some(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn policy() -> Throttle {
        Throttle {
            retries: 3,
            backoff: 10 * SECOND,
            budget: 600 * SECOND,
        }
    }

    #[test]
    fn the_default_policy_is_three_retries_within_ten_minutes() {
        let policy = Throttle::default();
        assert_eq!(policy.retries, 3);
        assert_eq!(policy.budget, 600 * SECOND);
    }

    #[test]
    fn unavailable_hops_move_on_immediately_until_none_are_left() {
        let mut chain = Chain::new(3, policy());
        assert!(chain.unavailable());
        assert_eq!(chain.hop(), 1);
        assert!(chain.unavailable());
        assert_eq!(chain.hop(), 2);
        assert!(!chain.unavailable());
        assert_eq!(chain.waited(), Duration::ZERO);
    }

    #[test]
    fn a_throttled_hop_backs_off_three_times_then_moves_on() {
        let mut chain = Chain::new(2, policy());
        assert_eq!(chain.throttled(), Some(10 * SECOND));
        assert_eq!(chain.throttled(), Some(20 * SECOND));
        assert_eq!(chain.throttled(), Some(40 * SECOND));
        assert_eq!(chain.hop(), 0);
        assert_eq!(chain.throttled(), Some(Duration::ZERO));
        assert_eq!(chain.hop(), 1);
        assert_eq!(
            chain.throttled(),
            Some(10 * SECOND),
            "a new hop gets its own retries"
        );
        assert_eq!(chain.waited(), 80 * SECOND);
    }

    #[test]
    fn a_spent_budget_jumps_to_the_last_hop_and_then_ends_the_walk() {
        let mut chain = Chain::new(
            5,
            Throttle {
                budget: 25 * SECOND,
                ..policy()
            },
        );
        assert_eq!(chain.throttled(), Some(10 * SECOND));
        assert_eq!(
            chain.throttled(),
            Some(15 * SECOND),
            "capped at what is left"
        );
        assert_eq!(chain.throttled(), Some(Duration::ZERO));
        assert_eq!(chain.hop(), 4, "straight to the last hop");
        assert_eq!(chain.throttled(), None);
        assert_eq!(chain.waited(), 25 * SECOND);
    }

    #[test]
    fn the_budget_is_shared_across_hops() {
        let mut chain = Chain::new(
            3,
            Throttle {
                budget: 100 * SECOND,
                ..policy()
            },
        );
        for _ in 0..3 {
            chain.throttled();
        }
        assert_eq!(chain.throttled(), Some(Duration::ZERO));
        assert_eq!(chain.hop(), 1);
        assert_eq!(chain.throttled(), Some(10 * SECOND));
        assert_eq!(
            chain.throttled(),
            Some(20 * SECOND),
            "70 s spent, 30 s left"
        );
        assert_eq!(chain.waited(), 100 * SECOND);
        assert_eq!(chain.throttled(), Some(Duration::ZERO));
        assert_eq!(chain.hop(), 2);
    }

    #[test]
    fn a_throttled_last_hop_ends_after_its_retries() {
        let mut chain = Chain::new(1, policy());
        for _ in 0..3 {
            assert!(chain.throttled().is_some_and(|w| !w.is_zero()));
        }
        assert_eq!(chain.throttled(), None);
    }
}
