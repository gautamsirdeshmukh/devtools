//! Agent definitions: one TOML file per role, in the format `pipelines/agents/README.md`
//! documents.
//!
//! ```toml
//! role = "planner"                # must match the file name, planner.toml, and the job's role
//! harness = "claude"              # claude | codex
//! skill = "planner"               # a directory under the skills directory, with a SKILL.md
//! tools = ["read", "shell", "ask"]
//! timeout_secs = 5400
//! heartbeat_secs = 300
//!
//! [[chain]]                       # tried in order
//! model = "claude-fable-5-2"
//! account = "shared"              # shared | byoa
//! effort = "xhigh"
//!
//! [alternate]                     # the other model family, for the other-model-family angle
//! harness = "codex"
//! [[alternate.chain]]
//! model = "global.openai.gpt-6.2-astra"
//! account = "shared"
//! effort = "xhigh"
//! ```
//!
//! `tools` are capabilities; [`crate::cli`] turns them into each CLI's own permissions. Arbiter
//! jobs have no definition of their own: they run on the definition of the role that raised the
//! disputed item, with the `arbiter` skill.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

pub use pipelines_protocol::job::Account;
use pipelines_protocol::job::Limits;
use serde::Deserialize;

/// The CLI that runs a role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
}

/// A capability a role's agent gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    /// Read the checkout and the input artifacts.
    Read,
    /// Run commands.
    Shell,
    /// Modify the checkout and commit.
    Edit,
    /// `ask(role, message)`.
    Ask,
    /// Fetch public web pages.
    Web,
    /// The maintainer review memory, where the deployment provides it.
    SearchMemory,
}

/// One model in a role's fallback chain.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hop {
    /// The full model ID. Aliases resolve to whatever the CLI considers latest, so they are
    /// rejected by the CLIs' model checks rather than here.
    pub model: String,
    /// Who pays.
    pub account: Account,
    /// The reasoning effort.
    pub effort: String,
}

/// The other model family a role switches to for the other-model-family angle.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alternate {
    /// What runs it.
    pub harness: Harness,
    /// The models to try, in order.
    pub chain: Vec<Hop>,
}

/// One role's definition.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    /// The role, as jobs and `ask` name it.
    pub role: String,
    /// What runs it.
    pub harness: Harness,
    /// The models to try, in order.
    pub chain: Vec<Hop>,
    /// The skill: a directory under the skills directory.
    pub skill: String,
    /// The capabilities its agent gets.
    pub tools: Vec<Tool>,
    /// The longest a job of this role may run.
    pub timeout_secs: u64,
    /// The longest a job of this role may go without a heartbeat.
    pub heartbeat_secs: u64,
    /// The other model family, if the role has one.
    #[serde(default)]
    pub alternate: Option<Alternate>,
}

impl Definition {
    /// Whether the role's agent gets `tool`.
    #[must_use]
    pub fn has(&self, tool: Tool) -> bool {
        self.tools.contains(&tool)
    }

    /// This definition running on its other model family.
    ///
    /// # Errors
    ///
    /// Returns an error naming the role when it has no alternate.
    pub fn on_other_family(&self) -> Result<Self, String> {
        let alternate = self
            .alternate
            .clone()
            .ok_or_else(|| format!("{} has no alternate model family", self.role))?;
        Ok(Self {
            harness: alternate.harness,
            chain: alternate.chain,
            alternate: None,
            ..self.clone()
        })
    }
}

/// Every role's definition, keyed by role.
#[derive(Clone, Debug, Default)]
pub struct Agents {
    roles: BTreeMap<String, Definition>,
    skills: PathBuf,
}

impl Agents {
    /// The definition of `role`.
    #[must_use]
    pub fn get(&self, role: &str) -> Option<&Definition> {
        self.roles.get(role)
    }

    /// Every role, sorted.
    pub fn roles(&self) -> impl Iterator<Item = &str> {
        self.roles.keys().map(String::as_str)
    }

