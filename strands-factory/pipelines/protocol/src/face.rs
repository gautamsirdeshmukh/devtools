//! The face of a packet: what the owner reads before opening anything, under hard limits.
//!
//! A design question is one screen: a topic, the question as one sentence, two to four short
//! options with the recommended one marked, and one line on why. Every field has a hard length
//! limit, and none may carry a file path or code. A field over its limit goes back to the agent
//! that wrote it once, to shorten ([`Face::violations`]); whatever is still over is cut cleanly
//! with an ellipsis ([`Face::fitted`]), and the full text stays in the item's detail.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The longest packet headline.
pub const HEADLINE: usize = 80;
/// The longest question.
pub const QUESTION: usize = 140;
/// The longest option.
pub const OPTION: usize = 30;
/// The longest "why" line.
pub const WHY: usize = 140;
/// The longest topic.
pub const TOPIC: usize = 30;
/// The fewest options a question offers.
pub const MIN_OPTIONS: usize = 2;
/// The most options a question offers.
pub const MAX_OPTIONS: usize = 4;

/// A design question as the owner answers it, on one screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Face {
    /// What the question is about, in a few plain words: at most 30 characters, such as
    /// "MCP progress".
    pub topic: String,
    /// The question as one plain sentence: at most 140 characters, no file paths or code.
    pub question: String,
    /// Two to four answers, each at most 30 characters. Exactly one is recommended.
    pub options: Vec<FaceOption>,
    /// Why the recommended answer, as one plain line: at most 140 characters.
    pub why: String,
}

/// One answer to a design question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FaceOption {
    /// The answer, at most 30 characters.
    pub label: String,
    /// Whether this is the recommended answer.
    #[serde(default)]
    pub recommended: bool,
}

/// One way a face doesn't fit its limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Violation {
    /// The field: `topic`, `question`, `why`, `options`, or `options[<n>]`.
    pub field: String,
    /// What is wrong, in a few words, such as "141 characters; at most 140".
    pub problem: String,
}

impl Face {
    /// Every way this face breaks the limits; empty when it fits.
    #[must_use]
    pub fn violations(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        let mut check = |field: String, text: &str, max: usize| {
            for problem in problems(text, max) {
                out.push(Violation {
                    field: field.clone(),
                    problem,
                });
            }
        };
        check("topic".into(), &self.topic, TOPIC);
        check("question".into(), &self.question, QUESTION);
        check("why".into(), &self.why, WHY);
        for (n, option) in self.options.iter().enumerate() {
            check(format!("options[{n}]"), &option.label, OPTION);
        }
        let mut whole = Vec::new();
        if sentences(&self.question) > 1 {
            whole.push(Violation {
                field: "question".into(),
                problem: "more than one sentence".into(),
            });
        }
        if !(MIN_OPTIONS..=MAX_OPTIONS).contains(&self.options.len()) {
            whole.push(Violation {
                field: "options".into(),
                problem: format!(
                    "{} options; offer {MIN_OPTIONS} to {MAX_OPTIONS}",
                    self.options.len()
                ),
            });
        }
        if self.options.iter().filter(|o| o.recommended).count() != 1 {
            whole.push(Violation {
                field: "options".into(),
                problem: "mark exactly one option recommended".into(),
            });
        }
        out.extend(whole);
        out
    }

    /// This face cut to its limits: each field on one line without paths or code, cut cleanly
    /// with an ellipsis; the question to its first sentence; at most [`MAX_OPTIONS`] options,
    /// the recommended one kept; exactly one option recommended (the first, when none was).
    #[must_use]
    pub fn fitted(&self) -> Self {
        let mut options: Vec<FaceOption> = self
            .options
            .iter()
            .map(|o| FaceOption {
                label: fit(&o.label, OPTION),
                recommended: o.recommended,
            })
            .collect();
        let first = options.iter().position(|o| o.recommended).unwrap_or(0);
        for (n, option) in options.iter_mut().enumerate() {
            option.recommended = n == first;
        }
        if options.len() > MAX_OPTIONS {
            let keep = options.remove(first);
            options.truncate(MAX_OPTIONS - 1);
            options.insert(first.min(MAX_OPTIONS - 1), keep);
        }
        Self {
            topic: fit(&self.topic, TOPIC),
            question: fit(first_sentence(&self.question), QUESTION),
            options,
            why: fit(&self.why, WHY),
        }
    }

