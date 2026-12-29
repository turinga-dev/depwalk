//! Questions answered on an in-memory graph. Nothing here reads a file or a network.
//!
//! Only open nodes hold work back, so every walk stops at a closed task.

use crate::graph::{Graph, Kind};
use std::collections::BTreeMap;

/// One line of a dependency tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeLine {
    pub depth: usize,
    pub node: usize,
    /// The node's own dependencies were listed earlier in the tree and are not repeated.
    pub seen: bool,
}

fn open_waits(g: &Graph, node: usize) -> impl Iterator<Item = usize> + '_ {
    g.waits_on[node]
        .iter()
        .copied()
        .filter(|&d| g.nodes[d].open)
}

/// Everything `start` waits on, as a tree in the order the source names it.
pub fn deps_tree(g: &Graph, start: usize) -> Vec<TreeLine> {
    let mut lines = Vec::new();
    let mut expanded = vec![false; g.nodes.len()];
    expanded[start] = true;
    // Depth-first with an explicit stack, so a long chain cannot overflow the call stack.
    let mut stack: Vec<(usize, usize)> = open_waits(g, start).map(|d| (1, d)).collect();
    stack.reverse();
    while let Some((depth, node)) = stack.pop() {
        let seen = expanded[node];
        lines.push(TreeLine { depth, node, seen });
        if seen {
            continue;
        }
        expanded[node] = true;
        let at = stack.len();
        stack.extend(open_waits(g, node).map(|d| (depth + 1, d)));
        stack[at..].reverse();
    }
    lines
}

/// The ends of the chains under `start`: open nodes that wait on nothing themselves.
/// An external node here is the root cause; a task here is work that can start now.
pub fn roots(g: &Graph, start: usize) -> Vec<usize> {
    let mut found: Vec<usize> = closure(g, start, Direction::WaitsOn)
        .into_iter()
        .filter(|&n| open_waits(g, n).next().is_none())
        .collect();
    found.sort_by_key(|&n| (g.nodes[n].kind != Kind::External, n));
    found
}

#[derive(Clone, Copy)]
enum Direction {
    WaitsOn,
    WaitedBy,
}

/// Every open node reachable from `start`, without `start` itself, nearest first.
fn closure(g: &Graph, start: usize, direction: Direction) -> Vec<usize> {
    let mut seen = vec![false; g.nodes.len()];
    seen[start] = true;
    let mut order = Vec::new();
    let mut queue = std::collections::VecDeque::from([start]);
    while let Some(node) = queue.pop_front() {
        let next = match direction {
            Direction::WaitsOn => &g.waits_on[node],
            Direction::WaitedBy => &g.waited_by[node],
        };
        for &n in next {
            if g.nodes[n].open && !seen[n] {
                seen[n] = true;
                order.push(n);
                queue.push_back(n);
            }
        }
    }
    order
}

/// The open tasks that wait on `start`: those that name it, then those further down.
pub struct Blocked {
    pub direct: Vec<usize>,
    pub indirect: Vec<usize>,
}

pub fn blocks(g: &Graph, start: usize) -> Blocked {
    let is_direct = |n: &usize| g.waited_by[start].contains(n);
    let (mut direct, mut indirect): (Vec<usize>, Vec<usize>) =
        closure(g, start, Direction::WaitedBy)
            .into_iter()
            .partition(is_direct);
    direct.sort_unstable();
    indirect.sort_unstable();
    Blocked { direct, indirect }
}

/// Where one owner's open tasks stand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnerStats {
    pub open: usize,
    /// Waits on nothing: can start now.
    pub ready: usize,
    /// Names an external dependency itself.
    pub held: usize,
    /// Not held itself, but something it waits on is.
    pub behind_hold: usize,
    /// Waits only on other open tasks.
    pub behind_work: usize,
}

/// An external dependency and the open tasks it holds up.
#[derive(Clone, Debug)]
pub struct Blocker {
    pub node: usize,
    /// The tasks that name it.
    pub held: Vec<usize>,
    /// Every open task behind it, the held ones included.
    pub total: usize,
    pub by_owner: BTreeMap<String, usize>,
}

pub struct Blockers {
    pub owners: BTreeMap<String, OwnerStats>,
    /// Most tasks held up first.
    pub blockers: Vec<Blocker>,
}

pub const NO_OWNER: &str = "no owner";

fn owner_of(g: &Graph, node: usize) -> String {
    g.nodes[node]
        .owner
        .clone()
        .unwrap_or_else(|| NO_OWNER.to_string())
}

