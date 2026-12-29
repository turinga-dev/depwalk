//! The snapshot written to disk and the graph held in memory.
//!
//! A snapshot has two stages, because they go stale for different reasons: the task stage
//! when an issue changes on GitHub, the code stage when a file changes in the checkout.
//! Each is rebuilt alone, and [`Graph::new`] joins them.

use crate::typescript::is_script;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;

/// Raised when the snapshot layout changes, so an old file is rebuilt instead of misread.
pub const SNAPSHOT_VERSION: u32 = 5;

/// The source of a graph whose tasks could not be read.
pub const NOT_READ: &str = "not read";

pub const GO_PACKAGE: &str = "go package";
pub const DART_PACKAGE: &str = "dart package";
pub const DART_FILE: &str = "dart file";
pub const TS_PACKAGE: &str = "typescript package";
pub const TS_FILE: &str = "typescript file";
pub const PROTO_FILE: &str = "proto file";
pub const SQL_QUERY_FILE: &str = "sql query file";
pub const TABLE: &str = "table";
pub const VIEW: &str = "view";
pub const COLUMN: &str = "column";
pub const FUNCTION: &str = "function";
pub const DOCUMENT: &str = "document";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A unit of work the project tracks, such as a task issue.
    Task,
    /// Something outside the project that work waits on, such as an approval.
    External,
    /// A unit of code that others import as a whole, or that holds files: a directory.
    Package,
    /// A database table.
    Table,
    /// A column of a database table.
    Column,
    /// A function or procedure stored in the database.
    Function,
    /// An entry of a specification, such as a requirement or a screen.
    Spec,
    /// One source file.
    File,
}

impl Kind {
    pub fn is_code(self) -> bool {
        matches!(
            self,
            Kind::Package | Kind::File | Kind::Table | Kind::Column | Kind::Function | Kind::Spec
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    /// `#123` for a task, `hold:<key>` for an external dependency, and the path from the
    /// project root, with forward slashes, for code.
    pub id: String,
    pub kind: Kind,
    /// For code, what the node is: one of the `*_PACKAGE` and `*_FILE` names above.
    pub title: String,
    /// A closed task holds nothing back. Every other node is always open.
    pub open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Other names a query may find the node by, such as the calls a proto file declares.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// What the task readers found.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskStage {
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
    /// `(task, path)`: the paths each open task says it may change, as written. They are
    /// matched to code when the graph is joined, so a code rebuild needs no task rebuild.
    #[serde(default)]
    pub touches: Vec<(u32, String)>,
    /// `(task, id)`: what each open task mentions that looks like a specification entry.
    /// Joined to the entry, when there is one, like `touches`.
    #[serde(default)]
    pub cites: Vec<(u32, String)>,
}

/// What the code readers found.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodeStage {
    /// Changes when a scanned file or the code config changes.
    pub fingerprint: String,
    /// Sorted by id, so everything under a directory is one range.
    pub nodes: Vec<Node>,
    /// `(from, to)` as positions in `nodes`: `from` imports `to`.
    pub imports: Vec<(u32, u32)>,
    /// `(from, to)` as positions in `nodes`: `from` mentions the specification entry `to`.
    /// A mention is weaker than an import: it says the two belong together, not that one
    /// breaks when the other changes.
    #[serde(default)]
    pub cites: Vec<(u32, u32)>,
    /// `(from, to)` as positions in `nodes`: `from` uses columns of the table `to` without
    /// writing out which.
    #[serde(default)]
    pub whole: Vec<(u32, u32)>,
    pub warnings: Vec<String>,
}

/// The build output: plain lists that [`Graph`] indexes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub tasks: TaskStage,
    #[serde(default)]
    pub code: Option<CodeStage>,
}

impl TaskStage {
    /// Stands in when the tasks could not be read and the question is about code.
    pub fn not_read(now: u64) -> TaskStage {
        TaskStage {
            built_at: now,
            source: NOT_READ.to_string(),
            nodes: Vec::new(),
            edges: Vec::new(),
            aliases: BTreeMap::new(),
            warnings: Vec::new(),
            touches: Vec::new(),
            cites: Vec::new(),
        }
    }
}

