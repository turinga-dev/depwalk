//! Turns source files into code nodes and import edges, at package and file level.
//!
//! An import is written in the source or it is not, so every edge here is exact. The readers
//! never run a compiler, and most look only at the import section at the top of a file.
//!
//! - Go: a directory with `.go` files is a package node. An import of a path inside the
//!   module (from `go.mod`) is an edge between packages.
//! - Dart: a directory with `pubspec.yaml` is a package node and each `.dart` file beneath it
//!   is a file node. An `import`, `export` or `part` of a file in the checkout is an edge
//!   between files.
//! - TypeScript: a directory with `package.json` is a package node and each script beneath it
//!   is a file node. An import of a file in the checkout is an edge to that file, and to the
//!   files whose names it passes on. See [`crate::typescript`].

use crate::columns::{columns_used, table_unknown, Uses};
use crate::config::{Cite, Code, Config, Language, Sql};
use crate::graph::{
    clean_path, CodeStage, Kind, Node, COLUMN, DART_FILE, DART_PACKAGE, DOCUMENT, FUNCTION,
    GO_PACKAGE, PROTO_FILE, SQL_QUERY_FILE, TABLE, TS_FILE, TS_PACKAGE, VIEW,
};
use crate::typescript::{self, Files, Modules, Outline, Target};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// How many imports of missing files are listed before the rest are only counted.
const MISSING_SHOWN: usize = 10;

struct Source {
    /// From the project root, with forward slashes.
    path: String,
    file: PathBuf,
    size: u64,
    modified: u128,
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    if dir == "." {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

pub(crate) fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(dir, _)| dir)
}

/// Every file under `dir` the readers of `entry` care about, in a fixed order. A directory
/// that starts another Go module is left to its own `[[code]]` entry.
fn walk(entry: &Code, root: &Path, dir: &str, out: &mut Vec<Source>) -> Result<(), String> {
    let here = if dir == "." {
        root.to_path_buf()
    } else {
        root.join(dir)
    };
    let listing = std::fs::read_dir(&here).map_err(|e| format!("{}: {e}", here.display()))?;
    let mut entries: Vec<_> = listing.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for item in entries {
        let name = item.file_name().to_string_lossy().into_owned();
        let Ok(kind) = item.file_type() else { continue };
        let path = join(dir, &name);
        if kind.is_dir() {
            let skipped = name.starts_with('.') || entry.exclude.contains(&name);
            let other_module = entry.language == Language::Go
                && clean_path(&entry.path) != path
                && item.path().join("go.mod").is_file();
            if !skipped && !other_module {
                walk(entry, root, &path, out)?;
            }
        } else if kind.is_file() && wanted(entry.language, &name) {
            let meta = item.metadata().map_err(|e| format!("{path}: {e}"))?;
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            out.push(Source {
                path,
                file: item.path(),
                size: meta.len(),
                modified,
            });
        }
    }
    Ok(())
}

fn wanted(language: Language, name: &str) -> bool {
    match language {
        Language::Go => name.ends_with(".go") || name == "go.mod",
        Language::Dart => name.ends_with(".dart") || name == "pubspec.yaml",
        Language::Typescript => typescript::is_script(name) || typescript::is_manifest(name),
        Language::Proto => name.ends_with(".proto"),
        Language::Sql => name.ends_with(".sql"),
        Language::Markdown => name.ends_with(".md"),
    }
}

/// How a generated file names the file it was made from, such as `// source: a/b.proto`.
struct Headers {
    patterns: Vec<Regex>,
    roots: Vec<String>,
    lines: usize,
}

impl Headers {
    fn new(config: &Config) -> Result<Headers, String> {
        let patterns = config
            .generated
            .header_patterns
            .iter()
            .map(|p| Regex::new(p).map_err(|e| format!("generated.header_patterns: {e}")))
            .collect::<Result<_, _>>()?;
        Ok(Headers {
            patterns,
            roots: config.generated.roots.clone(),
            lines: config.generated.header_lines,
        })
    }

    /// The path a file's header names, as written.
    fn source_of<'a>(&self, text: &'a str) -> Option<&'a str> {
        text.lines().take(self.lines).find_map(|line| {
            let found = self.patterns.iter().find_map(|p| p.captures(line))?;
            Some(found.get(1)?.as_str())
        })
    }

    /// Where a header's path may be: under each root in turn, with `{dir}` standing for the
    /// directory of the generated file.
    fn candidates(&self, dir: &str, named: &str) -> Vec<String> {
        self.roots
            .iter()
            .filter_map(|root| resolve(".", &format!("{}/{named}", root.replace("{dir}", dir))))
            .collect()
    }
}

fn sources(entry: &Code, root: &Path) -> Result<Vec<Source>, String> {
    let mut out = Vec::new();
    walk(entry, root, &clean_path(&entry.path), &mut out)?;
    Ok(out)
}