    /// The recommended option's label.
    #[must_use]
    pub fn recommended(&self) -> Option<&str> {
        self.options
            .iter()
            .find(|o| o.recommended)
            .map(|o| o.label.as_str())
    }
}

/// What is wrong with `text` as a face field of at most `max` characters.
fn problems(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let text = text.trim();
    if text.is_empty() {
        out.push("empty".into());
    }
    let count = text.chars().count();
    if count > max {
        out.push(format!("{count} characters; at most {max}"));
    }
    if text.contains('\n') {
        out.push("more than one line".into());
    }
    if let Some(what) = jargon(text) {
        out.push(format!("contains {what}"));
    }
    out
}

/// `text` on one line of at most `max` characters, without file paths or code, cut at a word
/// boundary with an ellipsis.
#[must_use]
pub fn fit(text: &str, max: usize) -> String {
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|word| !is_path(word))
        .collect();
    let joined = words.join(" ").replace('`', "");
    if joined.chars().count() <= max {
        return joined;
    }
    let room = max.saturating_sub(1);
    let cut: String = joined.chars().take(room).collect();
    // Prefer a word boundary, unless it throws away more than half the room.
    let cut = match cut.rfind(' ') {
        Some(at) if cut[..at].chars().count() * 2 >= room => cut[..at].to_owned(),
        _ => cut,
    };
    let cut = cut.trim_end_matches(|c: char| c.is_whitespace() || ",;:-–—(".contains(c));
    format!("{cut}…")
}

/// How many sentences `text` has: a `.`, `?` or `!` followed by a space and a capital letter
/// starts another.
fn sentences(text: &str) -> usize {
    1 + sentence_breaks(text).len()
}

fn sentence_breaks(text: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = text.trim().char_indices().collect();
    let mut breaks = Vec::new();
    for w in chars.windows(3) {
        let [(at, end), (_, space), (_, next)] = w else {
            continue;
        };
        if ".?!".contains(*end) && space.is_whitespace() && next.is_uppercase() {
            breaks.push(at + end.len_utf8());
        }
    }
    breaks
}

/// The first sentence of `text`.
fn first_sentence(text: &str) -> &str {
    let text = text.trim();
    sentence_breaks(text)
        .first()
        .map_or(text, |&at| text[..at].trim())
}

/// What makes `text` unfit for the face: a file path or code. `None` when it is plain.
#[must_use]
pub fn jargon(text: &str) -> Option<&'static str> {
    if text.contains('`') || text.contains("::") || text.contains("()") || text.contains("=>") {
        return Some("code");
    }
    for word in text.split_whitespace() {
        if is_path(word) {
            return Some("a file path");
        }
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
        if is_identifier(word) {
            return Some("code");
        }
    }
    None
}

const EXTENSIONS: [&str; 16] = [
    "py", "rs", "ts", "tsx", "js", "jsx", "mjs", "json", "toml", "yaml", "yml", "md", "sh", "go",
    "java", "lock",
];

/// Whether `word` looks like a file path: a slash between path segments, or a file name with a
/// source extension (optionally with a line number).
fn is_path(word: &str) -> bool {
    let word = word.trim_matches(|c: char| "()[]{}<>,;\"'".contains(c));
    let word = word.trim_end_matches(['.', '?', '!', ':']);
    if word.starts_with("http://") || word.starts_with("https://") {
        return false;
    }
    let file = word.split(':').next().unwrap_or(word);
    let named = file.rsplit_once('.').is_some_and(|(stem, ext)| {
        // "Node.js" and its kin are names, not files.
        let product = ext == "js"
            && stem.chars().next().is_some_and(char::is_uppercase)
            && stem.chars().all(char::is_alphanumeric);
        !stem.is_empty() && !product && EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    });
    let segments: Vec<&str> = word.split('/').collect();
    let pathy = segments.len() >= 3 && segments.iter().all(|s| !s.is_empty())
        || segments.len() == 2 && named;
    named || pathy
}

