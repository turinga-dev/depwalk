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
    /// One entry per body of code to read. Without any, the graph holds tasks only.
    #[serde(default)]
    pub code: Vec<Code>,
    #[serde(default)]
    pub generated: Generated,
    #[serde(default)]
    pub sql: Sql,
    #[serde(default)]
    pub cite: Cite,
    #[serde(default)]
    pub find: Find,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Go,
    Dart,
    /// TypeScript and JavaScript: each file is a node and an import is an edge.
    Typescript,
    /// Protocol Buffers files: each file is a node and an import is an edge.
    Proto,
    /// Set by depwalk for the `[sql]` directories; not a value for `[[code]]`.
    #[serde(skip)]
    Sql,
    /// Set by depwalk for the `[cite]` documents; not a value for `[[code]]`.
    #[serde(skip)]
    Markdown,
}

/// Code whose imports become edges.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    pub language: Language,
    /// Relative to `depwalk.toml`. For Go, the directory that holds `go.mod`. For Dart, a
    /// directory above every `pubspec.yaml` to read, and for TypeScript one above every
    /// `package.json`.
    #[serde(default = "default_code_path")]
    pub path: String,
    /// Directory names that are not read, at any depth. Names starting with a dot never are.
    #[serde(default = "default_exclude")]
    pub exclude: Vec<String>,
}

fn default_code_path() -> String {
    ".".into()
}
fn default_exclude() -> Vec<String> {
    vec!["build".into(), "node_modules".into()]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// GitHub issues, read through the GitHub CLI.
    #[default]
    Github,
    /// Jira Cloud tickets, read through its REST API.
    Jira,
}

/// Where the tasks come from.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    #[serde(default)]
    pub kind: SourceKind,
    /// GitHub: `owner/name`. Without it, the GitHub CLI uses the repository of the working directory.
    #[serde(default)]
    pub repo: Option<String>,
    /// GitHub: issues with this label are the task nodes.
    #[serde(default = "default_label")]
    pub label: String,
    /// Jira: `https://<site>.atlassian.net`, or `https://api.atlassian.com/ex/jira/<cloud id>`
    /// for a token with scopes.
    #[serde(default)]
    pub url: Option<String>,
    /// Jira: the search whose tickets are the task nodes. It should find finished tickets
    /// too, so a link to one resolves.
    #[serde(default)]
    pub jql: Option<String>,
    /// Jira: the links that make an edge, as they read on the ticket that waits.
    #[serde(default = "default_waits_on")]
    pub waits_on: Vec<String>,
}

fn default_waits_on() -> Vec<String> {
    vec!["is blocked by".into()]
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
    /// The field naming the paths the task may change.
    #[serde(default = "default_touch_field")]
    pub touch_field: String,
    /// What a path looks like inside `touch_field`; the first capture group is the path.
    /// The default takes each piece of text between backticks.
    #[serde(default = "default_touch_pattern")]
    pub touch_pattern: String,
}

fn default_touch_field() -> String {
    "May touch".into()
}
fn default_touch_pattern() -> String {
    "`([^`]+)`".into()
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
            kind: SourceKind::default(),
            repo: None,
            label: default_label(),
            url: None,
            jql: None,
            waits_on: default_waits_on(),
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
            touch_field: default_touch_field(),
            touch_pattern: default_touch_pattern(),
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

/// How generated code names the file it was made from. The code that imports generated
/// code then depends on that source too, such as a proto file or a file of SQL queries.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generated {
    /// Matched against each of a file's first lines; the first capture group is the path of
    /// the source. None by default, so no file is treated as generated.
    #[serde(default)]
    pub header_patterns: Vec<String>,
    /// Where that path may start from, tried in order. `{dir}` stands for the directory of
    /// the generated file.
    #[serde(default = "default_generated_roots")]
    pub roots: Vec<String>,
    /// How many lines from the top of a file are looked at.
    #[serde(default = "default_header_lines")]
    pub header_lines: usize,
}

fn default_generated_roots() -> Vec<String> {
    vec![".".into()]
}
fn default_header_lines() -> usize {
    12
}

impl Default for Generated {
    fn default() -> Self {
        Generated {
            header_patterns: Vec::new(),
            roots: default_generated_roots(),
            header_lines: default_header_lines(),
        }
    }
}

/// Database tables and the files of queries that use them.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sql {
    /// Directories of migration files, read in name order. `CREATE TABLE`, `DROP TABLE` and
    /// `ALTER TABLE … RENAME TO` leave the tables that exist now; each is a node. So is each
    /// view, function and procedure that `CREATE`, `DROP` and `ALTER … RENAME TO` leave.
    #[serde(default)]
    pub migrations: Vec<String>,
    /// Directories whose other `.sql` files, at any depth, are files of queries. A query
    /// file uses each table it names after FROM, JOIN, INTO or UPDATE, and each function it
    /// calls.
    #[serde(default)]
    pub queries: Vec<String>,
    /// A migration is read up to the first line that matches, so the statements that undo
    /// it are not applied. The default fits goose. Files named `*.down.sql` are never read.
    #[serde(default = "default_migration_stop")]
    pub migration_stop: String,
}

fn default_migration_stop() -> String {
    r"^--\s*\+goose\s+Down".into()
}

impl Default for Sql {
    fn default() -> Self {
        Sql {
            migrations: Vec::new(),
            queries: Vec::new(),
            migration_stop: default_migration_stop(),
        }
    }
}

/// Entries of the project's specifications, such as requirements and screens, and where
/// they are mentioned.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cite {
    /// Directories whose `.md` files, at any depth, are documents: each is a node.
    #[serde(default)]
    pub documents: Vec<String>,
    /// Directory names under `documents` that are not read.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Files, and directories with everything under them, whose mentions are not read: a
    /// test of the ids themselves, for example, writes ids that no document defines.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// One per kind of entry.
    #[serde(default)]
    pub kind: Vec<CiteKind>,
}

/// What `depwalk find` searches.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Find {
    /// Directories whose `.md` files, at any depth, are searched, and single files. When
    /// empty, the `cite.documents` are searched, without the `cite.exclude` directories.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Directory names under `paths` that are not searched.
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CiteKind {
    /// What an entry of this kind is called, such as `requirement`.
    pub name: String,
    /// The documents that define the entries. Each must be under `cite.documents`.
    pub defined_in: Vec<String>,
    /// Matched on each line of those documents: group 1 is the entry's id, and group 2,
    /// when there is one, its title.
    pub definition: String,
    /// What a mention of an entry looks like in a document, in code or in a task. The
    /// mention is group 1 when the pattern has a group, and the whole match otherwise.
    pub mention: String,
    /// Whether a mention of an id that no document defines is a warning. Turn it off for
    /// a kind whose ids look like something else the project writes, such as ticket numbers.
    #[serde(default = "yes")]
    pub warn_undefined: bool,
}

fn yes() -> bool {
    true
}
