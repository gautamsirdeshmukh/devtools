//! What each role must write, and checking that it did.

use pipelines_protocol::inputs::RoleInput;
use pipelines_protocol::roles::{
    Critique, FixReport, ImplementationReport, LensReport, PlanSet, PortValidation, ReviewDraft,
    Ruling, ShortFaces, Verification,
};
use serde::de::DeserializeOwned;

/// A role's output file, as its role input names it.
#[derive(Clone, Debug)]
pub struct OutputKind {
    /// The file name, such as `plan.json` ([`RoleInput::output`]).
    pub file: &'static str,
    /// The protocol schema it must match ([`RoleInput::schema`]).
    pub schema: String,
    parse: fn(&[u8]) -> Result<(), serde_json::Error>,
    derive: Option<fn(&[u8]) -> Derived>,
}

/// Further artifacts an output implies, each `(file name, bytes)`.
type Derived = Result<Vec<(String, Vec<u8>)>, serde_json::Error>;

impl OutputKind {
    /// Checks that `bytes` parse as this output.
    ///
    /// # Errors
    ///
    /// Returns the parse error, which names the field and position.
    pub fn validate(&self, bytes: &[u8]) -> Result<(), serde_json::Error> {
        (self.parse)(bytes)
    }

    /// The further artifacts a valid output implies, each `(file name, bytes)`: for a plan set,
    /// each unit's plan as `plan-<unit>.json`, which every later step of that unit reads.
    ///
    /// # Errors
    ///
    /// Returns the parse error of an output [`Self::validate`] would reject.
    pub fn derived(&self, bytes: &[u8]) -> Derived {
        self.derive
            .map_or_else(|| Ok(Vec::new()), |derive| derive(bytes))
    }
}

fn parses<T: DeserializeOwned>(bytes: &[u8]) -> Result<(), serde_json::Error> {
    serde_json::from_slice::<T>(bytes).map(drop)
}

/// A plan set must also pass its structural check: ids, dependencies, coverage, overlap.
fn parses_plan_set(bytes: &[u8]) -> Result<(), serde_json::Error> {
    let set: PlanSet = serde_json::from_slice(bytes)?;
    set.check()
        .map_err(<serde_json::Error as serde::de::Error>::custom)
}

fn unit_plans(bytes: &[u8]) -> Derived {
    let set: PlanSet = serde_json::from_slice(bytes)?;
    set.units
        .iter()
        .map(|unit| {
            Ok((
                PlanSet::unit_file(&unit.id),
                serde_json::to_vec_pretty(&unit.plan)?,
            ))
        })
        .collect()
}

/// What a desktop role must produce.
#[derive(Clone, Debug)]
pub struct Contract {
    /// The output file.
    pub output: OutputKind,
    /// Whether the role changes code. Only these roles' commits are pushed; any other role
    /// that moves `HEAD` fails its job.
    pub writes_code: bool,
    /// Whether the role forms a verdict on its own before it may `ask`: critics and reviewers.
    pub verdict_first: bool,
}