    /// The text of the skill `name`.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the skill can't be read.
    pub fn skill_text(&self, name: &str) -> std::io::Result<String> {
        std::fs::read_to_string(skill_file(&self.skills, name))
    }

    /// The skills directory.
    #[must_use]
    pub fn skills_dir(&self) -> &Path {
        &self.skills
    }
}

/// The `SKILL.md` of the skill `name` under `skills`.
fn skill_file(skills: &Path, name: &str) -> PathBuf {
    skills.join(name).join("SKILL.md")
}

/// Why a definition directory can't be used.
#[derive(Debug, thiserror::Error)]
pub enum DefinitionError {
    /// A file or directory could not be read.
    #[error("{path}: {source}")]
    Io {
        /// The path.
        path: PathBuf,
        /// The error.
        #[source]
        source: std::io::Error,
    },
    /// A file is not a valid definition.
    #[error("{path}: {message}")]
    Invalid {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

/// The skill arbiter jobs run, on the raising role's definition.
pub const ARBITER_SKILL: &str = "arbiter";
/// The skill shorten jobs run, on the definition of the role that wrote the faces.
pub const SHORTEN_SKILL: &str = "shorten";

const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const CODEX_EFFORTS: &[&str] = &["minimal", "low", "medium", "high", "xhigh"];

/// Loads every `*.toml` definition in `dir`, checking each skill exists under `skills`, and that
/// the arbiter skill exists.
///
/// # Errors
///
/// Returns the first unreadable or invalid file.
pub fn load(dir: &Path, skills: &Path) -> Result<Agents, DefinitionError> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| DefinitionError::Io { path, source }
    };
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        let path = entry.map_err(io(dir))?.path();
        if path.extension().is_some_and(|ext| ext == "toml") {
            paths.push(path);
        }
    }
    paths.sort();
    let mut roles = BTreeMap::new();
    for path in paths {
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        let definition =
            parse(&path, &text, skills).map_err(|message| DefinitionError::Invalid {
                path: path.clone(),
                message,
            })?;
        roles.insert(definition.role.clone(), definition);
    }
    if !roles.is_empty() && !skill_file(skills, ARBITER_SKILL).is_file() {
        return Err(DefinitionError::Invalid {
            path: skill_file(skills, ARBITER_SKILL),
            message: "the arbiter skill is missing".into(),
        });
    }
    Ok(Agents {
        roles,
        skills: skills.to_owned(),
    })
}

fn check_chain(harness: Harness, chain: &[Hop]) -> Result<(), String> {
    if chain.is_empty() {
        return Err("chain must name at least one model".into());
    }
    let efforts = match harness {
        Harness::Claude => CLAUDE_EFFORTS,
        Harness::Codex => CODEX_EFFORTS,
    };
    for hop in chain {
        if !efforts.contains(&hop.effort.as_str()) {
            return Err(format!("effort {:?} is not one of {efforts:?}", hop.effort));
        }
    }
    Ok(())
}

