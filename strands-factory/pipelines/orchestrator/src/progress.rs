//! Whether a loop is converging, and which angle to try when it isn't.
//!
//! A loop round makes progress when it leaves fewer open items than the round before and none
//! of them recur. An item recurs when its fingerprint matches one an earlier round answered: a
//! finding the fixer reported fixed, a gate failure it fixed, or a plan objection the planner
//! revised against. A round without progress is a stall. Each stall changes angle, in
//! [`Angle::ALL`] order; the stall after the last angle escalates to the owner.

use std::collections::BTreeSet;

use crate::packet::line;

/// How a stalled loop changes approach. The token leads the job's `angle` input, which the
/// worker reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Angle {
    /// Run the stalled role on the other model family.
    OtherModelFamily,
    /// Start a fresh agent session, given a summary of the attempts so far.
    FreshSession,
    /// Re-plan with the stuck point as input.
    Replan,
}

impl Angle {
    /// Every angle, in the order a loop tries them.
    pub(crate) const ALL: [Self; 3] = [Self::OtherModelFamily, Self::FreshSession, Self::Replan];

    /// The `angle` job input: the token, then guidance for the agent.
    pub(crate) fn input(self, attempts: &str, stuck: &str) -> String {
        let text = match self {
            Self::OtherModelFamily => {
                "other-model-family: run this round on the other model family than the stalled \
                 rounds"
                    .to_owned()
            }
            Self::FreshSession => format!(
                "fresh-session: start a new session instead of resuming; attempts so far: \
                 {attempts}"
            ),
            Self::Replan => format!("re-plan: start over from the stuck point: {stuck}"),
        };
        line(&text, 2000)
    }
}

/// What a loop does after a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// The round made progress: keep going.
    Continue,
    /// The round stalled: take this angle next.
    Change(Angle),
    /// The round stalled after every angle: bring the owner in.
    Escalate,
}

/// The progress of one loop.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    previous: Option<usize>,
    answered: BTreeSet<String>,
    tried: usize,
    history: Vec<String>,
}

impl Tracker {
    /// Observes the open items a round left, by fingerprint, and decides what comes next.
    pub(crate) fn observe(&mut self, round: &str, open: &[String]) -> Next {
        let recurring = open.iter().filter(|f| self.answered.contains(*f)).count();
        self.history.push(format!(
            "{round}: {} open, {recurring} recurring",
            open.len()
        ));
        let progress = recurring == 0 && self.previous.is_none_or(|before| open.len() < before);
        self.previous = Some(open.len());
        if progress {
            return Next::Continue;
        }
        match Angle::ALL.get(self.tried) {
            Some(&angle) => {
                self.tried += 1;
                Next::Change(angle)
            }
            None => Next::Escalate,
        }
    }

    /// Records items a round answered, so their return counts as a recurrence.
    pub(crate) fn answered(&mut self, fingerprints: impl IntoIterator<Item = String>) {
        self.answered.extend(fingerprints);
    }

    /// One line per observed round, for a fresh session and the stuck packet.
    pub(crate) fn attempts(&self) -> String {
        self.history.join("; ")
    }
}

/// A fingerprint of `parts`: 64-bit FNV-1a over the parts, separated, as 16 hex digits.
pub(crate) fn fingerprint(parts: &[&str]) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET;
    for (index, part) in parts.iter().enumerate() {
        let separator = (index > 0).then_some(0x1f_u8);
        for byte in separator.into_iter().chain(part.bytes()) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(PRIME);
        }
    }
    format!("{hash:016x}")
}

/// `text` reduced to lowercase words of letters and digits, so rewording punctuation, case or
/// spacing keeps a fingerprint.
pub(crate) fn normalize(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fps(names: &[&str]) -> Vec<String> {
        names.iter().map(|&n| n.to_owned()).collect()
    }

    #[test]
    fn fewer_open_items_is_progress_and_equal_is_a_stall() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.observe("r1", &fps(&["a", "b"])), Next::Continue);
        assert_eq!(tracker.observe("r2", &fps(&["c"])), Next::Continue);
        assert_eq!(
            tracker.observe("r3", &fps(&["d"])),
            Next::Change(Angle::OtherModelFamily)
        );
    }

    #[test]
    fn a_recurring_item_is_a_stall_even_with_fewer_items() {
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.observe("r1", &fps(&["a", "b", "c"])),
            Next::Continue
        );
        tracker.answered(fps(&["a"]));
        assert_eq!(
            tracker.observe("r2", &fps(&["a"])),
            Next::Change(Angle::OtherModelFamily)
        );
        assert_eq!(
            tracker.attempts(),
            "r1: 3 open, 0 recurring; r2: 1 open, 1 recurring"
        );
    }

    #[test]
    fn every_angle_is_tried_in_order_before_escalating() {
        let mut tracker = Tracker::default();
        let open = fps(&["a"]);
        assert_eq!(tracker.observe("r1", &open), Next::Continue);
        assert_eq!(
            tracker.observe("r2", &open),
            Next::Change(Angle::OtherModelFamily)
        );
        assert_eq!(tracker.observe("r3", &fps(&[])), Next::Continue);
        assert_eq!(
            tracker.observe("r4", &open),
            Next::Change(Angle::FreshSession)
        );
        assert_eq!(tracker.observe("r5", &open), Next::Change(Angle::Replan));
        assert_eq!(tracker.observe("r6", &open), Next::Escalate);
    }

    #[test]
    fn fingerprints_ignore_case_and_punctuation_but_not_parts() {
        let a = fingerprint(&[
            "finding",
            "src/a.py",
            &normalize("Retry drops the `timeout`!"),
        ]);
        let b = fingerprint(&["finding", "src/a.py", &normalize("retry drops the timeout")]);
        let c = fingerprint(&["finding", "src/b.py", &normalize("retry drops the timeout")]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(fingerprint(&["ab", "c"]), fingerprint(&["a", "bc"]));
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn angle_inputs_lead_with_their_token() {
        assert!(
            Angle::OtherModelFamily
                .input("", "")
                .starts_with("other-model-family:")
        );
        assert_eq!(
            Angle::FreshSession.input("r1: 2 open", ""),
            "fresh-session: start a new session instead of resuming; attempts so far: r1: 2 open"
        );
        assert_eq!(
            Angle::Replan.input("", "the retry test"),
            "re-plan: start over from the stuck point: the retry test"
        );
    }
}
