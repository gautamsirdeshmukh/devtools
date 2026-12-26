//! Agent definitions: one TOML file per role, shared with the skills track.
//!
//! ```toml
//! role = "planner"                # must match the file name, planner.toml, and the job's role
//! harness = "claude"              # claude | codex | strands
//! skill = "plan/SKILL.md"         # relative to the skills directory
//! tools = ["Read", "Grep", "Glob", "Bash(git log:*)"]
//! timeout_secs = 7200
//! heartbeat_secs = 300
//!
//! [[chain]]                       # tried in order
//! model = "claude-fable-5-2"
//! account = "shared"              # shared | byoa
//! effort = "xhigh"
//! ```
//!
//! `tools` means different things per harness, because the CLIs scope permissions differently:
//! for `claude` each entry is a Claude Code permission rule (`Read`, `Bash(git diff:*)`), passed
//! as the only allowed tools; for `codex` the agent always gets a sandboxed shell that can write
//! only its checkout, and the only entry is `network`, which lets that shell reach the network.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use pipelines_protocol::job::Limits;
use serde::Deserialize;

/// The CLI or runtime that runs a role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    /// Claude Code, on the desktop.
    Claude,
    /// Codex, on the desktop.
    Codex,
    /// A Strands harness agent on the `AgentCore` agent runtime.
    Strands,
}

/// Which account pays for a hop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Account {
    /// The CLI's own shared account.
    Shared,
    /// The owner's account, through the worker's `byoa_profile`.
    Byoa,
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
    /// The skill file, relative to the skills directory.
    pub skill: PathBuf,
    /// Tool permissions; see the module docs.
    pub tools: Vec<String>,
    /// The longest a job of this role may run.
    pub timeout_secs: u64,
    /// The longest a job of this role may go without a heartbeat.
    pub heartbeat_secs: u64,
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

    /// The text of `definition`'s skill.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the skill can't be read.
    pub fn skill_text(&self, definition: &Definition) -> std::io::Result<String> {
        std::fs::read_to_string(self.skills.join(&definition.skill))
    }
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

const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const CODEX_EFFORTS: &[&str] = &["minimal", "low", "medium", "high", "xhigh"];
const CODEX_TOOLS: &[&str] = &["network"];

/// Loads every `*.toml` definition in `dir`, checking each skill exists under `skills`.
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
    Ok(Agents {
        roles,
        skills: skills.to_owned(),
    })
}

fn parse(path: &Path, text: &str, skills: &Path) -> Result<Definition, String> {
    let definition: Definition = toml::from_str(text).map_err(|e| e.to_string())?;
    if path.file_stem().and_then(|s| s.to_str()) != Some(definition.role.as_str()) {
        return Err(format!(
            "role {:?} must match the file name",
            definition.role
        ));
    }
    if definition.chain.is_empty() {
        return Err("chain must name at least one model".into());
    }
    Limits {
        timeout_secs: definition.timeout_secs,
        heartbeat_secs: definition.heartbeat_secs,
    }
    .validate()
    .map_err(|e| e.to_string())?;
    if definition.skill.is_absolute()
        || definition
            .skill
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("skill must be a plain path inside the skills directory".into());
    }
    if !skills.join(&definition.skill).is_file() {
        return Err(format!(
            "skill {} not found in {}",
            definition.skill.display(),
            skills.display()
        ));
    }
    let efforts = match definition.harness {
        Harness::Claude => CLAUDE_EFFORTS,
        Harness::Codex => CODEX_EFFORTS,
        Harness::Strands => return Ok(definition),
    };
    for hop in &definition.chain {
        if !efforts.contains(&hop.effort.as_str()) {
            return Err(format!("effort {:?} is not one of {efforts:?}", hop.effort));
        }
    }
    if let Some(tool) = definition.tools.iter().find(|t| match definition.harness {
        Harness::Codex => !CODEX_TOOLS.contains(&t.as_str()),
        _ => t.trim().is_empty() || t.contains(','),
    }) {
        return Err(format!("tool {tool:?} is not valid for this harness"));
    }
    Ok(definition)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLANNER: &str = r#"
role = "planner"
harness = "claude"
skill = "plan/SKILL.md"
tools = ["Read", "Bash(git log:*)"]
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

    fn dirs() -> Result<(tempfile::TempDir, tempfile::TempDir), std::io::Error> {
        let agents = tempfile::tempdir()?;
        let skills = tempfile::tempdir()?;
        std::fs::create_dir_all(skills.path().join("plan"))?;
        std::fs::write(skills.path().join("plan/SKILL.md"), "Plan the change.")?;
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
        assert_eq!(planner.tools, ["Read", "Bash(git log:*)"]);
        assert_eq!(agents.roles().collect::<Vec<_>>(), ["planner"]);
        assert_eq!(agents.skill_text(planner)?, "Plan the change.");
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
    fn rejects_unknown_fields_and_values() {
        rejects(
            "planner.toml",
            &format!("{PLANNER}\nextra = 1"),
            "unknown field",
        );
        rejects(
            "planner.toml",
            &PLANNER.replace("harness = \"claude\"", "harness = \"gemini\""),
            "unknown variant",
        );
        rejects(
            "planner.toml",
            &PLANNER.replacen("account = \"shared\"", "account = \"mine\"", 1),
            "unknown variant",
        );
    }

    #[test]
    fn rejects_an_empty_chain() {
        let text = PLANNER.split("[[chain]]").next().unwrap_or_default();
        rejects("planner.toml", text, "missing field `chain`");
        rejects(
            "planner.toml",
            &format!("chain = []\n{text}"),
            "at least one model",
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
            &PLANNER.replace("plan/SKILL.md", "../plan/SKILL.md"),
            "plain path",
        );
        rejects(
            "planner.toml",
            &PLANNER.replace("plan/SKILL.md", "/etc/passwd"),
            "plain path",
        );
        rejects(
            "planner.toml",
            &PLANNER.replace("plan/SKILL.md", "plan/MISSING.md"),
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
    fn codex_takes_only_the_network_tool() -> Result<(), String> {
        let codex = PLANNER
            .replace("harness = \"claude\"", "harness = \"codex\"")
            .replace("claude-fable-5-2", "global.openai.gpt-6.2-astra");
        rejects("planner.toml", &codex, "tool \"Read\"");
        let agents = load_one(
            "planner.toml",
            &codex.replace(
                r#"tools = ["Read", "Bash(git log:*)"]"#,
                r#"tools = ["network"]"#,
            ),
        )?;
        assert_eq!(
            agents.get("planner").map(|d| d.harness),
            Some(Harness::Codex)
        );
        Ok(())
    }

    #[test]
    fn claude_tools_are_single_rules() {
        rejects(
            "planner.toml",
            &PLANNER.replace(r#""Read","#, r#""Read,Write","#),
            "tool \"Read,Write\"",
        );
    }
}