fn fnv64(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash = (*hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
}

/// Changes when a scanned file is added, removed, resized or rewritten, when the code
/// config changes, or when depwalk itself does. `None` when no code is configured.
pub fn fingerprint(config: &Config, root: &Path) -> Result<Option<String>, String> {
    let entries = entries(config);
    if entries.is_empty() {
        return Ok(None);
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    fnv64(&mut hash, env!("CARGO_PKG_VERSION").as_bytes());
    fnv64(
        &mut hash,
        format!("{:?}{:?}{:?}", config.generated, config.sql, config.cite).as_bytes(),
    );
    for entry in &entries {
        fnv64(&mut hash, format!("{entry:?}").as_bytes());
        for source in sources(entry, root)? {
            fnv64(&mut hash, source.path.as_bytes());
            fnv64(&mut hash, &source.size.to_le_bytes());
            fnv64(&mut hash, &source.modified.to_le_bytes());
        }
    }
    Ok(Some(format!("{hash:016x}")))
}

#[derive(Default)]
struct Found {
    nodes: BTreeMap<String, Node>,
    /// By id, so the edges survive the sort that numbers the nodes.
    imports: BTreeSet<(String, String)>,
    /// `(node, specification entry)`: the node mentions the entry.
    cites: BTreeSet<(String, String)>,
    /// `(node, table)`: the node uses columns of the table without writing out which.
    whole: BTreeSet<(String, String)>,
    /// Code with a query whose table is not written in the source.
    unknown: BTreeSet<String>,
    missing: Vec<String>,
    /// Mentions of entries that no document defines, one line per id.
    undefined: Vec<String>,
    /// `(node, text)`: strings of code that may be SQL.
    texts: Vec<(String, String)>,
    /// `(node, directory of the file, path its header names)`, joined to a node once every
    /// entry is read, since the source may be read after the file generated from it.
    made_from: Vec<(String, String, String)>,
}

impl Found {
    fn node(&mut self, id: &str, kind: Kind, title: &str) -> &mut Node {
        self.nodes.entry(id.to_string()).or_insert_with(|| Node {
            id: id.to_string(),
            kind,
            title: title.to_string(),
            open: true,
            owner: None,
            labels: Vec::new(),
        })
    }

    /// Reads what every kind of source file may carry, whatever its language.
    fn note(&mut self, headers: &Headers, node: &str, file: &str, text: &str) {
        if let Some(named) = headers.source_of(text) {
            self.made_from.push((
                node.to_string(),
                parent(file).to_string(),
                named.to_string(),
            ));
        }
    }

    fn import(&mut self, from: &str, to: &str) {
        if from != to {
            self.imports.insert((from.to_string(), to.to_string()));
        }
    }
}

/// Everything to walk: the `[[code]]` entries, then the SQL directories as entries of
/// their own, then the documents.
fn entries(config: &Config) -> Vec<Code> {
    let sql = config.sql.migrations.iter().chain(&config.sql.queries);
    let sql = sql.map(|path| Code {
        language: Language::Sql,
        path: path.clone(),
        exclude: Vec::new(),
    });
    let documents = config.cite.documents.iter().map(|path| Code {
        language: Language::Markdown,
        path: path.clone(),
        exclude: config.cite.exclude.clone(),
    });
    config
        .code
        .iter()
        .cloned()
        .chain(sql)
        .chain(documents)
        .collect()
}

fn read(source: &Source) -> Result<String, String> {
    let bytes = std::fs::read(&source.file).map_err(|e| format!("{}: {e}", source.path))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The documents `find` searches, each with its path and text, in a fixed order.
pub fn documents(config: &Config, root: &Path) -> Result<Vec<(String, String)>, String> {
    let (paths, exclude) = if config.find.paths.is_empty() {
        (&config.cite.documents, &config.cite.exclude)
    } else {
        (&config.find.paths, &config.find.exclude)
    };
    let mut found: Vec<(String, String)> = Vec::new();
    for path in paths {
        let clean = clean_path(path);
        let file = root.join(&clean);
        if file.is_file() {
            let bytes = std::fs::read(&file).map_err(|e| format!("{clean}: {e}"))?;
            found.push((clean, String::from_utf8_lossy(&bytes).into_owned()));
            continue;
        }
        let entry = Code {
            language: Language::Markdown,
            path: path.clone(),
            exclude: exclude.clone(),
        };
        for source in sources(&entry, root)? {
            let text = read(&source)?;
            found.push((source.path, text));
        }
    }
    Ok(found)
}

/// Reads every configured language. `None` when no code is configured.
pub fn scan(config: &Config, root: &Path) -> Result<Option<CodeStage>, String> {
    let Some(fingerprint) = fingerprint(config, root)? else {
        return Ok(None);
    };
    let headers = Headers::new(config)?;
    let mut found = Found::default();
    let entries = entries(config);
    let mut read_by = Vec::new();
    for entry in &entries {
        read_by.push((entry, sources(entry, root)?));
    }
    // By path, since two entries may hold the same file: a migration directory may sit
    // inside a query directory.
    let mut sql: BTreeMap<&str, &Source> = BTreeMap::new();
    let mut every: BTreeMap<&str, &Source> = BTreeMap::new();
    for (entry, sources) in &read_by {
        match entry.language {
            Language::Go => scan_go(entry, sources, &headers, &mut found)?,
            Language::Dart => scan_dart(sources, &headers, &mut found)?,
            Language::Typescript => scan_typescript(sources, &headers, &mut found)?,
            Language::Proto => scan_proto(entry, sources, &mut found)?,
            Language::Sql => sql.extend(sources.iter().map(|s| (s.path.as_str(), s))),
            Language::Markdown => {}
        }
        every.extend(sources.iter().map(|s| (s.path.as_str(), s)));
    }
    scan_sql(&config.sql, sql.into_values().collect(), &mut found)?;
    scan_cites(&config.cite, &every, &headers, &mut found)?;
    // A header naming a file outside the checkout, such as a library's proto, joins nothing.
    for (node, dir, named) in std::mem::take(&mut found.made_from) {
        let source = headers
            .candidates(&dir, &named)
            .into_iter()
            .find(|c| found.nodes.contains_key(c));
        if let Some(source) = source {
            found.import(&node, &source);
        }
    }

    let nodes: Vec<Node> = found.nodes.into_values().collect();
    let position = |id: &str| nodes.binary_search_by(|n| n.id.as_str().cmp(id)).ok();
    let numbered = |edges: &BTreeSet<(String, String)>| {
        edges
            .iter()
            .filter_map(|(from, to)| Some((position(from)? as u32, position(to)? as u32)))
            .collect()
    };
    let (imports, cites) = (numbered(&found.imports), numbered(&found.cites));
    let whole = numbered(&found.whole);
    let mut warnings: Vec<String> = found.missing.iter().take(MISSING_SHOWN).cloned().collect();
    if found.missing.len() > MISSING_SHOWN {
        warnings.push(format!(
            "and {} more imports of files that are not in the checkout",
            found.missing.len() - MISSING_SHOWN
        ));
    }
    warnings.extend(found.undefined.iter().take(MISSING_SHOWN).cloned());
    if found.undefined.len() > MISSING_SHOWN {
        warnings.push(format!(
            "and {} more ids that are mentioned but defined nowhere",
            found.undefined.len() - MISSING_SHOWN
        ));
    }
    if let Some(first) = found.unknown.first() {
        warnings.push(format!(
            "{} files query a table whose name is put together as the code runs, first {first}",
            found.unknown.len()
        ));
    }
    Ok(Some(CodeStage {
        fingerprint,
        nodes,
        imports,
        cites,
        whole,
        warnings,
    }))
}

fn scan_go(
    entry: &Code,
    sources: &[Source],
    headers: &Headers,
    found: &mut Found,
) -> Result<(), String> {
    let root = clean_path(&entry.path);
    let mod_file = join(&root, "go.mod");
    let Some(go_mod) = sources.iter().find(|s| s.path == mod_file) else {
        return Err(format!(
            "{mod_file}: a Go code entry needs go.mod in its path"
        ));
    };
    let text = read(go_mod)?;
    let module = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("module "))
        .map(|name| name.trim().trim_matches('"').to_string())
        .ok_or(format!("{mod_file}: no module line"))?;

    let files: Vec<&Source> = sources.iter().filter(|s| s.path.ends_with(".go")).collect();
    for file in &files {
        found.node(parent(&file.path), Kind::Package, GO_PACKAGE);
    }
    for file in files {
        let package = parent(&file.path);
        let text = read(file)?;
        found.note(headers, package, &file.path, &text);
        for import in go_imports(&text) {
            let inside = match import.strip_prefix(&module) {
                Some("") => root.clone(),
                Some(rest) if rest.starts_with('/') => join(&root, &rest[1..]),
                _ => continue,
            };
            if found.nodes.contains_key(&inside) {
                found.import(package, &inside);
            } else {
                found.missing.push(format!(
                    "{}: imports {import}, which has no Go files",
                    file.path
                ));
            }
        }
    }
    Ok(())
}

fn scan_dart(sources: &[Source], headers: &Headers, found: &mut Found) -> Result<(), String> {
    // Package directory by package name, for `package:name/...` imports.
    let mut by_name: BTreeMap<String, String> = BTreeMap::new();
    let mut packages: BTreeSet<String> = BTreeSet::new();
    for pubspec in sources.iter().filter(|s| s.path.ends_with("pubspec.yaml")) {
        let dir = parent(&pubspec.path).to_string();
        let text = read(pubspec)?;
        let name = text.lines().find_map(|line| line.strip_prefix("name:"));
        if let Some(name) = name {
            let name = name
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(['"', '\'']);
            by_name.insert(name.to_string(), dir.clone());
        }
        packages.insert(dir);
    }
    let package_of = |file: &str| {
        let mut dir = parent(file);
        loop {
            if packages.contains(dir) {
                return Some(dir.to_string());
            }
            if dir == "." {
                return None;
            }
            dir = parent(dir);
        }
    };

    let files: Vec<&Source> = sources
        .iter()
        .filter(|s| s.path.ends_with(".dart"))
        .collect();
    let known: BTreeSet<&str> = files.iter().map(|s| s.path.as_str()).collect();
    for file in &files {
        found.node(&file.path, Kind::File, DART_FILE);
        if let Some(package) = package_of(&file.path) {
            found.node(&package, Kind::Package, DART_PACKAGE);
        }
    }
    for file in files {
        let text = read(file)?;
        found.note(headers, &file.path, &file.path, &text);
        for uri in dart_directives(&text) {
            let target = if let Some(rest) = uri.strip_prefix("package:") {
                let Some((name, inside)) = rest.split_once('/') else {
                    continue;
                };
                // Another name is a package from outside the checkout.
                let Some(dir) = by_name.get(name) else {
                    continue;
                };
                join(dir, &format!("lib/{inside}"))
            } else if uri.contains(':') {
                continue; // dart:core and other schemes
            } else {
                match resolve(parent(&file.path), &uri) {
                    Some(path) => path,
                    None => continue,
                }
            };
            if known.contains(target.as_str()) {
                found.import(&file.path, &target);
            } else {
                found.missing.push(format!(
                    "{}: names {uri}, which is not in the checkout",
                    file.path
                ));
            }
        }
    }
    Ok(())
}

/// Each script is a node. An `export … from` makes no edge of its own: passing a name on is
/// not using it, and whoever imports the name gets an edge to the file it comes from.
fn scan_typescript(sources: &[Source], headers: &Headers, found: &mut Found) -> Result<(), String> {
    let mut modules = Modules::default();
    let mut outlines: BTreeMap<String, Outline> = BTreeMap::new();
    for source in sources {
        let text = read(source)?;
        if !typescript::is_script(&source.path) {
            if let Err(reason) = modules.add_manifest(&source.path, &text) {
                found.missing.push(reason);
            }
            continue;
        }
        modules.add_file(&source.path);
        found.node(&source.path, Kind::File, TS_FILE);
        found.note(headers, &source.path, &source.path, &text);
        outlines.insert(source.path.clone(), typescript::outline(&text));
    }
    let files = Files {
        outlines: &outlines,
        modules: &modules,
    };
    for (path, outline) in &outlines {
        let texts = outline.texts.iter();
        found
            .texts
            .extend(texts.map(|text| (path.clone(), text.clone())));
        if let Some(package) = modules.package_of(path) {
            found.node(&package, Kind::Package, TS_PACKAGE);
        }
        for (written, names) in &outline.imports {
            match modules.target(path, written) {
                Target::File(target) => {
                    for behind in files.behind(&target, names) {
                        found.import(path, &behind);
                    }
                }
                Target::Missing => found.missing.push(format!(
                    "{path}: names {written}, which is not in the checkout"
                )),
                Target::Outside => {}
            }
        }
        let passed = outline.passed.iter().map(|(_, written, _)| written);
        for written in passed.chain(&outline.stars).collect::<BTreeSet<_>>() {
            if modules.target(path, written) == Target::Missing {
                found.missing.push(format!(
                    "{path}: names {written}, which is not in the checkout"
                ));
            }
        }
    }
    Ok(())
}

/// Each `.proto` file is a node that carries its service and call names. An import is
/// written from the entry's path, the root the compiler is given.
fn scan_proto(entry: &Code, sources: &[Source], found: &mut Found) -> Result<(), String> {
    let root = clean_path(&entry.path);
    for file in sources {
        found.node(&file.path, Kind::File, PROTO_FILE);
    }
    for file in sources {
        let proto = proto_outline(&read(file)?);
        found.node(&file.path, Kind::File, PROTO_FILE).labels = proto.labels;
        for import in proto.imports {
            // An import that is not under the root comes from a library, not the checkout.
            let target = join(&root, &import);
            if found.nodes.contains_key(&target) {
                found.import(&file.path, &target);
            }
        }
    }
    Ok(())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProtoOutline {
    pub imports: Vec<String>,
    /// Each service as `Service`, each call as `Service.Call`.
    pub labels: Vec<String>,
}

/// The imports, services and calls of a proto file. A word counts as `service` or `rpc`
/// only when a name follows it, so a field called `rpc` is not a call.
pub fn proto_outline(source: &str) -> ProtoOutline {
    let mut scan = Scanner {
        text: source.as_bytes(),
        at: 0,
        nested_comments: false,
    };
    let mut outline = ProtoOutline::default();
    let mut service = String::new();
    loop {
        scan.skip_blank();
        match scan.peek() {
            None => return outline,
            Some(b'"' | b'\'') => {
                if scan.string().is_none() {
                    return outline;
                }
            }
            Some(b) if b.is_ascii_alphabetic() || b == b'_' => match scan.word() {
                "import" => {
                    scan.skip_blank();
                    scan.word(); // `public` or `weak`
                    scan.skip_blank();
                    outline.imports.extend(scan.string());
                }
                keyword @ ("service" | "rpc") => {
                    scan.skip_blank();
                    let name = scan.word();
                    if name.is_empty() {
                        continue;
                    }
                    if keyword == "service" {
                        service = name.to_string();
                        outline.labels.push(service.clone());
                    } else {
                        outline.labels.push(format!("{service}.{name}"));
                    }
                }
                _ => {}
            },
            Some(_) => scan.at += 1,
        }
    }
}

/// A relative URI from a directory, with `.` and `..` worked out. `None` if it leaves the root.
pub(crate) fn resolve(dir: &str, uri: &str) -> Option<String> {
    let mut parts: Vec<&str> = if dir == "." {
        Vec::new()
    } else {
        dir.split('/').collect()
    };
    for part in uri.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

/// A cursor over source text that knows comments and strings, shared by both readers.
struct Scanner<'a> {
    text: &'a [u8],
    at: usize,
    /// Dart block comments nest; Go's do not.
    nested_comments: bool,
}

impl<'a> Scanner<'a> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        self.text[self.at..].starts_with(text.as_bytes())
    }

    /// Moves past spaces and comments.
    fn skip_blank(&mut self) {
        loop {
            while self.peek().is_some_and(|b| b.is_ascii_whitespace()) {
                self.at += 1;
            }
            if self.starts_with("//") {
                while self.peek().is_some_and(|b| b != b'\n') {
                    self.at += 1;
                }
            } else if self.starts_with("/*") {
                let mut depth = 0;
                while self.at < self.text.len() {
                    if self.starts_with("/*") && (depth == 0 || self.nested_comments) {
                        depth += 1;
                        self.at += 2;
                    } else if self.starts_with("*/") {
                        depth -= 1;
                        self.at += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        self.at += 1;
                    }
                }
            } else {
                return;
            }
        }
    }

    fn word(&mut self) -> &'a str {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at]).unwrap_or("")
    }

    /// Reads a string literal that starts here and returns what is between its quotes.
    /// Import paths hold no escapes worth decoding, so a backslash only guards the quote.
    fn string(&mut self) -> Option<String> {
        let quote = self.peek().filter(|b| matches!(b, b'"' | b'\'' | b'`'))?;
        self.at += 1;
        let start = self.at;
        while let Some(byte) = self.peek() {
            if byte == quote {
                let inside = String::from_utf8_lossy(&self.text[start..self.at]).into_owned();
                self.at += 1;
                return Some(inside);
            }
            self.at += if byte == b'\\' && quote != b'`' { 2 } else { 1 };
        }
        None
    }
}

