//! The pipelines protocol: what the orchestrator sends to executors, and what every role
//! returns.
//!
//! [`job`] is the envelope every executor receives and the result it reports. [`roles`] is the
//! structured output each agent role writes, which its executor validates and stores as an
//! artifact before completing the job. [`gates`] is the deterministic checks report. [`packet`]
//! is what the owner reviews.

pub mod gates;
pub mod inputs;
pub mod job;
pub mod packet;
pub mod roles;

/// The JSON Schemas of every role output, gates report and packet, keyed by file name.
///
/// Skills point agents at these schemas, and executors validate role outputs against them.
#[must_use]
pub fn schemas() -> Vec<(&'static str, serde_json::Value)> {
    fn schema<T: schemars::JsonSchema>() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default()
    }
    vec![
        ("plan.schema.json", schema::<roles::Plan>()),
        ("critique.schema.json", schema::<roles::Critique>()),
        ("findings.schema.json", schema::<roles::LensReport>()),
        ("verdicts.schema.json", schema::<roles::Verification>()),
        ("fix.schema.json", schema::<roles::FixReport>()),
        ("ruling.schema.json", schema::<roles::Ruling>()),
        (
            "port-validation.schema.json",
            schema::<roles::PortValidation>(),
        ),
        ("review-draft.schema.json", schema::<roles::ReviewDraft>()),
        ("gates.schema.json", schema::<gates::GatesReport>()),
        ("packet.schema.json", schema::<packet::Packet>()),
        ("role-input.schema.json", schema::<inputs::RoleInput>()),
        ("start-run.schema.json", schema::<inputs::StartRun>()),
        (
            "owner-decision.schema.json",
            schema::<inputs::OwnerDecision>(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_schema_requires_fields_in_each_shape() {
        let schemas = super::schemas();
        assert_eq!(schemas.len(), 13);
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
