//! The snapshot written to disk and the graph held in memory.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Raised when the snapshot layout changes, so an old file is rebuilt instead of misread.
pub const SNAPSHOT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A unit of work the project tracks, such as a task issue.
    Task,
    /// Something outside the project that work waits on, such as an approval.
    External,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    /// `#123` for a task, `hold:<key>` for an external dependency.
    pub id: String,
    pub kind: Kind,
    pub title: String,
    /// A closed task holds nothing back. An external node is always open.
    pub open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// The build output. It is a plain list of nodes and edges; [`Graph`] indexes it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    /// Seconds since the Unix epoch.
    pub built_at: u64,
    pub source: String,
    pub nodes: Vec<Node>,
    /// `(from, to)` as positions in `nodes`: `from` waits on `to`.
    pub edges: Vec<(u32, u32)>,
    /// Other names for a node, such as `T-189` for `#1021`.
    pub aliases: BTreeMap<String, String>,
    /// What the readers could not turn into a node or an edge.
    pub warnings: Vec<String>,
}

impl Snapshot {
    pub fn load(path: &Path) -> Result<Snapshot, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let snapshot: Snapshot =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if snapshot.version != SNAPSHOT_VERSION {
            return Err(format!(
                "{}: snapshot version {} is not {SNAPSHOT_VERSION}",
                path.display(),
                snapshot.version
            ));
        }
        Ok(snapshot)
    }

    /// Writes to a temporary file first, so a reader never sees half a snapshot.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// A snapshot indexed for traversal in both directions.
pub struct Graph {
    pub nodes: Vec<Node>,
    /// `waits_on[n]`: the nodes `n` waits on.
    pub waits_on: Vec<Vec<usize>>,
    /// `waited_by[n]`: the nodes that wait on `n`.
    pub waited_by: Vec<Vec<usize>>,
    pub built_at: u64,
    pub source: String,
    pub warnings: Vec<String>,
    index: HashMap<String, usize>,
    aliases: BTreeMap<String, String>,
}

impl Graph {
    pub fn new(snapshot: Snapshot) -> Graph {
        let count = snapshot.nodes.len();
        let mut waits_on = vec![Vec::new(); count];
        let mut waited_by = vec![Vec::new(); count];
        for &(from, to) in &snapshot.edges {
            let (from, to) = (from as usize, to as usize);
            if from < count && to < count {
                waits_on[from].push(to);
                waited_by[to].push(from);
            }
        }
        let index = snapshot
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        Graph {
            nodes: snapshot.nodes,
            waits_on,
            waited_by,
            built_at: snapshot.built_at,
            source: snapshot.source,
            warnings: snapshot.warnings,
            index,
            aliases: snapshot.aliases,
        }
    }

    /// Finds a node by what a person would type: `#12`, `12`, an alias, `hold:key` or `key`.
    pub fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        let by_id = |id: &str| self.index.get(id).copied();
        by_id(name)
            .or_else(|| self.aliases.get(name).and_then(|id| by_id(id)))
            .or_else(|| by_id(&format!("#{name}")))
            .or_else(|| by_id(&format!("hold:{name}")))
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.nodes.iter().filter(|n| n.kind == kind).count()
    }
}
