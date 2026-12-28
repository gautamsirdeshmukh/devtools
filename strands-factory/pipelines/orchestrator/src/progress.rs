//! Whether a loop is converging, and which angle to try when it isn't.
//!
//! A loop round makes progress when it leaves fewer open items than the round before and none
//! of them recur. An item recurs when its fingerprint matches one an earlier round answered: a
//! finding the fixer reported fixed, a gate failure it fixed, or a plan objection the planner
//! revised against. A round without progress is a stall. Each stall changes angle, in
//! [`Shift::ALL`] order; the stall after the last angle escalates to the owner.

use std::collections::BTreeSet;

use pipelines_protocol::inputs::Angle;

use crate::packet::line;

/// How a stalled loop changes approach, in the order a loop tries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shift {
    /// Run the stalled role on the other model family.
    OtherModelFamily,
    /// Start a fresh agent session, given a summary of the attempts so far.
    FreshSession,
    /// Re-plan with the stuck point as input.
    Replan,
}

impl Shift {
    /// Every shift, in the order a loop tries them.
    pub(crate) const ALL: [Self; 3] = [Self::OtherModelFamily, Self::FreshSession, Self::Replan];

    /// The angle a job receives for this shift.
    pub(crate) fn angle(self, attempts: &str, stuck: &str) -> Angle {
        let stuck = line(stuck, 2000);
        match self {
            Self::OtherModelFamily => Angle::OtherModelFamily { stuck },
            Self::FreshSession => Angle::FreshSession {
                attempts: line(attempts, 2000),
                stuck,
            },
            Self::Replan => Angle::Replan { stuck },
        }
    }
}

/// `angle` in words, for notes that carry it to a planner without a plan to revise.
pub(crate) fn describe(angle: &Angle) -> String {
    match angle {
        Angle::OtherModelFamily { stuck } => format!("Stalled on: {stuck}"),
        Angle::FreshSession { attempts, stuck } => {
            format!("Stalled on: {stuck}. Attempts so far: {attempts}")
        }
        Angle::Replan { stuck } => format!("Re-plan from the stuck point: {stuck}"),
    }
}

/// What a loop does after a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// The round made progress: keep going.
    Continue,
    /// The round stalled: take this shift next.
    Change(Shift),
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
        match Shift::ALL.get(self.tried) {
            Some(&shift) => {
                self.tried += 1;
                Next::Change(shift)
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
            Next::Change(Shift::OtherModelFamily)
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
            Next::Change(Shift::OtherModelFamily)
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
            Next::Change(Shift::OtherModelFamily)
        );
        assert_eq!(tracker.observe("r3", &fps(&[])), Next::Continue);
        assert_eq!(
            tracker.observe("r4", &open),
            Next::Change(Shift::FreshSession)
        );
        assert_eq!(tracker.observe("r5", &open), Next::Change(Shift::Replan));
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
    fn shifts_carry_the_stuck_point_and_the_attempts_as_typed_angles() {
        assert_eq!(
            Shift::OtherModelFamily.angle("r1: 2 open", "the retry test"),
            Angle::OtherModelFamily {
                stuck: "the retry test".into()
            }
        );
        assert_eq!(
            Shift::FreshSession.angle("r1: 2 open", "the retry test"),
            Angle::FreshSession {
                attempts: "r1: 2 open".into(),
                stuck: "the retry test".into()
            }
        );
        assert_eq!(
            Shift::Replan.angle("", "a\n b"),
            Angle::Replan {
                stuck: "a b".into()
            }
        );
    }
}
