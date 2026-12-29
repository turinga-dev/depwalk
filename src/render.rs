//! Answers as short text for people and agents, or as JSON for programs.

use crate::graph::{Graph, Kind, NOT_READ};
use crate::query::{self, Blocked, Blockers, Impact, TreeLine};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt::Write;

const TITLE_WIDTH: usize = 90;

/// `[text](url)` becomes `text`: the address costs characters and says nothing in a list.
fn without_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let link = after.find("](").and_then(|mid| {
            after[mid + 2..]
                .find(')')
                .map(|end| (&after[..mid], mid + 2 + end + 1))
        });
        match link {
            Some((label, used)) if !label.contains('[') => {
                out.push_str(&rest[..open]);
                out.push_str(label);
                rest = &after[used..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn clip(text: &str) -> String {
    let text = &without_links(text);
    if text.chars().count() <= TITLE_WIDTH {
        return text.to_string();
    }
    let cut: String = text.chars().take(TITLE_WIDTH - 1).collect();
    format!("{}…", cut.trim_end())
}

/// `#12 claude | Title` for a task, `hold:key | text` for an external dependency.
fn label(g: &Graph, node: usize) -> String {
    let n = &g.nodes[node];
    match (&n.kind, &n.owner) {
        (Kind::Task, Some(owner)) => format!("{} {owner} | {}", n.id, clip(&n.title)),
        _ => format!("{} | {}", n.id, clip(&n.title)),
    }
}

fn node_json(g: &Graph, node: usize) -> Value {
    let n = &g.nodes[node];
    json!({ "id": n.id, "kind": n.kind, "title": n.title, "open": n.open, "owner": n.owner })
}

fn ids(g: &Graph, nodes: &[usize]) -> Vec<String> {
    nodes.iter().map(|&n| g.nodes[n].id.clone()).collect()
}

fn owners_text(by_owner: &BTreeMap<String, usize>) -> String {
    by_owner
        .iter()
        .map(|(owner, count)| format!("{owner} {count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line saying what the answer was read from, so a stale or partial graph is visible.
pub fn footer(g: &Graph, now: u64) -> String {
    let open = g
        .nodes
        .iter()
        .filter(|n| n.kind == Kind::Task && n.open)
        .count();
    let minutes = now.saturating_sub(g.built_at) / 60;
    let mut line = format!(
        "graph: {} tasks ({open} open), {} external, built {minutes} min ago",
        g.count(Kind::Task),
        g.count(Kind::External)
    );
    if g.code_count() > 0 {
        let _ = write!(line, ", {} code nodes", g.code_count());
    }
    if !g.warnings.is_empty() {
        let _ = write!(
            line,
            ", {} warnings (run `depwalk build` to see them)",
            g.warnings.len()
        );
    }
    line
}

/// How many groups of users the text answer lists unless the caller asks for all of them.
pub const USERS_SHOWN: usize = 15;

fn task_lines(out: &mut String, g: &Graph, title: &str, tasks: &[usize], all: bool) {
    if tasks.is_empty() {
        return;
    }
    let shown = if all {
        tasks.len()
    } else {
        USERS_SHOWN.min(tasks.len())
    };
    let _ = writeln!(out, "{title}");
    for &task in &tasks[..shown] {
        let _ = writeln!(out, "  {}", label(g, task));
    }
    if shown < tasks.len() {
        let _ = writeln!(
            out,
            "  and {} more tasks (--all lists them)",
            tasks.len() - shown
        );
    }
}

/// The code and documents that mention what was asked about, counted by package.
/// The code that may use a column, since its queries do not say.
fn maybe_lines(out: &mut String, g: &Graph, impact: &Impact, all: bool) {
    let (maybe, further) = (&impact.maybe, &impact.maybe_indirect);
    if maybe.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "may be affected: {} more use its table without writing out every column, and {} use those:",
        maybe.len(),
        further.len()
    );
    let shown = if all {
        maybe.len()
    } else {
        USERS_SHOWN.min(maybe.len())
    };
    for &node in &maybe[..shown] {
        let _ = writeln!(out, "  {}", g.nodes[node].id);
    }
    if shown < maybe.len() {
        let _ = writeln!(out, "  and {} more (--all lists them)", maybe.len() - shown);
    }
    if all && !further.is_empty() {
        out.push_str("every file and package that uses those:\n");
        for &node in further {
            let _ = writeln!(out, "  {}", g.nodes[node].id);
        }
    }
}

fn cited_by_lines(out: &mut String, g: &Graph, cited_by: &[usize], all: bool) {
    if cited_by.is_empty() {
        return;
    }
    let mut groups: BTreeMap<(String, bool), usize> = BTreeMap::new();
    for &node in cited_by {
        *groups.entry(g.group_of(node)).or_default() += 1;
    }
    let mut groups: Vec<((String, bool), usize)> = groups.into_iter().collect();
    groups.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let _ = writeln!(
        out,
        "mentioned by {} files and packages, in {} packages:",
        cited_by.len(),
        groups.len()
    );
    let shown = if all {
        groups.len()
    } else {
        USERS_SHOWN.min(groups.len())
    };
    for ((id, one_node), total) in &groups[..shown] {
        let _ = if *one_node {
            writeln!(out, "  {id}")
        } else {
            writeln!(out, "  {id}  {total} files")
        };
    }
    if shown < groups.len() {
        let _ = writeln!(
            out,
            "  and {} more packages (--all lists them)",
            groups.len() - shown
        );
    }
    if all {
        out.push_str("every file and package that mentions it:\n");
        for &node in cited_by {
            let _ = writeln!(out, "  {}", g.nodes[node].id);
        }
    }
}

/// `path` is what the caller asked about, which may be a directory that is no node itself.
pub fn impact_text(g: &Graph, path: &str, impact: &Impact, all: bool) -> String {
    let mut out = match impact.targets[..] {
        [one] => format!("{} ({})\n", g.nodes[one].id, g.nodes[one].title),
        _ => format!("{path} ({} files and packages)\n", impact.targets.len()),
    };
    let users = impact.direct.len() + impact.indirect.len();
    // A specification entry is mentioned, never imported.
    let entries_only = impact
        .targets
        .iter()
        .all(|&t| g.nodes[t].kind == Kind::Spec);
    if users == 0 && entries_only {
        if impact.cited_by.is_empty() {
            out.push_str("no code or document mentions it\n");
        }
    } else if users == 0
        && impact
            .targets
            .iter()
            .all(|&t| g.nodes[t].kind == Kind::Column)
    {
        out.push_str("no query or function names it\n");
    } else if users == 0 {
        out.push_str("no code outside it imports it\n");
    } else {
        // Counted by package, so a package with hundreds of files is one line.
        let mut groups: BTreeMap<(String, bool), (usize, usize)> = BTreeMap::new();
        for &node in &impact.direct {
            let count = groups.entry(g.group_of(node)).or_default();
            *count = (count.0 + 1, count.1 + 1);
        }
        for &node in &impact.indirect {
            groups.entry(g.group_of(node)).or_default().0 += 1;
        }
        let mut groups: Vec<((String, bool), (usize, usize))> = groups.into_iter().collect();
        groups.sort_by(|a, b| (b.1 .1, b.1 .0).cmp(&(a.1 .1, a.1 .0)).then(a.0.cmp(&b.0)));
        let _ = writeln!(
            out,
            "used by {users} files and packages, {} of them directly, in {} packages:",
            impact.direct.len(),
            groups.len()
        );
        let shown = if all {
            groups.len()
        } else {
            USERS_SHOWN.min(groups.len())
        };
        for ((id, one_node), (total, direct)) in &groups[..shown] {
            // A Go package is one node; a Dart package or a directory is counted by its files.
            let _ = if *one_node {
                writeln!(out, "  {id}{}", if *direct > 0 { "  directly" } else { "" })
            } else {
                writeln!(out, "  {id}  {total} files, {direct} directly")
            };
        }
        if shown < groups.len() {
            let _ = writeln!(
                out,
                "  and {} more packages (--all lists them)",
                groups.len() - shown
            );
        }
        if all {
            out.push_str("every file and package that uses it:\n");
            for (nodes, how) in [(&impact.direct, "  directly"), (&impact.indirect, "")] {
                for &node in nodes {
                    let _ = writeln!(out, "  {}{how}", g.nodes[node].id);
                }
            }
        }
    }
    maybe_lines(&mut out, g, impact, all);
    cited_by_lines(&mut out, g, &impact.cited_by, all);
    if !impact.cites.is_empty() {
        let shown = if all {
            impact.cites.len()
        } else {
            USERS_SHOWN.min(impact.cites.len())
        };
        out.push_str("mentions:\n");
        for &entry in &impact.cites[..shown] {
            let _ = writeln!(out, "  {} ({})", g.nodes[entry].id, g.nodes[entry].title);
        }
        if shown < impact.cites.len() {
            let _ = writeln!(
                out,
                "  and {} more (--all lists them)",
                impact.cites.len() - shown
            );
        }
    }
    task_lines(
        &mut out,
        g,
        "open tasks that mention it:",
        &impact.tasks_citing,
        all,
    );
    task_lines(
        &mut out,
        g,
        "open tasks that may change it:",
        &impact.tasks_on_targets,
        all,
    );
    task_lines(
        &mut out,
        g,
        "open tasks that may change code using it:",
        &impact.tasks_on_users,
        all,
    );
    let no_task = impact.tasks_on_targets.is_empty()
        && impact.tasks_on_users.is_empty()
        && impact.tasks_citing.is_empty();
    if g.source == NOT_READ {
        out.push_str("open tasks are not listed, because the tasks could not be read\n");
    } else if no_task {
        out.push_str("no open task names it or the code using it\n");
    }
    out
}

pub fn impact_json(g: &Graph, path: &str, impact: &Impact) -> Value {
    let tasks = |nodes: &[usize]| nodes.iter().map(|&n| node_json(g, n)).collect::<Vec<_>>();
    json!({
        "path": path,
        "tasks_read": g.source != NOT_READ,
        "targets": ids(g, &impact.targets),
        "direct": ids(g, &impact.direct),
        "indirect": ids(g, &impact.indirect),
        "maybe": ids(g, &impact.maybe),
        "maybe_indirect": ids(g, &impact.maybe_indirect),
        "tasks_on_targets": tasks(&impact.tasks_on_targets),
        "tasks_on_users": tasks(&impact.tasks_on_users),
        "mentioned_by": ids(g, &impact.cited_by),
        "tasks_mentioning": tasks(&impact.tasks_citing),
        "mentions": ids(g, &impact.cites),
    })
}

pub fn deps_text(g: &Graph, start: usize, tree: &[TreeLine], roots: &[usize]) -> String {
    let mut out = format!("{}\n", label(g, start));
    if !g.nodes[start].open {
        out.push_str("closed: it waits on nothing\n");
        return out;
    }
    if tree.is_empty() {
        out.push_str("waits on nothing open: it can start now\n");
        return out;
    }
    out.push_str("waits on:\n");
    for line in tree {
        // A node met again is named by its id alone: its title and chain are already above.
        let indent = "  ".repeat(line.depth);
        if line.seen {
            let _ = writeln!(out, "{indent}{} (listed above)", g.nodes[line.node].id);
        } else {
            let _ = writeln!(out, "{indent}{}", label(g, line.node));
        }
    }
    let (external, ready): (Vec<usize>, Vec<usize>) = roots
        .iter()
        .partition(|&&n| g.nodes[n].kind == Kind::External);
    if !external.is_empty() {
        out.push_str("root causes outside the project:\n");
        for n in external {
            let _ = writeln!(out, "  {}", label(g, n));
        }
    }
    if !ready.is_empty() {
        out.push_str("tasks in the chain that can start now:\n");
        for n in ready {
            let _ = writeln!(out, "  {}", label(g, n));
        }
    }
    out
}

pub fn deps_json(g: &Graph, start: usize, tree: &[TreeLine], roots: &[usize]) -> Value {
    let tree: Vec<Value> = tree
        .iter()
        .map(|l| json!({ "depth": l.depth, "id": g.nodes[l.node].id, "listed_above": l.seen }))
        .collect();
    json!({
        "node": node_json(g, start),
        "waits_on": tree,
        "roots": roots.iter().map(|&n| node_json(g, n)).collect::<Vec<_>>(),
    })
}

pub fn blocks_text(g: &Graph, start: usize, blocked: &Blocked) -> String {
    let mut out = format!("{}\n", label(g, start));
    let total = blocked.direct.len() + blocked.indirect.len();
    if total == 0 {
        out.push_str("no open task waits on it\n");
        return out;
    }
    let mut by_owner = BTreeMap::new();
    for &n in blocked.direct.iter().chain(&blocked.indirect) {
        let owner = g.nodes[n]
            .owner
            .clone()
            .unwrap_or_else(|| query::NO_OWNER.to_string());
        *by_owner.entry(owner).or_insert(0) += 1;
    }
    let _ = writeln!(
        out,
        "holds up {total} open tasks ({})",
        owners_text(&by_owner)
    );
    for (title, nodes) in [
        ("directly:", &blocked.direct),
        ("further down:", &blocked.indirect),
    ] {
        if nodes.is_empty() {
            continue;
        }
        let _ = writeln!(out, "{title}");
        for &n in nodes {
            let _ = writeln!(out, "  {}", label(g, n));
        }
    }
    out
}

pub fn blocks_json(g: &Graph, start: usize, blocked: &Blocked) -> Value {
    json!({
        "node": node_json(g, start),
        "direct": blocked.direct.iter().map(|&n| node_json(g, n)).collect::<Vec<_>>(),
        "indirect": blocked.indirect.iter().map(|&n| node_json(g, n)).collect::<Vec<_>>(),
    })
}

/// How many blockers the text answer lists unless the caller asks for all of them.
pub const BLOCKERS_SHOWN: usize = 10;

pub fn blockers_text(g: &Graph, report: &Blockers, all: bool) -> String {
    let mut out = String::new();
    let width = report
        .owners
        .keys()
        .map(|o| o.len())
        .max()
        .unwrap_or(5)
        .max(5);
    let _ = writeln!(
        out,
        "{:width$}  open  ready  held  behind a hold  behind open work",
        "owner"
    );
    for (owner, s) in &report.owners {
        let _ = writeln!(
            out,
            "{owner:width$}  {:4}  {:5}  {:4}  {:13}  {:16}",
            s.open, s.ready, s.held, s.behind_hold, s.behind_work
        );
    }
    if report.blockers.is_empty() {
        out.push_str("no external dependency holds up an open task\n");
        return out;
    }
    out.push_str("external dependencies, most open tasks held up first:\n");
    let shown = if all {
        report.blockers.len()
    } else {
        BLOCKERS_SHOWN.min(report.blockers.len())
    };
    for b in &report.blockers[..shown] {
        let _ = writeln!(
            out,
            "{:4}  {}\n      {}; named by {}",
            b.total,
            label(g, b.node),
            owners_text(&b.by_owner),
            ids(g, &b.held).join(", ")
        );
    }
    let rest = &report.blockers[shown..];
    if let Some(next) = rest.first() {
        let _ = writeln!(
            out,
            "and {} more, each holding up {} or fewer (--all lists them)",
            rest.len(),
            next.total
        );
    }
    out
}

pub fn blockers_json(g: &Graph, report: &Blockers) -> Value {
    let owners: BTreeMap<&String, Value> = report
        .owners
        .iter()
        .map(|(owner, s)| {
            let stats = json!({
                "open": s.open, "ready": s.ready, "held": s.held,
                "behind_hold": s.behind_hold, "behind_work": s.behind_work,
            });
            (owner, stats)
        })
        .collect();
    let blockers: Vec<Value> = report
        .blockers
        .iter()
        .map(|b| {
            json!({
                "node": node_json(g, b.node),
                "total": b.total,
                "by_owner": b.by_owner,
                "named_by": ids(g, &b.held),
            })
        })
        .collect();
    json!({ "owners": owners, "blockers": blockers })
}
