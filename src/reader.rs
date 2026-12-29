//! Turns tasks into a snapshot. Every node and edge comes from what a task says; nothing is
//! guessed, so the same tasks always give the same graph.
//!
//! A task source is anything that gives a list of [`Task`]. GitHub issues are read here and
//! Jira tickets in [`crate::jira`]; [`build_tasks`] does not know which it was.

use crate::config::{Config, SourceKind};
use crate::graph::{clean_path, Kind, Node, TaskStage};
use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::Command;

/// An issue as `gh issue list --json number,title,body,state` prints it.
#[derive(Clone, Debug, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub state: String,
}

/// A task as every source hands it over.
#[derive(Clone, Debug)]
pub struct Task {
    /// The node id: `#12` for a GitHub issue, `SHOP-12` for a Jira ticket.
    pub id: String,
    pub title: String,
    /// Markdown text, which holds the fields that `[task]` describes.
    pub body: String,
    pub open: bool,
    /// Who the source says does the task. An owner field in the body goes before it.
    pub owner: Option<String>,
    /// The tasks the source itself links as holding this one back, beside those the body
    /// names.
    pub waits_on: Vec<Wait>,
}

#[derive(Clone, Debug)]
pub struct Wait {
    pub id: String,
    /// Whether it still holds the task back, for a task the source did not hand over.
    pub open: bool,
}

const ISSUE_LIMIT: &str = "10000";

/// Lists every issue with the task label, open and closed, through the GitHub CLI. Closed
/// tasks are needed so a reference to finished work resolves instead of looking unknown.
pub fn fetch(config: &Config, dir: &Path) -> Result<Vec<Issue>, String> {
    let mut command = Command::new("gh");
    command.current_dir(dir).args([
        "issue",
        "list",
        "--state",
        "all",
        "--label",
        &config.source.label,
        "--limit",
        ISSUE_LIMIT,
        "--json",
        "number,title,body,state",
    ]);
    if let Some(repo) = &config.source.repo {
        command.args(["--repo", repo]);
    }
    let output = command
        .output()
        .map_err(|e| format!("could not run the GitHub CLI (gh): {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "gh issue list: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_issues(&String::from_utf8_lossy(&output.stdout))
}

pub fn parse_issues(json: &str) -> Result<Vec<Issue>, String> {
    serde_json::from_str(json).map_err(|e| format!("issue list is not valid JSON: {e}"))
}

struct Patterns {
    owner: Regex,
    depends: Regex,
    hold: Regex,
    refs: Vec<Regex>,
    alias: Option<Regex>,
    touch: Regex,
    touch_path: Regex,
    mentions: Vec<Regex>,
    hold_ignore: Vec<Regex>,
    hold_keys: Vec<Regex>,
}

fn regex(pattern: &str, what: &str) -> Result<Regex, String> {
    Regex::new(pattern).map_err(|e| format!("{what}: {e}"))
}

fn regexes(patterns: &[String], what: &str) -> Result<Vec<Regex>, String> {
    patterns.iter().map(|p| regex(p, what)).collect()
}

impl Patterns {
    fn new(config: &Config) -> Result<Patterns, String> {
        let task = &config.task;
        if !task.field_line.contains("{name}") {
            return Err("task.field_line must contain {name}".into());
        }
        let field = |name: &str| {
            let line = task.field_line.replace("{name}", &regex::escape(name));
            let line = regex(&format!("(?m){line}"), "task.field_line")?;
            if line.captures_len() < 2 {
                return Err("task.field_line needs a capture group for the value".to_string());
            }
            Ok(line)
        };
        Ok(Patterns {
            owner: field(&task.owner_field)?,
            depends: field(&task.depends_field)?,
            hold: field(&task.hold_field)?,
            refs: regexes(&task.ref_patterns, "task.ref_patterns")?,
            alias: task
                .alias_pattern
                .as_deref()
                .map(|p| regex(p, "task.alias_pattern"))
                .transpose()?,
            touch: field(&task.touch_field)?,
            touch_path: regex(&task.touch_pattern, "task.touch_pattern")?,
            mentions: config
                .cite
                .kind
                .iter()
                .map(|kind| regex(&kind.mention, "cite.kind.mention"))
                .collect::<Result<_, _>>()?,
            hold_ignore: regexes(&config.hold.ignore, "hold.ignore")?,
            hold_keys: regexes(&config.hold.key_patterns, "hold.key_patterns")?,
        })
    }
}

fn field<'a>(line: &Regex, body: &'a str) -> &'a str {
    line.captures(body)
        .and_then(|c| c.get(1))
        .map_or("", |m| m.as_str().trim())
}

fn task_id(number: u64) -> String {
    format!("#{number}")
}