/// Whether `word` is a code identifier: `snake_case`, or a dotted name such as `a.b`.
fn is_identifier(word: &str) -> bool {
    let snake = word.contains('_')
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && word.chars().any(|c| c.is_ascii_alphabetic());
    // Not "e.g", "U.S" or a product name such as "Node.js".
    let parts: Vec<&str> = word.split('.').collect();
    let dotted = parts.len() >= 2
        && parts.iter().all(|part| {
            part.len() >= 2
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && part.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        })
        && !parts
            .last()
            .is_some_and(|last| ["js", "io", "ai", "net", "com", "org", "dev"].contains(last));
    snake || dotted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(question: &str, options: &[(&str, bool)]) -> Face {
        Face {
            topic: "MCP progress".into(),
            question: question.into(),
            options: options
                .iter()
                .map(|(label, recommended)| FaceOption {
                    label: (*label).into(),
                    recommended: *recommended,
                })
                .collect(),
            why: "It follows the calling agent's own stream.".into(),
        }
    }

    #[test]
    fn a_short_plain_face_fits() {
        let ok = face(
            "Which route carries MCP progress to the right tool call?",
            &[("SDK progress events", true), ("Per-call callback", false)],
        );
        assert_eq!(ok.violations(), []);
        assert_eq!(ok.fitted(), ok);
        assert_eq!(ok.recommended(), Some("SDK progress events"));
    }

    #[test]
    fn every_limit_is_enforced() {
        let long = face(
            &format!("{}?", "word ".repeat(40)),
            &[(&"x".repeat(31), false), ("b", false)],
        );
        let fields: Vec<(String, String)> = long
            .violations()
            .into_iter()
            .map(|v| (v.field, v.problem))
            .collect();
        assert!(fields.contains(&("question".into(), "201 characters; at most 140".into())));
        assert!(fields.contains(&("options[0]".into(), "31 characters; at most 30".into())));
        assert!(fields.contains(&(
            "options".into(),
            "mark exactly one option recommended".into()
        )));
        let one = face("Which one? Pick it.", &[("a", true)]);
        let problems: Vec<String> = one.violations().into_iter().map(|v| v.problem).collect();
        assert!(problems.contains(&"more than one sentence".into()));
        assert!(problems.contains(&"1 options; offer 2 to 4".into()));
    }

    #[test]
    fn paths_and_code_are_not_plain() {
        assert_eq!(
            jargon("Edit src/strands/agent.py first"),
            Some("a file path")
        );
        assert_eq!(jargon("See _agent_delegation.py:230"), Some("a file path"));
        assert_eq!(jargon("Two keywords on load_servers"), Some("code"));
        assert_eq!(jargon("Use Interrupt.source_interrupt_id"), Some("code"));
        assert_eq!(jargon("Call `run()`"), Some("code"));
        assert_eq!(
            jargon("Keep the TypeScript and Python SDKs in step, e.g. now."),
            None
        );
        assert_eq!(jargon("Browser OAuth for MCP servers"), None);
        assert_eq!(jargon("Run it on Node.js, i.e. the CLI"), None);
        assert_eq!(jargon("See https://example.com/a/b/c"), None);
    }

    #[test]
    fn fitting_cuts_cleanly_and_keeps_one_recommendation() {
        assert_eq!(fit("a  b\n c", 10), "a b c");
        assert_eq!(
            fit("Two keyword-only parameters, mirroring", 30),
            "Two keyword-only parameters…"
        );
        assert_eq!(fit("Edit src/a/b.py now", 30), "Edit now");
        assert_eq!(fit(&"x".repeat(40), 30).chars().count(), 30);
        let many = face(
            "Which one is it? Answer in a word.",
            &[
                ("a", false),
                ("b", false),
                ("c", false),
                ("d", false),
                ("e", true),
            ],
        );
        let fitted = many.fitted();
        assert_eq!(fitted.question, "Which one is it?");
        assert_eq!(fitted.options.len(), MAX_OPTIONS);
        assert_eq!(fitted.recommended(), Some("e"));
        let none = face("Which?", &[("a", false), ("b", false)]).fitted();
        assert_eq!(none.recommended(), Some("a"));
        assert!(fitted.violations().iter().all(|v| v.field != "options"));
    }
}