/// The import paths of a Go file. Imports come after the package clause and before any
/// other declaration, so reading stops at the first token that is not an import.
pub fn go_imports(source: &str) -> Vec<String> {
    let mut scan = Scanner {
        text: source.as_bytes(),
        at: 0,
        nested_comments: false,
    };
    let mut imports = Vec::new();
    scan.skip_blank();
    if scan.word() != "package" {
        return imports;
    }
    scan.skip_blank();
    scan.word();
    loop {
        scan.skip_blank();
        if scan.peek() == Some(b';') {
            scan.at += 1;
            continue;
        }
        if scan.word() != "import" {
            return imports;
        }
        scan.skip_blank();
        if scan.peek() != Some(b'(') {
            // One import: an optional alias, `.` or `_`, then the path.
            if scan.peek() == Some(b'.') {
                scan.at += 1;
            } else {
                scan.word();
            }
            scan.skip_blank();
            match scan.string() {
                Some(path) => imports.push(path),
                None => return imports,
            }
            continue;
        }
        scan.at += 1;
        loop {
            scan.skip_blank();
            match scan.peek() {
                Some(b'"' | b'`') => imports.extend(scan.string()),
                Some(b')') => {
                    scan.at += 1;
                    break;
                }
                Some(b'.' | b';') => scan.at += 1,
                Some(b) if b.is_ascii_alphanumeric() || b == b'_' => {
                    scan.word();
                }
                _ => return imports,
            }
        }
    }
}