impl Snapshot {
    pub fn new(tasks: TaskStage, code: Option<CodeStage>) -> Snapshot {
        Snapshot {
            version: SNAPSHOT_VERSION,
            tasks,
            code,
        }
    }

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

/// A path as node ids write it: forward slashes, no `./` in front, no `/` behind.
pub fn clean_path(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let path = path.trim_start_matches("./").trim_end_matches('/');
    if path.is_empty() { "." } else { path }.to_string()
}

/// A snapshot indexed for traversal in both directions of each kind of edge.
pub struct Graph {
    /// Task-stage nodes first, then code nodes sorted by id.
    pub nodes: Vec<Node>,
    /// `waits_on[n]`: the nodes `n` waits on.
    pub waits_on: Vec<Vec<usize>>,
    /// `waited_by[n]`: the nodes that wait on `n`.
    pub waited_by: Vec<Vec<usize>>,
    /// `imports[n]`: the code `n` imports.
    pub imports: Vec<Vec<usize>>,
    /// `imported_by[n]`: the code that imports `n`.
    pub imported_by: Vec<Vec<usize>>,
    /// `touched_by[n]`: the tasks that say they may change code node `n`.
    pub touched_by: Vec<Vec<usize>>,
    /// `cites[n]`: the specification entries `n` mentions.
    pub cites: Vec<Vec<usize>>,
    /// `cited_by[n]`: the code, documents and open tasks that mention entry `n`.
    pub cited_by: Vec<Vec<usize>>,
    /// `whole_by[n]`: the code that may use any column of table `n`.
    pub whole_by: Vec<Vec<usize>>,
    pub built_at: u64,
    pub source: String,
    pub warnings: Vec<String>,
    code: Range<usize>,
    index: HashMap<String, usize>,
    aliases: BTreeMap<String, String>,
}

impl Graph {
    pub fn new(snapshot: Snapshot) -> Graph {
        let Snapshot { tasks, code, .. } = snapshot;
        let first_code = tasks.nodes.len();
        let mut nodes = tasks.nodes;
        let mut warnings = tasks.warnings;
        let mut import_edges = Vec::new();
        let mut cite_edges = Vec::new();
        let mut whole_edges = Vec::new();
        if let Some(code) = code {
            nodes.extend(code.nodes);
            warnings.extend(code.warnings);
            import_edges = code.imports;
            cite_edges = code.cites;
            whole_edges = code.whole;
        }
        let count = nodes.len();
        let link = |edges: &[(u32, u32)], offset: usize| {
            let mut out = vec![Vec::new(); count];
            let mut back = vec![Vec::new(); count];
            for &(from, to) in edges {
                let (from, to) = (from as usize + offset, to as usize + offset);
                if from < count && to < count {
                    out[from].push(to);
                    back[to].push(from);
                }
            }
            (out, back)
        };
        let (waits_on, waited_by) = link(&tasks.edges, 0);
        let (imports, imported_by) = link(&import_edges, first_code);
        let (cites, cited_by) = link(&cite_edges, first_code);
        let (_, whole_by) = link(&whole_edges, first_code);
        let index = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let mut graph = Graph {
            nodes,
            waits_on,
            waited_by,
            imports,
            imported_by,
            touched_by: vec![Vec::new(); count],
            cites,
            cited_by,
            whole_by,
            built_at: tasks.built_at,
            source: tasks.source,
            warnings,
            code: first_code..count,
            index,
            aliases: tasks.aliases,
        };
        for (task, path) in tasks.touches {
            // A task may name a file it has yet to write: that still changes the package.
            let mut named = graph.code_at(&path);
            if named.is_empty() {
                named.extend(graph.package_holding(&clean_path(&path)));
            }
            for node in named {
                let by = &mut graph.touched_by[node];
                if !by.contains(&(task as usize)) {
                    by.push(task as usize);
                }
            }
        }
        for (task, id) in tasks.cites {
            let task = task as usize;
            let entry = graph.index.get(&id).copied();
            let entry = entry.filter(|&n| graph.nodes[n].kind == Kind::Spec);
            if let Some(entry) = entry.filter(|n| !graph.cites[task].contains(n)) {
                graph.cites[task].push(entry);
                graph.cited_by[entry].push(task);
            }
        }
        graph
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

    /// The code nodes a path names: the node itself and everything under it. A Go file is no
    /// node, so it names its package. Anything else that is not in the graph names nothing.
    pub fn code_at(&self, path: &str) -> Vec<usize> {
        let path = clean_path(path);
        let code = &self.nodes[self.code.clone()];
        if path == "." {
            return self.code.clone().collect();
        }
        // Ids are sorted, so everything under the directory is one run. The node itself is
        // looked up apart from it: `a-b` sorts between `a` and `a/`.
        let under = format!("{path}/");
        let start = code.partition_point(|n| n.id.as_str() < under.as_str());
        let run = code[start..]
            .iter()
            .take_while(|n| n.id.starts_with(&under))
            .count();
        let itself = self
            .index
            .get(&path)
            .copied()
            .filter(|n| self.code.contains(n));
        let mut found: Vec<usize> = itself
            .into_iter()
            .chain(self.code.start + start..self.code.start + start + run)
            .collect();
        if found.is_empty() && path.ends_with(".go") {
            let package = self.package_holding(&path);
            found.extend(package.filter(|&n| self.nodes[n].title == GO_PACKAGE));
        }
        found
    }

    /// The package a Go, Dart or TypeScript path sits in. A Go package holds only the `.go` files
    /// directly in its directory; a Dart package holds everything beneath it that is a
    /// `.dart` file or a directory, and a TypeScript package its code in the same way. Any
    /// other path sits in no package.
    fn package_holding(&self, path: &str) -> Option<usize> {
        let mut parents = path.rmatch_indices('/').map(|(at, _)| &path[..at]);
        let direct = parents.next()?;
        let is = |dir: &str, title: &str| {
            self.index
                .get(dir)
                .copied()
                .filter(|&n| self.nodes[n].title == title)
        };
        let name = &path[direct.len() + 1..];
        if name.ends_with(".go") {
            return is(direct, GO_PACKAGE);
        }
        let script = is_script(name);
        if script || name.ends_with(".dart") || !name.contains('.') {
            let holds = |dir: &str| {
                let dart = is(dir, DART_PACKAGE).filter(|_| !script);
                dart.or_else(|| is(dir, TS_PACKAGE).filter(|_| !name.ends_with(".dart")))
            };
            return holds(direct)
                .or_else(|| parents.find_map(holds))
                .or_else(|| holds(".").filter(|_| name.contains('.')));
        }
        None
    }

    /// What a code node is counted under in an answer, and whether that is a single node: a
    /// Go package is itself, a Dart or TypeScript file its package, and any other file its directory.
    pub fn group_of(&self, node: usize) -> (String, bool) {
        let n = &self.nodes[node];
        if n.kind != Kind::File {
            return (n.id.clone(), n.title == GO_PACKAGE);
        }
        let holding = Some(&n.title).filter(|t| *t == DART_FILE || *t == TS_FILE);
        let package = holding.and_then(|_| self.package_holding(&n.id));
        let directory = || {
            n.id.rsplit_once('/')
                .map_or(".", |(dir, _)| dir)
                .to_string()
        };
        (
            package.map_or_else(directory, |p| self.nodes[p].id.clone()),
            false,
        )
    }

    /// The nodes that carry a label: `Service`, `Service.Call`, or `Call` alone.
    pub fn labelled(&self, name: &str) -> Vec<usize> {
        let call = format!(".{name}");
        let carries = |n: &Node| n.labels.iter().any(|l| l == name || l.ends_with(&call));
        (0..self.nodes.len())
            .filter(|&i| carries(&self.nodes[i]))
            .collect()
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.nodes.iter().filter(|n| n.kind == kind).count()
    }

    pub fn code_count(&self) -> usize {
        self.code.len()
    }
}
