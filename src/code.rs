//! Turns source files into code nodes and import edges, at package and file level.
//!
//! An import is written in the source or it is not, so every edge here is exact. The readers
//! look only at the import section at the top of a file and never run a compiler.
//!
//! - Go: a directory with `.go` files is a package node. An import of a path inside the
//!   module (from `go.mod`) is an edge between packages.
//! - Dart: a directory with `pubspec.yaml` is a package node and each `.dart` file beneath it
//!   is a file node. An `import`, `export` or `part` of a file in the checkout is an edge
//!   between files.

use crate::config::{Code, Config, Language, Sql};
use crate::graph::{
    clean_path, CodeStage, Kind, Node, DART_FILE, DART_PACKAGE, GO_PACKAGE, PROTO_FILE,
    SQL_QUERY_FILE, TABLE,
};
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

fn join(dir: &str, name: &str) -> String {
    if dir == "." {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn parent(path: &str) -> &str {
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
        Language::Proto => name.ends_with(".proto"),
        Language::Sql => name.ends_with(".sql"),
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
        format!("{:?}{:?}", config.generated, config.sql).as_bytes(),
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
    missing: Vec<String>,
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
/// their own.
fn entries(config: &Config) -> Vec<Code> {
    let sql = config.sql.migrations.iter().chain(&config.sql.queries);
    let sql = sql.map(|path| Code {
        language: Language::Sql,
        path: path.clone(),
        exclude: Vec::new(),
    });
    config.code.iter().cloned().chain(sql).collect()
}

fn read(source: &Source) -> Result<String, String> {
    let bytes = std::fs::read(&source.file).map_err(|e| format!("{}: {e}", source.path))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Reads every configured language. `None` when no code is configured.
pub fn scan(config: &Config, root: &Path) -> Result<Option<CodeStage>, String> {
    let Some(fingerprint) = fingerprint(config, root)? else {
        return Ok(None);
    };
    let headers = Headers::new(config)?;
    let mut found = Found::default();
    let mut sql: BTreeMap<String, Source> = BTreeMap::new();
    for entry in &entries(config) {
        let sources = sources(entry, root)?;
        match entry.language {
            Language::Go => scan_go(entry, &sources, &headers, &mut found)?,
            Language::Dart => scan_dart(&sources, &headers, &mut found)?,
            Language::Proto => scan_proto(entry, &sources, &mut found)?,
            // Read together below: a migration directory may sit inside a query directory.
            Language::Sql => sql.extend(sources.into_iter().map(|s| (s.path.clone(), s))),
        }
    }
    scan_sql(&config.sql, sql.into_values().collect(), &mut found)?;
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
    let imports = found
        .imports
        .iter()
        .filter_map(|(from, to)| Some((position(from)? as u32, position(to)? as u32)))
        .collect();
    let mut warnings: Vec<String> = found.missing.iter().take(MISSING_SHOWN).cloned().collect();
    if found.missing.len() > MISSING_SHOWN {
        warnings.push(format!(
            "and {} more imports of files that are not in the checkout",
            found.missing.len() - MISSING_SHOWN
        ));
    }
    Ok(Some(CodeStage {
        fingerprint,
        nodes,
        imports,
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
fn resolve(dir: &str, uri: &str) -> Option<String> {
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
enum SqlToken {
    /// A name or keyword in lower case, without quotes or a schema in front.
    Word(String),
    Mark(u8),
}

/// SQL as words and punctuation, with comments, strings and dollar-quoted bodies left out.
fn sql_tokens(source: &str) -> Vec<SqlToken> {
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
            // $$ … $$ or $tag$ … $tag$: a function body, which is not read.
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
                    at = close.map_or(text.len(), |c| body + c + tag.len());
                }
                None => at += 1,
            }
        } else if byte == b'"' || byte.is_ascii_alphabetic() || byte == b'_' {
            // A name, perhaps quoted, perhaps with a schema: only the last part is kept.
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
                    break part;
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

fn word(tokens: &[SqlToken], at: usize) -> Option<&str> {
    match tokens.get(at) {
        Some(SqlToken::Word(word)) => Some(word),
        _ => None,
    }
}

/// Applies a migration's `CREATE TABLE`, `DROP TABLE` and `ALTER TABLE … RENAME TO` to the
/// tables known so far. `file` is recorded as where a new table was created.
pub fn apply_migration(source: &str, file: &str, tables: &mut BTreeMap<String, String>) {
    let tokens = sql_tokens(source);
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
                    &["global", "local", "temporary", "temp", "unlogged"],
                );
                if word(&tokens, table) == Some("table") {
                    if let Some(name) = word(&tokens, skip(table + 1, &["if", "not", "exists"])) {
                        tables
                            .entry(name.to_string())
                            .or_insert_with(|| file.to_string());
                    }
                }
            }
            Some("drop") if word(&tokens, at + 1) == Some("table") => {
                let mut name = skip(at + 2, &["if", "exists"]);
                while let Some(table) = word(&tokens, name) {
                    tables.remove(table);
                    if tokens.get(name + 1) != Some(&SqlToken::Mark(b',')) {
                        break;
                    }
                    name += 2;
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
                    }
                }
            }
            _ => {}
        }
    }
}

/// The known tables a file of queries names after FROM, JOIN, INTO or UPDATE, with each
/// table of a comma list after FROM. A name that is no known table, such as the name of a
/// subquery, is left out.
pub fn tables_used(source: &str, known: &BTreeMap<String, String>) -> BTreeSet<String> {
    let tokens = sql_tokens(source);
    let mut used = BTreeSet::new();
    for at in 0..tokens.len() {
        let Some(keyword @ ("from" | "join" | "into" | "update")) = word(&tokens, at) else {
            continue;
        };
        let mut name = at + 1;
        loop {
            if word(&tokens, name) == Some("only") {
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
            if keyword != "from" || tokens.get(next) != Some(&SqlToken::Mark(b',')) {
                break;
            }
            name = next + 1;
        }
    }
    used
}

/// Tables from the migrations, then a node for each file of queries with an edge to every
/// table it uses.
fn scan_sql(config: &Sql, sources: Vec<Source>, found: &mut Found) -> Result<(), String> {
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

    let mut tables: BTreeMap<String, String> = BTreeMap::new();
    for file in sources
        .iter()
        .filter(|s| is_migration(&s.path) && !s.path.ends_with(".down.sql"))
    {
        let text = read(file)?;
        let up = stop
            .find(&text)
            .map_or(text.as_str(), |m| &text[..m.start()]);
        apply_migration(up, &file.path, &mut tables);
    }
    for (table, created) in &tables {
        found.node(
            &format!("table:{table}"),
            Kind::Table,
            &format!("{TABLE}, created in {created}"),
        );
    }
    for file in sources.iter().filter(|s| !is_migration(&s.path)) {
        found.node(&file.path, Kind::File, SQL_QUERY_FILE);
        for table in tables_used(&read(file)?, &tables) {
            found.import(&file.path, &format!("table:{table}"));
        }
    }
    Ok(())
}