/// The URIs of a Dart file's `import`, `export` and `part` directives, with every branch of
/// a conditional import. Directives come first in a file, after an optional `library` line
/// and annotations, so reading stops at the first other declaration.
pub fn dart_directives(source: &str) -> Vec<String> {
    let mut scan = Scanner {
        text: source.as_bytes(),
        at: 0,
        nested_comments: true,
    };
    let mut uris = Vec::new();
    loop {
        scan.skip_blank();
        if scan.peek() == Some(b'@') {
            // An annotation: a dotted name and, perhaps, arguments.
            scan.at += 1;
            while scan
                .peek()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
            {
                scan.at += 1;
            }
            scan.skip_blank();
            if scan.peek() == Some(b'(') {
                let mut depth = 0;
                while let Some(byte) = scan.peek() {
                    match byte {
                        b'"' | b'\'' => {
                            scan.string();
                            continue;
                        }
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    scan.at += 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            continue;
        }
        let keep = match scan.word() {
            "import" | "export" => true,
            "part" => {
                scan.skip_blank();
                // `part of` names the library this file belongs to; the library's own
                // `part` line already makes the edge.
                scan.word() != "of"
            }
            "library" => false,
            _ => return uris,
        };
        // To the end of the directive, taking each string on the way.
        loop {
            scan.skip_blank();
            match scan.peek() {
                Some(b';') => {
                    scan.at += 1;
                    break;
                }
                Some(b'"' | b'\'') => match scan.string() {
                    Some(uri) if keep => uris.push(uri),
                    Some(_) => {}
                    None => return uris,
                },
                Some(_) => scan.at += 1,
                None => return uris,
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SqlToken {
    /// A name or keyword in lower case, without quotes or a schema in front.
    Word(String),
    Mark(u8),
    /// The text between `$$ … $$` or `$tag$ … $tag$`: the body of a function.
    Body(String),
}

/// SQL as words and punctuation, with comments and strings left out and each dollar-quoted
/// body kept whole.
fn sql_tokens(source: &str) -> Vec<SqlToken> {
    read_sql(source, false)
}

/// The same tokens, one for one, with whole names: `shop.orders` and `o.id`.
pub(crate) fn sql_names(source: &str) -> Vec<SqlToken> {
    read_sql(source, true)
}

fn read_sql(source: &str, whole_names: bool) -> Vec<SqlToken> {
    let text = source.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    let starts = |at: usize, with: &[u8]| text[at..].starts_with(with);
    while at < text.len() {
        let byte = text[at];
        if byte.is_ascii_whitespace() {
            at += 1;
        } else if starts(at, b"--") {
            while at < text.len() && text[at] != b'\n' {
                at += 1;
            }
        } else if starts(at, b"/*") {
            while at < text.len() && !starts(at, b"*/") {
                at += 1;
            }
            at += 2;
        } else if byte == b'\'' {
            // A doubled quote inside a string is one quote, so the string goes on.
            at += 1;
            while at < text.len() && (text[at] != b'\'' || starts(at, b"''")) {
                at += if text[at] == b'\'' { 2 } else { 1 };
            }
            at += 1;
        } else if byte == b'$' {
            // $$ … $$ or $tag$ … $tag$: a function body, kept as one token.
            let tag_end = text[at + 1..].iter().position(|&b| b == b'$');
            let tag = tag_end.map(|end| &text[at..at + end + 2]);
            let is_tag = tag.is_some_and(|t| {
                t[1..t.len() - 1]
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
            });
            match tag.filter(|_| is_tag) {
                Some(tag) => {
                    let body = at + tag.len();
                    let close = text[body..].windows(tag.len()).position(|w| w == tag);
                    let end = close.map_or(text.len(), |c| body + c);
                    tokens.push(SqlToken::Body(
                        String::from_utf8_lossy(&text[body..end]).into_owned(),
                    ));
                    at = close.map_or(text.len(), |c| body + c + tag.len());
                }
                None => at += 1,
            }
        } else if byte == b'"' || byte.is_ascii_alphabetic() || byte == b'_' {
            // A name, perhaps quoted, perhaps with a schema: only the last part is kept.
            let mut front = String::new();
            let name = loop {
                let quoted = at < text.len() && text[at] == b'"';
                if quoted {
                    at += 1;
                }
                let start = at;
                while at < text.len()
                    && (if quoted {
                        text[at] != b'"'
                    } else {
                        text[at].is_ascii_alphanumeric() || text[at] == b'_' || text[at] == b'$'
                    })
                {
                    at += 1;
                }
                let part = String::from_utf8_lossy(&text[start..at]).to_lowercase();
                if quoted {
                    at += 1;
                }
                let more = at + 1 < text.len()
                    && text[at] == b'.'
                    && (text[at + 1] == b'"'
                        || text[at + 1].is_ascii_alphabetic()
                        || text[at + 1] == b'_');
                if !more {
                    break front + &part;
                }
                if whole_names {
                    front = front + &part + ".";
                }
                at += 1;
            };
            tokens.push(SqlToken::Word(name));
        } else {
            tokens.push(SqlToken::Mark(byte));
            at += 1;
        }
    }
    tokens
}

pub(crate) fn word(tokens: &[SqlToken], at: usize) -> Option<&str> {
    match tokens.get(at) {
        Some(SqlToken::Word(word)) => Some(word),
        _ => None,
    }
}

/// A function or procedure of the database, as its last definition left it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Routine {
    /// The migration that defined it last.
    pub defined: String,
    /// The dollar-quoted body of that definition, or nothing when it has none.
    pub body: String,
    /// The rest of the definition: what the function takes and returns.
    pub signature: String,
}

/// A view, as its last definition left it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The migration that defined it last.
    pub defined: String,
    /// The query it stands for.
    pub query: String,
}

/// What runs a function when rows of a table are written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trigger {
    /// `insert`, `update`, `delete` or `truncate`.
    pub events: BTreeSet<String>,
    pub function: String,
    /// Its whole definition, which may name columns: `UPDATE OF a … WHEN (new.b > 0)`.
    pub definition: String,
}

/// What the migrations read so far leave in the database. Functions are known by name
/// alone, so two that differ only in their arguments are one.
#[derive(Clone, Debug, Default)]
pub struct Schema {
    /// Each table with the migration that created it.
    pub tables: BTreeMap<String, String>,
    pub functions: BTreeMap<String, Routine>,
    /// The columns of each table, by its name.
    pub columns: BTreeMap<String, BTreeSet<String>>,
    pub views: BTreeMap<String, View>,
    /// By table and then by name, since two tables may each have a trigger of one name.
    pub triggers: BTreeMap<(String, String), Trigger>,
}

/// Tokens as SQL again, for a statement kept to be read later.
fn sql_text(tokens: &[SqlToken]) -> String {
    let texts = tokens.iter().map(|token| match token {
        SqlToken::Word(word) => word.clone(),
        SqlToken::Mark(mark) => char::from(*mark).to_string(),
        SqlToken::Body(_) => String::new(),
    });
    texts.collect::<Vec<_>>().join(" ")
}

/// `CREATE TRIGGER name BEFORE INSERT OR UPDATE OF a ON table … EXECUTE FUNCTION f()`, from
/// the trigger's name on: the table, and what the trigger does.
fn trigger(statement: &[SqlToken]) -> Option<(String, Trigger)> {
    let find = |wanted: &str| (1..statement.len()).find(|&at| word(statement, at) == Some(wanted));
    let on = find("on")?;
    let execute = find("execute").filter(|&at| is_routine(word(statement, at + 1)))?;
    let events = (1..on)
        .filter_map(|at| word(statement, at))
        .filter(|w| matches!(*w, "insert" | "update" | "delete" | "truncate"))
        .map(str::to_string)
        .collect();
    let function = word(statement, execute + 2)?.to_string();
    Some((
        word(statement, on + 1)?.to_string(),
        Trigger {
            events,
            function,
            definition: String::new(),
        },
    ))
}

/// The columns a `CREATE TABLE` lists between its brackets, which start at `open`. A
/// `LIKE other` takes those of the other table.
fn table_columns(
    tokens: &[SqlToken],
    open: usize,
    known: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let mut columns = BTreeSet::new();
    let end = after_group(tokens, open);
    let mut at = open + 1;
    let mut starts = true;
    while at < end {
        if starts {
            match word(tokens, at) {
                Some("like") => {
                    let other = word(tokens, at + 1).and_then(|t| known.get(t));
                    columns.extend(other.into_iter().flatten().cloned());
                }
                Some(name) if !NO_COLUMN.contains(&name) => {
                    columns.insert(name.to_string());
                }
                _ => {}
            }
        }
        starts = tokens[at] == SqlToken::Mark(b',');
        at = after_group(tokens, at).max(at + 1);
    }
    columns
}

/// Words that begin a rule of a table and not a column.
const NO_COLUMN: [&str; 7] = [
    "constraint",
    "primary",
    "unique",
    "foreign",
    "check",
    "exclude",
    "period",
];

/// Applies the `ADD`, `DROP` and `RENAME` of columns in an `ALTER TABLE`, from the first
/// action on.
fn alter_columns(actions: &[SqlToken], columns: &mut BTreeSet<String>) {
    let mut at = 0;
    while at < actions.len() {
        let skip = |mut at: usize, words: &[&str]| {
            while word(actions, at).is_some_and(|w| words.contains(&w)) {
                at += 1;
            }
            at
        };
        let name = skip(at + 1, &["column", "if", "not", "exists"]);
        if let Some(column) = word(actions, name).filter(|c| !NO_COLUMN.contains(c)) {
            match word(actions, at) {
                Some("add") => {
                    columns.insert(column.to_string());
                }
                Some("drop") => {
                    columns.remove(column);
                }
                Some("rename") if word(actions, name + 1) == Some("to") => {
                    if let Some(new) = word(actions, name + 2) {
                        columns.remove(column);
                        columns.insert(new.to_string());
                    }
                }
                _ => {}
            }
        }
        while at < actions.len() && actions[at] != SqlToken::Mark(b',') {
            at = after_group(actions, at).max(at + 1);
        }
        at += 1;
    }
}

/// The token after a parenthesised group that starts at `at`, or `at` when none starts there.
fn after_group(tokens: &[SqlToken], at: usize) -> usize {
    if tokens.get(at) != Some(&SqlToken::Mark(b'(')) {
        return at;
    }
    let mut depth = 0usize;
    for (step, token) in tokens[at..].iter().enumerate() {
        match token {
            SqlToken::Mark(b'(') => depth += 1,
            SqlToken::Mark(b')') => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return at + step + 1;
        }
    }
    tokens.len()
}

fn is_routine(word: Option<&str>) -> bool {
    matches!(word, Some("function" | "procedure"))
}

/// Applies a migration's `CREATE`, `DROP` and `ALTER … RENAME TO` of tables, views, functions
/// and procedures, and its `CREATE` and `DROP` of triggers, to what is known so far. `file` is recorded as where a table was created or a
/// function was last defined.
pub fn apply_migration(source: &str, file: &str, schema: &mut Schema) {
    let tokens = sql_tokens(source);
    let names = sql_names(source);
    let Schema {
        tables,
        columns,
        functions,
        views,
        triggers,
    } = schema;
    let skip = |mut at: usize, words: &[&str]| {
        while word(&tokens, at).is_some_and(|w| words.contains(&w)) {
            at += 1;
        }
        at
    };
    for at in 0..tokens.len() {
        match word(&tokens, at) {
            Some("create") => {
                let table = skip(
                    at + 1,
                    &[
                        "global",
                        "local",
                        "temporary",
                        "temp",
                        "unlogged",
                        "or",
                        "replace",
                        "constraint",
                        "materialized",
                        "recursive",
                    ],
                );
                let rest = &tokens[(table + 1).min(tokens.len())..];
                let end = rest.iter().position(|t| *t == SqlToken::Mark(b';'));
                let statement = &rest[..end.unwrap_or(rest.len())];
                let first = tokens.len() - rest.len();
                let written = sql_text(&names[first..first + statement.len()]);
                if word(&tokens, table) == Some("trigger") {
                    if let (Some(name), Some((on, trigger))) =
                        (word(statement, 0), trigger(statement))
                    {
                        let trigger = Trigger {
                            definition: written.clone(),
                            ..trigger
                        };
                        triggers.insert((on, name.to_string()), trigger);
                    }
                }
                if word(&tokens, table) == Some("view") {
                    let name = skip(table + 1, &["if", "not", "exists"]);
                    if let Some(name) = word(&tokens, name) {
                        let view = View {
                            defined: file.to_string(),
                            query: written.clone(),
                        };
                        views.insert(name.to_string(), view);
                    }
                }
                if is_routine(word(&tokens, table)) {
                    if let Some(name) = word(&tokens, table + 1) {
                        // The body is the first dollar-quoted text of the statement.
                        let body = tokens[table + 1..]
                            .iter()
                            .take_while(|t| **t != SqlToken::Mark(b';'))
                            .find_map(|t| match t {
                                SqlToken::Body(body) => Some(body.clone()),
                                _ => None,
                            });
                        functions.insert(
                            name.to_string(),
                            Routine {
                                defined: file.to_string(),
                                body: body.unwrap_or_default(),
                                signature: written,
                            },
                        );
                    }
                }
                if word(&tokens, table) == Some("table") {
                    let at = skip(table + 1, &["if", "not", "exists"]);
                    if let Some(name) = word(&tokens, at) {
                        if !tables.contains_key(name) {
                            tables.insert(name.to_string(), file.to_string());
                            let listed = table_columns(&tokens, at + 1, columns);
                            columns.insert(name.to_string(), listed);
                        }
                    }
                }
            }
            Some("drop") if word(&tokens, at + 1) == Some("table") => {
                let mut name = skip(at + 2, &["if", "exists"]);
                while let Some(table) = word(&tokens, name) {
                    tables.remove(table);
                    columns.remove(table);
                    triggers.retain(|(on, _), _| on != table);
                    if tokens.get(name + 1) != Some(&SqlToken::Mark(b',')) {
                        break;
                    }
                    name += 2;
                }
            }
            Some("drop") if word(&tokens, at + 1) == Some("trigger") => {
                let name = skip(at + 2, &["if", "exists"]);
                if let (Some(name), Some("on"), Some(table)) = (
                    word(&tokens, name),
                    word(&tokens, name + 1),
                    word(&tokens, name + 2),
                ) {
                    triggers.remove(&(table.to_string(), name.to_string()));
                }
            }
            Some("drop" | "alter")
                if word(&tokens, skip(at + 1, &["materialized"])) == Some("view") =>
            {
                let mut name = skip(at + 1, &["materialized", "view", "if", "exists"]);
                if word(&tokens, at) == Some("alter") {
                    if let (Some(old), Some("rename"), Some("to"), Some(new)) = (
                        word(&tokens, name),
                        word(&tokens, name + 1),
                        word(&tokens, name + 2),
                        word(&tokens, name + 3),
                    ) {
                        if let Some(view) = views.remove(old) {
                            views.insert(new.to_string(), view);
                        }
                    }
                    continue;
                }
                while let Some(view) = word(&tokens, name) {
                    views.remove(view);
                    if tokens.get(name + 1) != Some(&SqlToken::Mark(b',')) {
                        break;
                    }
                    name += 2;
                }
            }
            Some("drop") if is_routine(word(&tokens, at + 1)) => {
                let mut name = skip(at + 2, &["if", "exists"]);
                while let Some(function) = word(&tokens, name) {
                    functions.remove(function);
                    let next = after_group(&tokens, name + 1);
                    if tokens.get(next) != Some(&SqlToken::Mark(b',')) {
                        break;
                    }
                    name = next + 1;
                }
            }
            Some("alter") if is_routine(word(&tokens, at + 1)) => {
                let name = skip(at + 2, &["if", "exists"]);
                let next = after_group(&tokens, name + 1);
                let renamed =
                    word(&tokens, next) == Some("rename") && word(&tokens, next + 1) == Some("to");
                if let (true, Some(old), Some(new)) =
                    (renamed, word(&tokens, name), word(&tokens, next + 2))
                {
                    if let Some(routine) = functions.remove(old) {
                        functions.insert(new.to_string(), routine);
                        for trigger in triggers.values_mut().filter(|t| t.function == old) {
                            trigger.function = new.to_string();
                        }
                    }
                }
            }
            Some("alter") if word(&tokens, at + 1) == Some("table") => {
                let name = skip(at + 2, &["if", "exists", "only"]);
                let renamed = word(&tokens, name + 1) == Some("rename")
                    && word(&tokens, name + 2) == Some("to");
                if let (true, Some(old), Some(new)) =
                    (renamed, word(&tokens, name), word(&tokens, name + 3))
                {
                    if let Some(created) = tables.remove(old) {
                        tables.insert(new.to_string(), created);
                        let kept = columns.remove(old).unwrap_or_default();
                        columns.insert(new.to_string(), kept);
                        let moved = std::mem::take(triggers).into_iter();
                        *triggers = moved
                            .map(|((on, name), trigger)| {
                                let on = if on == old { new.to_string() } else { on };
                                ((on, name), trigger)
                            })
                            .collect();
                    }
                } else if let Some(columns) =
                    word(&tokens, name).and_then(|table| columns.get_mut(table))
                {
                    let actions = &tokens[name + 1..];
                    let end = actions.iter().position(|t| *t == SqlToken::Mark(b';'));
                    alter_columns(&actions[..end.unwrap_or(actions.len())], columns);
                }
            }
            _ => {}
        }
    }
}

/// The known tables a file of queries names after FROM, JOIN, INTO, UPDATE, USING or
/// TRUNCATE, with each
/// table of a comma list after FROM. A name that is no known table, such as the name of a
/// subquery, is left out.
pub fn tables_used(source: &str, known: &BTreeMap<String, String>) -> BTreeSet<String> {
    let tokens = sql_tokens(source);
    let mut used = BTreeSet::new();
    for at in 0..tokens.len() {
        let Some(keyword @ ("from" | "join" | "into" | "update" | "using" | "truncate")) =
            word(&tokens, at)
        else {
            continue;
        };
        let mut name = at + 1;
        loop {
            if matches!(word(&tokens, name), Some("only" | "table")) {
                name += 1;
            }
            let Some(table) = word(&tokens, name) else {
                break;
            };
            if known.contains_key(table) {
                used.insert(table.to_string());
            }
            // `FROM a, b` and `FROM a AS x, b y`: step over an alias to the comma.
            let mut next = name + 1;
            if word(&tokens, next) == Some("as") {
                next += 1;
            }
            if word(&tokens, next).is_some() && tokens.get(next + 1) == Some(&SqlToken::Mark(b','))
            {
                next += 1;
            }
            if !matches!(keyword, "from" | "using" | "truncate")
                || tokens.get(next) != Some(&SqlToken::Mark(b','))
            {
                break;
            }
            name = next + 1;
        }
    }
    used
}

/// The known functions that SQL calls: each name with an opening parenthesis after it,
/// except where the statement defines, drops or alters that function.
pub fn functions_called(source: &str, known: &BTreeMap<String, Routine>) -> BTreeSet<String> {
    let tokens = sql_tokens(source);
    let mut called = BTreeSet::new();
    for at in 0..tokens.len() {
        let Some(name) = word(&tokens, at) else {
            continue;
        };
        let named_only = at > 0 && is_routine(word(&tokens, at - 1));
        if !named_only
            && tokens.get(at + 1) == Some(&SqlToken::Mark(b'('))
            && known.contains_key(name)
        {
            called.insert(name.to_string());
        }
    }
    called
}

/// The functions that triggers run when this SQL writes to their tables.
pub fn functions_triggered(source: &str, schema: &Schema) -> BTreeSet<String> {
    let tokens = sql_tokens(source);
    let mut run = BTreeSet::new();
    // `INSERT … ON CONFLICT DO UPDATE` updates the table it inserts into.
    let upsert = (0..tokens.len())
        .any(|at| word(&tokens, at) == Some("do") && word(&tokens, at + 1) == Some("update"));
    for at in 0..tokens.len() {
        let next = word(&tokens, at + 1);
        let (events, mut name): (&[&str], usize) = match word(&tokens, at) {
            Some("insert") if next == Some("into") && upsert => (&["insert", "update"], at + 2),
            Some("insert") if next == Some("into") => (&["insert"], at + 2),
            Some("merge") if next == Some("into") => (&["insert", "update", "delete"], at + 2),
            Some("update") => (&["update"], at + 1),
            Some("delete") if next == Some("from") => (&["delete"], at + 2),
            Some("truncate") => (&["truncate"], at + 1),
            _ => continue,
        };
        while matches!(word(&tokens, name), Some("only" | "table")) {
            name += 1;
        }
        let Some(table) = word(&tokens, name) else {
            continue;
        };
        for ((on, _), trigger) in &schema.triggers {
            if on == table
                && events.iter().any(|e| trigger.events.contains(*e))
                && schema.functions.contains_key(&trigger.function)
            {
                run.insert(trigger.function.clone());
            }
        }
    }
    run
}

/// The dollar-quoted parts of a query, such as the code of a `DO` block.
fn blocks(source: &str) -> Vec<String> {
    let bodies = sql_tokens(source).into_iter().filter_map(|t| match t {
        SqlToken::Body(body) => Some(body),
        _ => None,
    });
    bodies.collect()
}

/// Whether a string of code reads as SQL and not as a sentence: "Choose from orders" names a
/// table after FROM too.
fn reads_as_sql(text: &str) -> bool {
    const SIGNS: [&str; 13] = [
        "select",
        "insert",
        "update",
        "delete",
        "merge",
        "truncate",
        "join",
        "where",
        "values",
        "returning",
        "with",
        "call",
        "perform",
    ];
    let tokens = sql_tokens(text);
    (0..tokens.len()).any(|at| word(&tokens, at).is_some_and(|w| SIGNS.contains(&w)))
}

/// Tables, views and functions from the migrations, then a node for each file of queries. A
/// query file, a string of code, a view and the body of a function get an edge to every table
/// and view they use, every function they call and every function a trigger runs for them.
fn scan_sql(config: &Sql, sources: Vec<&Source>, found: &mut Found) -> Result<(), String> {
    let texts = std::mem::take(&mut found.texts);
    if sources.is_empty() {
        return Ok(());
    }
    let stop = Regex::new(&format!("(?m){}", config.migration_stop))
        .map_err(|e| format!("sql.migration_stop: {e}"))?;
    let roots: Vec<String> = config
        .migrations
        .iter()
        .map(|m| format!("{}/", clean_path(m)))
        .collect();
    let is_migration = |path: &str| roots.iter().any(|root| path.starts_with(root.as_str()));

    let mut schema = Schema::default();
    for file in sources
        .iter()
        .filter(|s| is_migration(&s.path) && !s.path.ends_with(".down.sql"))
    {
        let text = read(file)?;
        let up = stop
            .find(&text)
            .map_or(text.as_str(), |m| &text[..m.start()]);
        apply_migration(up, &file.path, &mut schema);
    }
    let Schema {
        tables,
        functions,
        views,
        ..
    } = &schema;
    for (table, created) in tables {
        found.node(
            &format!("table:{table}"),
            Kind::Table,
            &format!("{TABLE}, created in {created}"),
        );
    }
    // A view is read like a table and shares its names, so it is `table:<name>` too.
    let mut relations = tables.clone();
    for (view, View { defined, .. }) in views {
        relations.insert(view.clone(), defined.clone());
        found.node(
            &format!("table:{view}"),
            Kind::Table,
            &format!("{VIEW}, defined in {defined}"),
        );
    }
    for (function, routine) in functions {
        found.node(
            &format!("function:{function}"),
            Kind::Function,
            &format!("{FUNCTION}, defined in {}", routine.defined),
        );
    }
    for (table, columns) in &schema.columns {
        for column in columns {
            found.node(
                &format!("column:{table}.{column}"),
                Kind::Column,
                &format!("{COLUMN} of table {table}"),
            );
        }
    }
    let record = |found: &mut Found, from: &str, uses: Uses| {
        for (table, column) in uses.columns {
            found.import(from, &format!("column:{table}.{column}"));
        }
        for table in uses.rows {
            found.import(from, &format!("table:{table}"));
        }
        for table in uses.whole {
            found
                .whole
                .insert((from.to_string(), format!("table:{table}")));
        }
    };
    let no_rows = BTreeSet::new();
    let uses = |found: &mut Found, from: &str, sql: &str, rows: &BTreeSet<String>| {
        record(found, from, columns_used(sql, &schema, rows));
        for table in tables_used(sql, &relations) {
            found.import(from, &format!("table:{table}"));
        }
        let called = functions_called(sql, functions);
        for function in called.iter().chain(&functions_triggered(sql, &schema)) {
            let to = format!("function:{function}");
            if to != from {
                found.import(from, &to);
            }
        }
    };
    for (function, routine) in functions {
        let id = format!("function:{function}");
        let mut rows = BTreeSet::new();
        for ((table, _), trigger) in &schema.triggers {
            if trigger.function == *function && tables.contains_key(table) {
                rows.insert(table.clone());
                let mut named = columns_used(&trigger.definition, &schema, &rows);
                named.whole.clear();
                named.columns.retain(|(of, _)| of == table);
                record(found, &id, named);
                found.import(&id, &format!("table:{table}"));
            }
        }
        uses(found, &id, &routine.body, &rows);
        // A function may take or return the row of a table.
        let signature = sql_tokens(&routine.signature);
        for table in (1..signature.len()).filter_map(|at| word(&signature, at)) {
            if tables.contains_key(table) {
                found.import(&id, &format!("table:{table}"));
                found.whole.insert((id.clone(), format!("table:{table}")));
            }
        }
    }
    for (view, View { query, .. }) in views {
        uses(found, &format!("table:{view}"), query, &no_rows);
    }
    for file in sources.iter().filter(|s| !is_migration(&s.path)) {
        found.node(&file.path, Kind::File, SQL_QUERY_FILE);
        let text = read(file)?;
        uses(found, &file.path, &text, &no_rows);
        for block in blocks(&text) {
            uses(found, &file.path, &block, &no_rows);
        }
    }
    for (node, text) in &texts {
        if !reads_as_sql(text) {
            // `"shop.close_order("` is no sentence either, so a call counts on its own.
            for function in functions_called(text, functions) {
                if text.to_lowercase().contains(&format!("{function}(")) {
                    found.import(node, &format!("function:{function}"));
                }
            }
            continue;
        }
        uses(found, node, text, &no_rows);
        for block in blocks(text) {
            uses(found, node, &block, &no_rows);
        }
        if table_unknown(text) {
            found.unknown.insert(node.clone());
        }
    }
    Ok(())
}

/// Each entry the specifications define is a node, each document is a node, and a file
/// that mentions an entry gets an edge to it. A Go file stands for its package. Generated
/// code is skipped: its source carries the mention.
fn scan_cites(
    config: &Cite,
    sources: &BTreeMap<&str, &Source>,
    headers: &Headers,
    found: &mut Found,
) -> Result<(), String> {
    for path in sources.keys().filter(|p| p.ends_with(".md")) {
        found.node(path, Kind::File, DOCUMENT);
    }
    // Entry id to the document that defines it.
    let mut defined: BTreeMap<String, String> = BTreeMap::new();
    let mut mentions = Vec::new();
    for kind in &config.kind {
        let pattern = |text: &str, what: &str| {
            Regex::new(text).map_err(|e| format!("cite.kind {}: {what}: {e}", kind.name))
        };
        let definition = pattern(&format!("(?m){}", kind.definition), "definition")?;
        mentions.push((pattern(&kind.mention, "mention")?, kind.warn_undefined));
        for file in &kind.defined_in {
            let path = clean_path(file);
            let source = sources.get(path.as_str()).ok_or(format!(
                "cite.kind {}: {path} is no document under cite.documents",
                kind.name
            ))?;
            for entry in definition.captures_iter(&read(source)?) {
                let Some(id) = entry.get(1) else { continue };
                let title = match entry.get(2) {
                    Some(title) => format!("{}: {}", kind.name, title.as_str().trim()),
                    None => kind.name.clone(),
                };
                found.node(id.as_str(), Kind::Spec, &title);
                defined
                    .entry(id.as_str().to_string())
                    .or_insert_with(|| path.clone());
            }
        }
    }
    if mentions.is_empty() {
        return Ok(());
    }

    let ignored: Vec<String> = config.ignore.iter().map(|p| clean_path(p)).collect();
    let is_ignored = |path: &str| {
        ignored.iter().any(|skip| {
            path.strip_prefix(skip.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    let mut undefined: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (&path, source) in sources {
        if is_ignored(path) {
            continue;
        }
        let node = if path.ends_with(".go") {
            parent(path)
        } else {
            path
        };
        if !found.nodes.contains_key(node) {
            continue;
        }
        let text = read(source)?;
        if headers.source_of(&text).is_some() {
            continue;
        }
        for (mention, warn_undefined) in &mentions {
            for id in mention
                .captures_iter(&text)
                .filter_map(|m| m.get(1).or(m.get(0)))
            {
                match defined.get(id.as_str()) {
                    // The line that defines an entry does not mention it.
                    Some(home) if home == path => {}
                    Some(_) => {
                        found
                            .cites
                            .insert((node.to_string(), id.as_str().to_string()));
                    }
                    None if !warn_undefined => {}
                    None => undefined
                        .entry(id.as_str().to_string())
                        .or_default()
                        .push(path),
                }
            }
        }
    }
    for (id, mut files) in undefined {
        files.dedup();
        found.undefined.push(format!(
            "{id} is mentioned in {} files, first in {}, but no document defines it",
            files.len(),
            files[0]
        ));
    }
    Ok(())
}