/// `owner` narrows the blocker counts to one owner's tasks; the owner table is unchanged.
pub fn blockers(g: &Graph, owner: Option<&str>) -> Blockers {
    let mut owners: BTreeMap<String, OwnerStats> = BTreeMap::new();
    for (i, node) in g.nodes.iter().enumerate() {
        if node.kind != Kind::Task || !node.open {
            continue;
        }
        let stats = owners.entry(owner_of(g, i)).or_default();
        stats.open += 1;
        let is_external = |&n: &usize| g.nodes[n].kind == Kind::External;
        if open_waits(g, i).next().is_none() {
            stats.ready += 1;
        } else if open_waits(g, i).any(|n| is_external(&n)) {
            stats.held += 1;
        } else if closure(g, i, Direction::WaitsOn).iter().any(is_external) {
            stats.behind_hold += 1;
        } else {
            stats.behind_work += 1;
        }
    }

    let mut list = Vec::new();
    for (i, node) in g.nodes.iter().enumerate() {
        if node.kind != Kind::External {
            continue;
        }
        let behind: Vec<usize> = closure(g, i, Direction::WaitedBy)
            .into_iter()
            .filter(|&n| owner.is_none_or(|o| owner_of(g, n) == o))
            .collect();
        if behind.is_empty() {
            continue;
        }
        let mut by_owner = BTreeMap::new();
        for &n in &behind {
            *by_owner.entry(owner_of(g, n)).or_insert(0) += 1;
        }
        let mut held: Vec<usize> = g.waited_by[i]
            .iter()
            .copied()
            .filter(|&n| g.nodes[n].open)
            .collect();
        held.sort_unstable();
        list.push(Blocker {
            node: i,
            held,
            total: behind.len(),
            by_owner,
        });
    }
    list.sort_by(|a, b| b.total.cmp(&a.total).then(a.node.cmp(&b.node)));
    Blockers {
        owners,
        blockers: list,
    }
}

/// What a change to some code reaches.
pub struct Impact {
    /// The code asked about: one node, or everything under a directory.
    pub targets: Vec<usize>,
    /// Code outside the targets that imports one of them.
    pub direct: Vec<usize>,
    /// Code that reaches the targets only through other code.
    pub indirect: Vec<usize>,
    /// Code whose queries use the table of a target column and do not write out which
    /// columns, so they may use it. None of it is in `direct` or `indirect`.
    pub maybe: Vec<usize>,
    /// Code that reaches the targets only through `maybe`.
    pub maybe_indirect: Vec<usize>,
    /// Open tasks that say they may change a target.
    pub tasks_on_targets: Vec<usize>,
    /// Open tasks that say they may change code that uses a target, and no target itself.
    pub tasks_on_users: Vec<usize>,
    /// Code and documents that mention a target. One step only: a mention says the two
    /// belong together, so what uses the code that mentions it is not followed.
    pub cited_by: Vec<usize>,
    /// Open tasks that mention a target.
    pub tasks_citing: Vec<usize>,
    /// The specification entries the targets mention.
    pub cites: Vec<usize>,
}

pub fn impact(g: &Graph, targets: &[usize]) -> Impact {
    let mut seen = vec![false; g.nodes.len()];
    for &target in targets {
        seen[target] = true;
    }
    let mut direct = Vec::new();
    let mut indirect = Vec::new();
    let mut queue: std::collections::VecDeque<(usize, bool)> =
        targets.iter().map(|&t| (t, true)).collect();
    while let Some((node, is_target)) = queue.pop_front() {
        for &user in &g.imported_by[node] {
            if !seen[user] {
                seen[user] = true;
                if is_target {
                    &mut direct
                } else {
                    &mut indirect
                }
                .push(user);
                queue.push_back((user, false));
            }
        }
    }
    let mut maybe = Vec::new();
    for &target in targets {
        let id = g.nodes[target].id.strip_prefix("column:");
        let table = id.and_then(|id| id.split_once('.')).map(|(table, _)| table);
        let table = table.and_then(|t| g.find(&format!("table:{t}")));
        for &user in table.map_or(&[][..], |t| &g.whole_by[t]) {
            if !seen[user] {
                seen[user] = true;
                maybe.push(user);
            }
        }
    }
    let mut maybe_indirect = Vec::new();
    let mut next = maybe.clone();
    while let Some(node) = next.pop() {
        for &user in &g.imported_by[node] {
            if !seen[user] {
                seen[user] = true;
                maybe_indirect.push(user);
                next.push(user);
            }
        }
    }
    for list in [&mut direct, &mut indirect, &mut maybe, &mut maybe_indirect] {
        list.sort_unstable();
    }

    let open_tasks = |nodes: &mut dyn Iterator<Item = usize>| {
        let mut tasks: Vec<usize> = nodes
            .flat_map(|n| g.touched_by[n].iter().copied())
            .filter(|&t| g.nodes[t].open)
            .collect();
        tasks.sort_unstable();
        tasks.dedup();
        tasks
    };
    let tasks_on_targets = open_tasks(&mut targets.iter().copied());
    let mut tasks_on_users = {
        let users = direct.iter().chain(&indirect);
        open_tasks(&mut users.chain(&maybe).chain(&maybe_indirect).copied())
    };
    tasks_on_users.retain(|t| !tasks_on_targets.contains(t));

    let is_target = |n: &usize| targets.contains(n);
    let neighbours = |edges: &[Vec<usize>]| {
        let mut all: Vec<usize> = targets
            .iter()
            .flat_map(|&t| edges[t].iter().copied())
            .collect();
        all.sort_unstable();
        all.dedup();
        all.retain(|n| !is_target(n));
        all
    };
    let (tasks_citing, cited_by): (Vec<usize>, Vec<usize>) = neighbours(&g.cited_by)
        .into_iter()
        .partition(|&n| g.nodes[n].kind == Kind::Task);
    let tasks_citing = tasks_citing
        .into_iter()
        .filter(|&t| g.nodes[t].open)
        .collect();
    let cites = neighbours(&g.cites);
    Impact {
        targets: targets.to_vec(),
        direct,
        indirect,
        maybe,
        maybe_indirect,
        tasks_on_targets,
        tasks_on_users,
        cited_by,
        tasks_citing,
        cites,
    }
}
