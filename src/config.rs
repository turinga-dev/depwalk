//! `depwalk.toml`: how one project writes its tasks. depwalk holds no project-specific code;
//! everything that differs between projects is a value here.

use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "depwalk.toml";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub source: Source,
    #[serde(default)]
    pub task: Task,
    #[serde(default)]
    pub hold: Hold,
    #[serde(default)]
    pub snapshot: SnapshotConfig,
}

/// Where the task issues come from.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// `owner/name`. Without it, the GitHub CLI uses the repository of the working directory.
    #[serde(default)]
    pub repo: Option<String>,
    /// Issues with this label are the task nodes.
    #[serde(default = "default_label")]
    pub label: String,
}

/// How a task issue's body names its owner and what it waits on.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// The line that carries a field. `{name}` is replaced by the field's name and the first
    /// capture group is its value. The default matches `- **Name:** value`.
    #[serde(default = "default_field_line")]
    pub field_line: String,
    /// The field naming who does the task. Its first word, in lower case, is the owner.
    #[serde(default = "default_owner_field")]
    pub owner_field: String,
    /// The field naming the tasks this one waits on.
    #[serde(default = "default_depends_field")]
    pub depends_field: String,
    /// The field naming what this task waits on outside the project.
    #[serde(default = "default_hold_field")]
    pub hold_field: String,
    /// What a reference to another task looks like inside `depends_field`. A match starting
    /// with `#` is an issue number; any other match is looked up as an alias.
    #[serde(default = "default_ref_patterns")]
    pub ref_patterns: Vec<String>,
    /// Matched against the issue title; the first capture group is another name for the task.
    #[serde(default)]
    pub alias_pattern: Option<String>,
}

/// How the text of a hold becomes an external node.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    /// A hold whose text matches one of these is not a hold, such as unfilled template text.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// When one matches, the match names the node, so holds worded differently still meet at
    /// one node. Without a match, holds with the same text share a node.
    #[serde(default)]
    pub key_patterns: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotConfig {
    /// Relative to the directory of `depwalk.toml`.
    #[serde(default = "default_snapshot_path")]
    pub path: PathBuf,
    /// A query rebuilds a snapshot older than this. Zero rebuilds on every query.
    #[serde(default = "default_max_age")]
    pub max_age_minutes: u64,
}

fn default_label() -> String {
    "task".into()
}
fn default_field_line() -> String {
    r"^- \*\*{name}:\*\*[ \t]*(.*)$".into()
}
fn default_owner_field() -> String {
    "Owner".into()
}
fn default_depends_field() -> String {
    "After".into()
}
fn default_hold_field() -> String {
    "Hold".into()
}
fn default_ref_patterns() -> Vec<String> {
    vec![r"#\d+".into()]
}
fn default_snapshot_path() -> PathBuf {
    ".depwalk/graph.json".into()
}
fn default_max_age() -> u64 {
    15
}

impl Default for Source {
    fn default() -> Self {
        Source {
            repo: None,
            label: default_label(),
        }
    }
}

impl Default for Task {
    fn default() -> Self {
        Task {
            field_line: default_field_line(),
            owner_field: default_owner_field(),
            depends_field: default_depends_field(),
            hold_field: default_hold_field(),
            ref_patterns: default_ref_patterns(),
            alias_pattern: None,
        }
    }
}

impl Default for SnapshotConfig {
    fn default() -> Self {
        SnapshotConfig {
            path: default_snapshot_path(),
            max_age_minutes: default_max_age(),
        }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Looks for `depwalk.toml` in `start` and then in each directory above it.
pub fn find(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|dir| dir.join(FILE_NAME))
        .find(|path| path.is_file())
}