/// The contract of `input`'s role, or `None` for roles that don't run on the desktop: intake,
/// the gates and publishing.
#[must_use]
pub fn contract(input: &RoleInput) -> Option<Contract> {
    let (parse, writes_code, verdict_first): (fn(&[u8]) -> _, bool, bool) = match input {
        RoleInput::Planner { .. } => (parses_plan_set, false, false),
        RoleInput::PlanCritic { .. } => (parses::<Critique>, false, true),
        RoleInput::TestWriter { .. } | RoleInput::Implementer { .. } => {
            (parses::<ImplementationReport>, true, false)
        }
        RoleInput::Fixer { .. } => (parses::<FixReport>, true, false),
        RoleInput::Lens { .. } => (parses::<LensReport>, false, true),
        RoleInput::Verifier { .. } => (parses::<Verification>, false, false),
        RoleInput::Arbiter { .. } => (parses::<Ruling>, false, false),
        RoleInput::PortValidator { .. } => (parses::<PortValidation>, false, false),
        RoleInput::ReviewDrafter { .. } => (parses::<ReviewDraft>, false, false),
        RoleInput::Shorten { .. } => (parses::<ShortFaces>, false, false),
        RoleInput::Intake { .. } | RoleInput::Gates { .. } | RoleInput::Publish { .. } => {
            return None;
        }
    };
    let derive =
        matches!(input, RoleInput::Planner { .. }).then_some(unit_plans as fn(&[u8]) -> Derived);
    Some(Contract {
        output: OutputKind {
            file: input.output()?,
            schema: input.schema()?,
            parse,
            derive,
        },
        writes_code,
        verdict_first,
    })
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
    fn roles_map_to_their_outputs_and_rules() -> Result<(), serde_json::Error> {
        let names: Vec<_> = pipelines_protocol::schemas()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        let subject = json!({"subject": {"repo": "o/r", "number": 1, "pull_request": false}});
        let critic = contract(&input(
            "plan-critic",
            &json!({"subject": subject["subject"], "plan": "s3://b/p", "focus": "correctness", "check_bug": false}),
        )?)
        .ok_or_else(|| serde_json::Error::io(std::io::Error::other("no contract")))?;
        assert!(critic.verdict_first && !critic.writes_code);
        assert_eq!(
            (critic.output.file, critic.output.schema.as_str()),
            ("critique.json", "critique.schema.json")
        );
        assert!(names.contains(&critic.output.schema.as_str()));
        let tests = contract(&input("test-writer", &json!({"plan": "s3://b/p"}))?);
        assert!(tests.is_some_and(|c| c.writes_code
            && c.output.file == "implementation.json"
            && !c.verdict_first));
        let fixer = contract(&input(
            "fixer",
            &json!({"plan": null, "items": [], "angle": null}),
        )?);
        assert!(fixer.is_some_and(|c| c.writes_code && c.output.file == "fix.json"));
        let lens = contract(&input(
            "lens",
            &json!({"lens": "reviewer", "subject": subject["subject"], "plan": null, "previous": []}),
        )?);
        assert!(lens.is_some_and(|c| c.verdict_first));
        assert!(contract(&input("gates", &json!({"plan": null, "gates": []}))?).is_none());
        Ok(())
    }

    #[test]
    fn validation_rejects_output_that_does_not_match_the_type() -> Result<(), serde_json::Error> {
        let arbiter = input(
            "arbiter",
            &json!({"item": {"id": "r-1", "source": "lens-reviewer", "description": "d", "detail": null}, "dispute": "d"}),
        )?;
        let kind = contract(&arbiter)
            .ok_or_else(|| serde_json::Error::io(std::io::Error::other("no contract")))?
            .output;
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
        Ok(())
    }

    #[test]
    fn a_plan_set_must_pass_its_check_and_yields_one_plan_file_per_unit()
    -> Result<(), serde_json::Error> {
        let planner = input(
            "planner",
            &json!({"subject": {"repo": "o/r", "number": 1, "pull_request": false},
                    "notes": null, "revision": null, "port_target": null}),
        )?;
        let kind = contract(&planner)
            .ok_or_else(|| serde_json::Error::io(std::io::Error::other("no contract")))?
            .output;
        assert_eq!(
            (kind.file, kind.schema.as_str()),
            ("plan.json", "plan.schema.json")
        );
        let plan = |paths: &[&str]| {
            json!({
                "contract": {"summary": "s", "acceptance_criteria": ["c"], "out_of_scope": [], "rejected_claims": []},
                "tests": [], "change_map": paths.iter().map(|p| json!({"path": p, "behavior": "b"})).collect::<Vec<_>>(),
                "reuse": [], "public_api_changes": [], "new_dependencies": [], "needs_property_tests": false,
                "critical_rust": [], "parity_out_of_scope": [], "bug": null, "risks": [], "open_questions": [],
            })
        };
        let set = |b_paths: &[&str]| {
            json!({
                "breakdown": {"summary": "two units", "requirements": [
                    {"id": "r-1", "text": "t", "source": "issue", "coverage": {"kind": "unit", "unit": "a"}},
                    {"id": "r-2", "text": "t", "source": "issue", "coverage": {"kind": "unit", "unit": "b"}},
                ]},
                "units": [
                    {"id": "a", "title": "A", "depends_on": [], "plan": plan(&["x.py"])},
                    {"id": "b", "title": "B", "depends_on": [], "plan": plan(b_paths)},
                ],
            })
        };
        let good = serde_json::to_vec(&set(&["y.py"]))?;
        assert!(kind.validate(&good).is_ok());
        let files: Vec<String> = kind
            .derived(&good)?
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(files, ["plan-a.json", "plan-b.json"]);
        let unit_a: pipelines_protocol::roles::Plan =
            serde_json::from_slice(&kind.derived(&good)?[0].1)?;
        assert_eq!(unit_a.change_map[0].path, "x.py");
        let overlapping = serde_json::to_vec(&set(&["x.py"]))?;
        let error = kind
            .validate(&overlapping)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(error.contains("both change x.py"), "{error}");
        let critic = input(
            "plan-critic",
            &json!({"subject": {"repo": "o/r", "number": 1, "pull_request": false}, "plan": "s3://b/p", "focus": "correctness", "check_bug": false}),
        )?;
        let critique = contract(&critic)
            .ok_or_else(|| serde_json::Error::io(std::io::Error::other("no contract")))?
            .output;
        assert!(critique.derived(b"{}")?.is_empty());
        Ok(())
    }
}
