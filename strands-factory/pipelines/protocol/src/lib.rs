//! The pipelines protocol: what the orchestrator sends to executors, and what every role
//! returns.
//!
//! [`job`] is the envelope every executor receives and the result it reports. [`roles`] is the
//! structured output each agent role writes, which its executor validates and stores as an
//! artifact before completing the job. [`gates`] is the deterministic checks report. [`packet`]
//! is what the owner reviews, and [`face`] the hard limits on what it shows first.

pub mod ask;
pub mod face;
pub mod gates;
pub mod inputs;
pub mod job;
pub mod packet;
pub mod roles;

/// The lowest run-record sequence number an executor writes. The orchestrator numbers its own
/// run events with `u32` sequence numbers, which never reach it, so executor items (such as
/// recorded asks) can't collide with them.
pub const EXECUTOR_SEQ_BASE: u64 = 1 << 32;

/// The JSON Schemas of every role output, gates report and packet, keyed by file name.
///
/// Skills point agents at these schemas, and executors validate role outputs against them.
#[must_use]
pub fn schemas() -> Vec<(&'static str, serde_json::Value)> {
    fn schema<T: schemars::JsonSchema>() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default()
    }
    vec![
        ("intake.schema.json", schema::<roles::Intake>()),
        ("plan.schema.json", schema::<roles::PlanSet>()),
        ("unit-plan.schema.json", schema::<roles::Plan>()),
        ("critique.schema.json", schema::<roles::Critique>()),
        ("findings.schema.json", schema::<roles::LensReport>()),
        ("verdicts.schema.json", schema::<roles::Verification>()),
        (
            "implementation.schema.json",
            schema::<roles::ImplementationReport>(),
        ),
        ("fix.schema.json", schema::<roles::FixReport>()),
        ("ruling.schema.json", schema::<roles::Ruling>()),
        (
            "port-validation.schema.json",
            schema::<roles::PortValidation>(),
        ),
        ("review-draft.schema.json", schema::<roles::ReviewDraft>()),
        ("gates.schema.json", schema::<gates::GatesReport>()),
        ("packet.schema.json", schema::<packet::Packet>()),
        ("digest.schema.json", schema::<packet::Digest>()),
        ("role-input.schema.json", schema::<inputs::RoleInput>()),
        ("start-run.schema.json", schema::<inputs::StartRun>()),
        (
            "owner-decision.schema.json",
            schema::<inputs::OwnerDecision>(),
        ),
        ("ask-exchange.schema.json", schema::<ask::AskExchange>()),
        ("faces.schema.json", schema::<roles::ShortFaces>()),
    ]
}

#[cfg(test)]
mod tests {
    use crate::inputs::{PacketRef, RoleInput};

    #[test]
    fn every_role_output_names_a_shipped_schema() -> Result<(), serde_json::Error> {
        let names: Vec<&str> = super::schemas().iter().map(|(name, _)| *name).collect();
        let ws = serde_json::json!({"repo": "o/r", "fork": "f/r", "branch": "b", "base": "1", "head": "2"});
        let subject = serde_json::json!({"repo": "o/r", "number": 1, "pull_request": true});
        let item =
            serde_json::json!({"id": "x", "source": "owner", "description": "d", "detail": null});
        let port = serde_json::json!({"source_language": "python", "target_language": "rust", "source_paths": []});
        let inputs = [
            serde_json::json!({"role": "intake", "pipeline": "implement", "subject": subject, "port_target": null}),
            serde_json::json!({"role": "planner", "workspace": ws, "subject": subject, "notes": null, "revision": null, "port_target": null}),
            serde_json::json!({"role": "plan-critic", "workspace": ws, "subject": subject, "plan": "p", "focus": "correctness", "check_bug": false}),
            serde_json::json!({"role": "test-writer", "workspace": ws, "plan": "p"}),
            serde_json::json!({"role": "implementer", "workspace": ws, "plan": "p", "port": null}),
            serde_json::json!({"role": "fixer", "workspace": ws, "plan": null, "items": [], "angle": null}),
            serde_json::json!({"role": "lens", "lens": "reviewer", "workspace": ws, "subject": subject, "plan": null, "previous": []}),
            serde_json::json!({"role": "verifier", "workspace": ws, "subject": subject, "plan": null, "reports": []}),
            serde_json::json!({"role": "arbiter", "workspace": ws, "item": item, "dispute": "d"}),
            serde_json::json!({"role": "port-validator", "workspace": ws, "port": port}),
            serde_json::json!({"role": "review-drafter", "workspace": ws, "subject": subject, "verification": "v", "reports": [], "notes": null}),
            serde_json::json!({"role": "gates", "workspace": ws, "plan": null, "gates": []}),
            serde_json::json!({"role": "shorten", "workspace": ws, "faces": []}),
        ];
        for value in inputs {
            let input: RoleInput = serde_json::from_value(value)?;
            let schema = input.schema().unwrap_or_default();
            assert!(names.contains(&schema.as_str()), "{input:?} names {schema}");
        }
        let publish = RoleInput::Publish {
            packet: PacketRef {
                run_id: "r".into(),
                seq: 1,
            },
        };
        assert_eq!((publish.output(), publish.schema()), (None, None));
        Ok(())
    }

    #[test]
    fn every_schema_requires_fields_in_each_shape() {
        let schemas = super::schemas();
        assert_eq!(schemas.len(), 19);
        for (name, schema) in schemas {
            let shapes = schema["oneOf"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![schema.clone()]);
            for shape in shapes {
                assert_eq!(shape["type"], "object", "{name}");
                assert!(
                    shape["required"].as_array().is_some_and(|r| !r.is_empty()),
                    "{name}"
                );
            }
        }
    }
}
