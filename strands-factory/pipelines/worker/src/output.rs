//! What each role must write, and checking that it did.

use pipelines_protocol::inputs::{RoleInput, Workspace};
use pipelines_protocol::roles::{
    Critique, FixReport, LensReport, Plan, PortValidation, ReviewDraft, Ruling, Verification,
};
use serde::de::DeserializeOwned;

/// A role's output file.
#[derive(Clone, Copy, Debug)]
pub struct OutputKind {
    /// The file name, such as `plan.json`.
    pub file: &'static str,
    /// The protocol schema it must match, as named by [`pipelines_protocol::schemas`].
    pub schema: &'static str,
    parse: fn(&[u8]) -> Result<(), serde_json::Error>,
}

impl OutputKind {
    /// Checks that `bytes` parse as this output.
    ///
    /// # Errors
    ///
    /// Returns the parse error, which names the field and position.
    pub fn validate(&self, bytes: &[u8]) -> Result<(), serde_json::Error> {
        (self.parse)(bytes)
    }
}

fn parses<T: DeserializeOwned>(bytes: &[u8]) -> Result<(), serde_json::Error> {
    serde_json::from_slice::<T>(bytes).map(drop)
}

macro_rules! kind {
    ($name:literal, $type:ty) => {
        OutputKind {
            file: concat!($name, ".json"),
            schema: concat!($name, ".schema.json"),
            parse: parses::<$type>,
        }
    };
}

/// What a desktop role must produce.
#[derive(Clone, Copy, Debug)]
pub struct Contract {
    /// The output file, or `None` for roles whose only output is their commit.
    pub output: Option<OutputKind>,
    /// Whether the role changes code. Only these roles' commits are pushed; any other role
    /// that moves `HEAD` fails its job.
    pub writes_code: bool,
    /// Whether the role forms a verdict on its own before it may `ask`: critics and reviewers.
    pub verdict_first: bool,
}

/// The contract of `input`'s role, or `None` for roles that don't run on the desktop.
#[must_use]
pub fn contract(input: &RoleInput) -> Option<Contract> {
    let (output, writes_code, verdict_first) = match input {
        RoleInput::Planner { .. } => (Some(kind!("plan", Plan)), false, false),
        RoleInput::PlanCritic { .. } => (Some(kind!("critique", Critique)), false, true),
        RoleInput::TestWriter { .. } | RoleInput::Implementer { .. } => (None, true, false),
        RoleInput::Fixer { .. } => (Some(kind!("fix", FixReport)), true, false),
        RoleInput::Lens { .. } => (Some(kind!("findings", LensReport)), false, true),
        RoleInput::Verifier { .. } => (Some(kind!("verdicts", Verification)), false, false),
        RoleInput::Arbiter { .. } => (Some(kind!("ruling", Ruling)), false, false),
        RoleInput::PortValidator { .. } => {
            (Some(kind!("port-validation", PortValidation)), false, false)
        }
        RoleInput::ReviewDrafter { .. } => (Some(kind!("review-draft", ReviewDraft)), false, false),
        RoleInput::Gates { .. } => return None,
    };
    Some(Contract {
        output,
        writes_code,
        verdict_first,
    })
}

/// The workspace of `input`.
#[must_use]
pub fn workspace(input: &RoleInput) -> &Workspace {
    match input {
        RoleInput::Planner { workspace, .. }
        | RoleInput::PlanCritic { workspace, .. }
        | RoleInput::TestWriter { workspace, .. }
        | RoleInput::Implementer { workspace, .. }
        | RoleInput::Fixer { workspace, .. }
        | RoleInput::Lens { workspace, .. }
        | RoleInput::Verifier { workspace, .. }
        | RoleInput::Arbiter { workspace, .. }
        | RoleInput::PortValidator { workspace, .. }
        | RoleInput::ReviewDrafter { workspace, .. }
        | RoleInput::Gates { workspace, .. } => workspace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(role: &str, extra: &serde_json::Value) -> Result<RoleInput, serde_json::Error> {
        let mut value = json!({
            "role": role,
            "workspace": {"repo": "o/r", "fork": "f/r", "branch": "b", "base": "1", "head": "2"},
        });
        if let (Some(map), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
            map.extend(extra.clone());
        }
        serde_json::from_value(value)
    }

    #[test]
    fn every_output_names_a_protocol_schema() {
        let names: Vec<_> = pipelines_protocol::schemas()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        for kind in [
            kind!("plan", Plan),
            kind!("critique", Critique),
            kind!("fix", FixReport),
            kind!("findings", LensReport),
            kind!("verdicts", Verification),
            kind!("ruling", Ruling),
            kind!("port-validation", PortValidation),
            kind!("review-draft", ReviewDraft),
        ] {
            assert!(names.contains(&kind.schema), "{}", kind.schema);
        }
    }

    #[test]
    fn roles_map_to_their_outputs_and_rules() -> Result<(), serde_json::Error> {
        let subject = json!({"subject": {"repo": "o/r", "number": 1, "pull_request": false}});
        let critic = contract(&input(
            "plan-critic",
            &json!({"subject": subject["subject"], "plan": "s3://b/p", "focus": "correctness", "check_bug": false}),
        )?);
        assert!(critic.is_some_and(|c| c.verdict_first
            && !c.writes_code
            && c.output.is_some_and(|o| o.file == "critique.json")));
        let tests = contract(&input("test-writer", &json!({"plan": "s3://b/p"}))?);
        assert!(tests.is_some_and(|c| c.writes_code && c.output.is_none() && !c.verdict_first));
        let fixer = contract(&input("fixer", &json!({"items": []}))?);
        assert!(
            fixer.is_some_and(|c| c.writes_code && c.output.is_some_and(|o| o.file == "fix.json"))
        );
        let lens = contract(&input(
            "lens",
            &json!({"lens": "reviewer", "subject": subject["subject"], "previous": []}),
        )?);
        assert!(lens.is_some_and(|c| c.verdict_first));
        assert!(contract(&input("gates", &json!({"gates": []}))?).is_none());
        Ok(())
    }

    #[test]
    fn validation_rejects_output_that_does_not_match_the_type() {
        let kind = kind!("ruling", Ruling);
        assert!(
            kind.validate(br#"{"item": "r-1", "outcome": "upheld", "reason": "still broken"}"#)
                .is_ok()
        );
        let error = kind
            .validate(br#"{"item": "r-1", "outcome": "maybe", "reason": "?"}"#)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(error.contains("unknown variant `maybe`"), "{error}");
        assert!(kind.validate(b"not json").is_err());
    }
}