fn parse(path: &Path, text: &str, skills: &Path) -> Result<Definition, String> {
    let definition: Definition = toml::from_str(text).map_err(|e| e.to_string())?;
    if path.file_stem().and_then(|s| s.to_str()) != Some(definition.role.as_str()) {
        return Err(format!(
            "role {:?} must match the file name",
            definition.role
        ));
    }
    if definition.role == ARBITER_SKILL {
        return Err(
            "the arbiter has no definition: it runs on the raising role's definition".into(),
        );
    }
    if definition.role == SHORTEN_SKILL {
        return Err(
            "the shorten role has no definition: it runs on the writing role's definition".into(),
        );
    }
    check_chain(definition.harness, &definition.chain)?;
    if let Some(alternate) = &definition.alternate {
        if alternate.harness == definition.harness {
            return Err("alternate must be the other model family's harness".into());
        }
        check_chain(alternate.harness, &alternate.chain).map_err(|e| format!("alternate: {e}"))?;
    }
    Limits {
        timeout_secs: definition.timeout_secs,
        heartbeat_secs: definition.heartbeat_secs,
    }
    .validate()
    .map_err(|e| e.to_string())?;
    let plain = Path::new(&definition.skill)
        .components()
        .collect::<Vec<_>>();
    if !matches!(plain.as_slice(), [Component::Normal(_)]) {
        return Err("skill must name one directory inside the skills directory".into());
    }
    if !skill_file(skills, &definition.skill).is_file() {
        return Err(format!(
            "skill {} not found in {}",
            definition.skill,
            skills.display()
        ));
    }
    Ok(definition)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLANNER: &str = r#"
role = "planner"
harness = "claude"
skill = "plan"
tools = ["read", "shell", "ask"]
timeout_secs = 7200
heartbeat_secs = 300

[[chain]]
model = "claude-fable-5-2"
account = "shared"
effort = "xhigh"

[[chain]]
model = "claude-fable-5-2"
account = "byoa"
effort = "xhigh"
"#;

    const ALTERNATE: &str = r#"
[alternate]
harness = "codex"

[[alternate.chain]]
model = "global.openai.gpt-6.2-astra"
account = "shared"
effort = "xhigh"
"#;

    fn dirs() -> Result<(tempfile::TempDir, tempfile::TempDir), std::io::Error> {
        let agents = tempfile::tempdir()?;
        let skills = tempfile::tempdir()?;
        for skill in ["plan", ARBITER_SKILL] {
            std::fs::create_dir_all(skills.path().join(skill))?;
            std::fs::write(
                skills.path().join(skill).join("SKILL.md"),
                "Plan the change.",
            )?;
        }
        Ok((agents, skills))
    }

    fn load_one(name: &str, text: &str) -> Result<Agents, String> {
        let (agents, skills) = dirs().map_err(|e| e.to_string())?;
        std::fs::write(agents.path().join(name), text).map_err(|e| e.to_string())?;
        load(agents.path(), skills.path()).map_err(|e| e.to_string())
    }

    #[test]
    fn loads_a_definition_and_its_skill() -> Result<(), Box<dyn std::error::Error>> {
        let (dir, skills) = dirs()?;
        std::fs::write(dir.path().join("planner.toml"), PLANNER)?;
        let agents = load(dir.path(), skills.path())?;
        let planner = agents.get("planner").ok_or("planner missing")?;
        assert_eq!(planner.harness, Harness::Claude);
        assert_eq!(planner.chain.len(), 2);
        assert_eq!(planner.chain[1].account, Account::Byoa);
        assert_eq!(planner.tools, [Tool::Read, Tool::Shell, Tool::Ask]);
        assert!(planner.has(Tool::Ask) && !planner.has(Tool::Edit));
        assert_eq!(agents.roles().collect::<Vec<_>>(), ["planner"]);
        assert_eq!(agents.skill_text(&planner.skill)?, "Plan the change.");
        Ok(())
    }

    #[test]
    fn the_other_family_swaps_harness_and_chain_and_nothing_else() -> Result<(), String> {
        let agents = load_one("planner.toml", &format!("{PLANNER}{ALTERNATE}"))?;
        let planner = agents.get("planner").ok_or("planner missing")?;
        let other = planner.on_other_family()?;
        assert_eq!(other.harness, Harness::Codex);
        assert_eq!(other.chain[0].model, "global.openai.gpt-6.2-astra");
        assert_eq!(
            (other.skill.as_str(), &other.tools),
            ("plan", &planner.tools)
        );
        let agents = load_one("planner.toml", PLANNER)?;
        let error = agents
            .get("planner")
            .ok_or("planner missing")?
            .on_other_family()
            .err()
            .unwrap_or_default();
        assert!(error.contains("no alternate"), "{error}");
        Ok(())
    }

    #[test]
    fn ignores_files_that_are_not_toml() -> Result<(), String> {
        let agents = load_one("README.md", "not a definition")?;
        assert_eq!(agents.roles().count(), 0);
        Ok(())
    }

    fn rejects(name: &str, text: &str, needle: &str) {
        let error = load_one(name, text).err().unwrap_or_default();
        assert!(
            error.contains(needle),
            "{error:?} should mention {needle:?}"
        );
    }

    #[test]
    fn rejects_a_role_that_does_not_match_its_file() {
        rejects("critic.toml", PLANNER, "must match the file name");
    }

    #[test]
    fn rejects_an_arbiter_definition() {
        rejects(
            "arbiter.toml",
            &PLANNER.replace("role = \"planner\"", "role = \"arbiter\""),
            "raising role's definition",
        );
    }

    #[test]
    fn rejects_unknown_fields_and_values() {
        rejects(
            "planner.toml",
            &format!("{PLANNER}\nextra = 1"),
            "unknown field",
        );
        rejects(
            "planner.toml",
            &PLANNER.replace("harness = \"claude\"", "harness = \"strands\""),
            "unknown variant",
        );
        rejects(
            "planner.toml",
            &PLANNER.replacen("account = \"shared\"", "account = \"mine\"", 1),
            "unknown variant",
        );
        rejects(
            "planner.toml",
            &PLANNER.replace("\"ask\"]", "\"Bash(git log:*)\"]"),
            "unknown variant",
        );
    }

    #[test]
    fn rejects_an_empty_chain_or_a_same_family_alternate() {
        let text = PLANNER.split("[[chain]]").next().unwrap_or_default();
        rejects("planner.toml", text, "missing field `chain`");
        rejects(
            "planner.toml",
            &format!("chain = []\n{text}"),
            "at least one model",
        );
        rejects(
            "planner.toml",
            &format!("{PLANNER}{}", ALTERNATE.replace("\"codex\"", "\"claude\"")),
            "other model family",
        );
        rejects(
            "planner.toml",
            &format!("{PLANNER}{}", ALTERNATE.replace("\"xhigh\"", "\"max\"")),
            "alternate: effort \"max\"",
        );
    }

    #[test]
    fn rejects_limits_that_cannot_bound_a_job() {
        rejects(
            "planner.toml",
            &PLANNER.replace("heartbeat_secs = 300", "heartbeat_secs = 7200"),
            "heartbeat_secs must be shorter",
        );
    }

    #[test]
    fn rejects_skills_outside_the_skills_directory_or_missing() {
        rejects(
            "planner.toml",
            &PLANNER.replace("skill = \"plan\"", "skill = \"../plan\""),
            "one directory",
        );
        rejects(
            "planner.toml",
            &PLANNER.replace("skill = \"plan\"", "skill = \"plan/SKILL.md\""),
            "one directory",
        );
        rejects(
            "planner.toml",
            &PLANNER.replace("skill = \"plan\"", "skill = \"missing\""),
            "not found",
        );
    }

    #[test]
    fn rejects_efforts_the_harness_does_not_accept() {
        rejects(
            "planner.toml",
            &PLANNER.replacen("effort = \"xhigh\"", "effort = \"minimal\"", 1),
            "effort \"minimal\"",
        );
    }

    #[test]
    fn requires_the_arbiter_skill() -> Result<(), Box<dyn std::error::Error>> {
        let (dir, skills) = dirs()?;
        std::fs::write(dir.path().join("planner.toml"), PLANNER)?;
        std::fs::remove_dir_all(skills.path().join(ARBITER_SKILL))?;
        let error = load(dir.path(), skills.path()).err().ok_or("loaded")?;
        assert!(error.to_string().contains("arbiter skill"), "{error}");
        Ok(())
    }

    #[test]
    fn loads_the_shipped_examples() -> Result<(), Box<dyn std::error::Error>> {
        let pipelines = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let agents = load(&pipelines.join("agents"), &pipelines.join("skills"))?;
        let planner = agents.get("planner").ok_or("planner")?;
        assert_eq!(planner.on_other_family()?.harness, Harness::Codex);
        Ok(())
    }
}