/// FNV-1a: small, stable across builds and platforms, and enough to name a few hundred holds.
fn short_hash(text: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in text.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// The node id of a hold: a configured key found in its text, or else a hash of the text
/// with case, spacing and a closing full stop ignored.
fn hold_id(text: &str, keys: &[Regex]) -> String {
    if let Some(key) = keys.iter().find_map(|k| k.find(text)) {
        return format!("hold:{}", key.as_str());
    }
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    format!("hold:{}", short_hash(words.join(" ").trim_end_matches('.')))
}

/// Builds the task stage from GitHub issues.
pub fn build(config: &Config, issues: Vec<Issue>, now: u64) -> Result<TaskStage, String> {
    let tasks = issues
        .into_iter()
        .map(|issue| Task {
            id: task_id(issue.number),
            title: issue.title,
            body: issue.body.unwrap_or_default(),
            open: !issue.state.eq_ignore_ascii_case("closed"),
            owner: None,
            waits_on: Vec::new(),
        })
        .collect();
    build_tasks(config, tasks, now)
}

/// `SHOP-12` as `("SHOP-", 12)`, so that tasks are listed in the order they were made.
fn order(id: &str) -> (&str, u64) {
    let digits = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    (&id[..digits], id[digits..].parse().unwrap_or(0))
}

/// Builds the task stage. `now` is passed in so a build is repeatable in tests.
pub fn build_tasks(config: &Config, mut tasks: Vec<Task>, now: u64) -> Result<TaskStage, String> {
    let patterns = Patterns::new(config)?;
    tasks.sort_by(|a, b| order(&a.id).cmp(&order(&b.id)));
    tasks.dedup_by(|a, b| a.id == b.id);
    let (source, listed) = match config.source.kind {
        SourceKind::Github => (
            match &config.source.repo {
                Some(repo) => format!("github issues: {repo}, label {}", config.source.label),
                None => format!("github issues: label {}", config.source.label),
            },
            format!("an issue labelled {}", config.source.label),
        ),
        SourceKind::Jira => (
            format!("jira: {}", config.source.jql.as_deref().unwrap_or("")),
            "a ticket that source.jql finds".to_string(),
        ),
    };

    let mut nodes = Vec::with_capacity(tasks.len());
    let mut index: HashMap<String, u32> = HashMap::new();
    let mut aliases = BTreeMap::new();
    let mut warnings = Vec::new();
    let bodies: Vec<String> = tasks.iter().map(|t| t.body.replace("\r\n", "\n")).collect();

    for (task, body) in tasks.iter().zip(&bodies) {
        let id = task.id.clone();
        let first_word = |text: &str| text.split_whitespace().next().map(str::to_lowercase);
        let owner =
            first_word(field(&patterns.owner, body)).or_else(|| first_word(task.owner.as_deref()?));
        if let Some(alias) = patterns
            .alias
            .as_ref()
            .and_then(|a| a.captures(&task.title))
        {
            if let Some(name) = alias.get(1) {
                aliases.insert(name.as_str().to_string(), id.clone());
            }
        }
        index.insert(id.clone(), nodes.len() as u32);
        nodes.push(Node {
            id,
            kind: Kind::Task,
            title: task.title.trim().to_string(),
            open: task.open,
            owner,
            labels: Vec::new(),
        });
    }

    let mut edges: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut touches: BTreeSet<(u32, String)> = BTreeSet::new();
    let mut cites: BTreeSet<(u32, String)> = BTreeSet::new();
    for (position, (task, body)) in tasks.iter().zip(&bodies).enumerate() {
        let from = position as u32;
        let open = nodes[position].open;
        let id = &task.id;

        // A field written in the middle of a line is not read, and the task would silently
        // lose its edges. Only open tasks are reported: nobody will fix a closed one.
        if open {
            let fields = [
                (&config.task.depends_field, &patterns.depends),
                (&config.task.hold_field, &patterns.hold),
            ];
            for (name, line) in fields {
                if body.contains(&format!("**{name}:**")) && !line.is_match(body) {
                    warnings.push(format!(
                        "{id}: the {name} field is not at the start of a line, so it was not read"
                    ));
                }
            }
        }

        let depends = field(&patterns.depends, body);
        let mut names: Vec<&str> = patterns
            .refs
            .iter()
            .flat_map(|r| r.find_iter(depends))
            .map(|m| m.as_str())
            .collect();
        names.dedup();
        for name in names {
            let target = if name.starts_with('#') || index.contains_key(name) {
                Some(name)
            } else {
                aliases.get(name).map(String::as_str)
            };
            match target.and_then(|t| index.get(t)) {
                Some(&to) if to != from => {
                    edges.insert((from, to));
                }
                Some(_) => {}
                None if open => warnings.push(format!(
                    "{id}: {} names {name}, which is not {listed}",
                    config.task.depends_field
                )),
                None => {}
            }
        }

        for wait in &task.waits_on {
            match index.get(&wait.id) {
                Some(&to) if to != from => {
                    edges.insert((from, to));
                }
                Some(_) => {}
                None if open && wait.open => {
                    warnings.push(format!("{id}: waits on {}, which is not {listed}", wait.id))
                }
                None => {}
            }
        }

        // Only an open task will still change the paths it names.
        if open {
            let paths = patterns
                .touch_path
                .captures_iter(field(&patterns.touch, body));
            for path in paths.filter_map(|c| c.get(1)) {
                touches.insert((from, clean_path(path.as_str())));
            }
            for mention in &patterns.mentions {
                for text in [task.title.as_str(), body.as_str()] {
                    for found in mention.captures_iter(text) {
                        if let Some(id) = found.get(1).or(found.get(0)) {
                            cites.insert((from, id.as_str().to_string()));
                        }
                    }
                }
            }
        }

        // A closed task is held by nothing, so its hold makes no node.
        let hold = field(&patterns.hold, body);
        if open && !hold.is_empty() && !patterns.hold_ignore.iter().any(|r| r.is_match(hold)) {
            let hold_node = hold_id(hold, &patterns.hold_keys);
            let to = *index.entry(hold_node.clone()).or_insert_with(|| {
                nodes.push(Node {
                    id: hold_node,
                    kind: Kind::External,
                    title: hold.to_string(),
                    open: true,
                    owner: None,
                    labels: Vec::new(),
                });
                (nodes.len() - 1) as u32
            });
            edges.insert((from, to));
        }
    }

    Ok(TaskStage {
        built_at: now,
        source,
        nodes,
        edges: edges.into_iter().collect(),
        aliases,
        warnings,
        touches: touches.into_iter().collect(),
        cites: cites.into_iter().collect(),
    })
}
