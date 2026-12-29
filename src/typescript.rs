//! What a TypeScript or JavaScript file imports and exports, and which file an import names.
//!
//! An index file that passes on the names of twenty others would make every one of its users
//! depend on all twenty. So an imported name is followed through `export … from` to the file
//! that declares it. A name that cannot be followed counts for everything it may come from:
//! an answer may then hold a file too many, never one too few.

use crate::code::{join, parent};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A path from a directory, worked out. The root is `.`, as everywhere in the graph.
fn resolve(dir: &str, path: &str) -> Option<String> {
    let found = crate::code::resolve(dir, path)?;
    Some(if found.is_empty() { ".".into() } else { found })
}

const SCRIPT: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Whether a file is code this reader reads.
pub fn is_script(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| SCRIPT.contains(&extension))
}

/// The files that say what an import path means.
pub fn is_manifest(name: &str) -> bool {
    name == "package.json" || name == "tsconfig.json" || name == "jsconfig.json"
}

/// The names one statement takes from another file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Names {
    /// Everything, or no name that can be told.
    All,
    Some(Vec<String>),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outline {
    /// `(path as written, names)`, for `import`, `import()` and `require()`.
    pub imports: Vec<(String, Names)>,
    /// `(name given out, path as written, name there)`, for `export { a as b } from`. The
    /// name there is `None` when the whole file goes out under one name.
    pub passed: Vec<(String, String, Option<String>)>,
    /// The paths of `export * from`.
    pub stars: Vec<String>,
    /// The names the file gives out that it holds itself.
    pub declared: BTreeSet<String>,
    /// The texts of strings and templates, any of which may be SQL. What a template works
    /// out as the code runs stands as `_`. A name given to a query builder, as in
    /// `.from("orders")`, stands as SQL that does not say which columns it uses.
    pub texts: Vec<String>,
}

struct Scanner<'a> {
    text: &'a [u8],
    at: usize,
    /// The last byte that is no space or comment. It tells a pattern from a division.
    before: u8,
    /// Where the last string ended, to join the parts of `"a" + b + "c"`.
    string_end: usize,
}

fn in_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        self.text[self.at.min(self.text.len())..].starts_with(text.as_bytes())
    }

    fn blank(&mut self) {
        loop {
            while self.peek().is_some_and(|b| b.is_ascii_whitespace()) {
                self.at += 1;
            }
            if self.starts_with("//") {
                while self.peek().is_some_and(|b| b != b'\n') {
                    self.at += 1;
                }
            } else if self.starts_with("/*") {
                self.at += 2;
                while self.at < self.text.len() && !self.starts_with("*/") {
                    self.at += 1;
                }
                self.at += 2;
            } else {
                return;
            }
        }
    }

    fn word(&mut self) -> String {
        let start = self.at;
        while self.peek().is_some_and(in_word) {
            self.at += 1;
        }
        if self.at > start {
            self.before = b'a';
        }
        String::from_utf8_lossy(&self.text[start..self.at]).into_owned()
    }

    /// The word after any blanks. When it is another one, the scanner stays where it is.
    fn take(&mut self, wanted: &str) -> bool {
        self.blank();
        let start = self.at;
        if self.word() == wanted {
            return true;
        }
        self.at = start;
        false
    }

    fn mark(&mut self, wanted: u8) -> bool {
        self.blank();
        let there = self.peek() == Some(wanted);
        if there {
            self.at += 1;
            self.before = wanted;
        }
        there
    }

    /// A quoted string that starts here. It ends with its line at the latest, so an
    /// apostrophe in the text of a page hides one line and not the rest of the file.
    fn string(&mut self) -> Option<String> {
        let quote = self.peek().filter(|b| matches!(b, b'"' | b'\''))?;
        self.at += 1;
        self.before = quote;
        let start = self.at;
        while let Some(byte) = self.peek() {
            if byte == quote {
                self.at += 1;
                let inside = &self.text[start..self.at - 1];
                return Some(String::from_utf8_lossy(inside).into_owned());
            }
            if byte == b'\n' {
                return None;
            }
            self.at += if byte == b'\\' { 2 } else { 1 };
        }
        None
    }

    /// Moves past a pattern such as `/['"]/`. It never runs over the end of its line.
    fn pattern(&mut self) {
        self.at += 1;
        let mut in_class = false;
        while let Some(byte) = self.peek() {
            match byte {
                b'\n' => break,
                b'\\' => self.at += 1,
                b'[' => in_class = true,
                b']' => in_class = false,
                b'/' if !in_class => {
                    self.at += 1;
                    break;
                }
                _ => {}
            }
            self.at += 1;
        }
        self.before = b'/';
    }

    /// Reads code up to the brace that closes it, or to the end of the file at the top.
    fn code(&mut self, top: bool, out: &mut Outline) {
        let mut depth = 0;
        loop {
            self.blank();
            let Some(byte) = self.peek() else { return };
            match byte {
                b'"' | b'\'' => {
                    let start = self.at;
                    if let Some(text) = self.string() {
                        self.text(start, unescape(&text), out);
                    }
                }
                b'`' => self.template(out),
                b'/' if b"(,=:[!&|?{;+>".contains(&self.before) || self.before == 0 => {
                    self.pattern()
                }
                b'{' | b'}' => {
                    if byte == b'}' && depth == 0 && !top {
                        self.at += 1;
                        return;
                    }
                    depth = if byte == b'{' {
                        depth + 1
                    } else {
                        // A stray brace at the top is a slip of this reader, not of the file.
                        std::cmp::max(depth - 1, 0)
                    };
                    self.at += 1;
                    self.before = byte;
                }
                _ if in_word(byte) => {
                    let member = self.before == b'.';
                    let word = self.word();
                    match word.as_str() {
                        _ if member => self.builder(&word, out),
                        "import" => self.import(top && depth == 0, out),
                        "require" => self.call(out),
                        "export" if top && depth == 0 => self.export(out),
                        "return" | "case" | "typeof" => self.before = b'(',
                        _ => {}
                    }
                }
                _ => {
                    self.at += 1;
                    self.before = byte;
                }
            }
        }
    }

    fn template(&mut self, out: &mut Outline) {
        let start = self.at;
        self.at += 1;
        let mut text = Vec::new();
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'`' => break,
                b'\\' => {
                    text.push(byte);
                    text.extend(self.peek());
                    self.at += 1;
                }
                b'$' if self.peek() == Some(b'{') => {
                    self.at += 1;
                    self.before = b'{';
                    self.code(false, out);
                    text.push(b'_');
                }
                _ => text.push(byte),
            }
        }
        self.text(start, unescape(&String::from_utf8_lossy(&text)), out);
        self.before = b'`';
    }

    /// Keeps a string that began at `start`. One added to the string before it goes on from
    /// there, with `_` for what the code puts between them.
    fn text(&mut self, start: usize, text: String, out: &mut Outline) {
        let between = &self.text[self.string_end.min(start)..start];
        let between = String::from_utf8_lossy(between);
        let between = between.trim();
        let added = self.string_end > 0
            && between.starts_with('+')
            && between.ends_with('+')
            && !between.contains([';', '{', '}']);
        self.string_end = self.at;
        match out.texts.last_mut().filter(|_| added) {
            Some(last) => {
                if between.len() > 1 {
                    last.push('_');
                }
                last.push_str(&text);
            }
            None => out.texts.push(text),
        }
    }

    /// A call such as `.from("orders")` or `.rpc("close_order")`. The scanner stays where it
    /// is, so what is between the brackets is read as any other code.
    fn builder(&mut self, method: &str, out: &mut Outline) {
        // What follows `.from("orders")` may read or write, so it stands for both.
        let (before, after) = match method {
            "rpc" => ("select ", "()"),
            "from" => ("merge into ", " where"),
            "selectFrom" | "innerJoin" | "leftJoin" | "rightJoin" | "fullJoin" => {
                ("select * from ", "")
            }
            "insertInto" => ("insert into ", ""),
            "updateTable" => ("update ", " set"),
            "deleteFrom" => ("delete from ", " where"),
            _ => return,
        };
        let (at, last) = (self.at, self.before);
        if self.mark(b'(') {
            self.blank();
            if let Some(name) = self.string() {
                out.texts.push(format!("{before}{name}{after}"));
            }
        }
        (self.at, self.before) = (at, last);
    }

    /// `import("x")` or `require("x")`. A path that is worked out as the code runs is not
    /// written in the source, so it is no edge.
    fn call(&mut self, out: &mut Outline) {
        if !self.mark(b'(') {
            return;
        }
        self.blank();
        if let Some(path) = self.string() {
            self.blank();
            if matches!(self.peek(), Some(b')' | b',')) {
                out.imports.push((path, Names::All));
            }
        }
    }

    fn from(&mut self) -> Option<String> {
        if !self.take("from") {
            return None;
        }
        self.blank();
        self.string()
    }

    fn import(&mut self, statement: bool, out: &mut Outline) {
        self.blank();
        if self.peek() == Some(b'(') {
            return self.call(out);
        }
        if !statement {
            return;
        }
        let start = self.at;
        if let Some(path) = self.string() {
            out.imports.push((path, Names::All));
            return;
        }
        // `import type from "x"` takes the default under the name `type`.
        for skip_type in [true, false] {
            self.at = start;
            if skip_type && !self.take("type") {
                continue;
            }
            if let Some(found) = self.clause() {
                out.imports.push(found);
                return;
            }
        }
        self.at = start;
    }

    /// What stands between `import` and the path, and the path.
    fn clause(&mut self) -> Option<(String, Names)> {
        let mut names = Vec::new();
        let mut all = false;
        loop {
            if self.mark(b'*') {
                if !self.take("as") {
                    return None;
                }
                self.blank();
                self.word();
                all = true;
            } else if self.mark(b'{') {
                names.extend(self.list()?.into_iter().map(|(there, _)| there));
            } else {
                self.blank();
                if self.word().is_empty() {
                    return None;
                }
                names.push("default".to_string());
            }
            if !self.mark(b',') {
                break;
            }
        }
        let path = self.from()?;
        Some((path, if all { Names::All } else { Names::Some(names) }))
    }

    /// `a, b as c }` as `(name in the file, name outside it)`.
    fn list(&mut self) -> Option<Vec<(String, String)>> {
        let mut found = Vec::new();
        loop {
            if self.mark(b'}') {
                return Some(found);
            }
            let mut words = Vec::new();
            loop {
                self.blank();
                let word = match self.peek()? {
                    b'"' | b'\'' => self.string()?,
                    _ => self.word(),
                };
                if word.is_empty() {
                    break;
                }
                words.push(word);
            }
            // `type a` marks a type, but `type` and `type as b` name something called type.
            if words.len() % 2 == 0 && words[..].first().is_some_and(|w| w == "type") {
                words.remove(0);
            }
            match words.as_slice() {
                [name] => found.push((name.clone(), name.clone())),
                [name, _, other] => found.push((name.clone(), other.clone())),
                _ => return None,
            }
            if !self.mark(b',') && self.peek() != Some(b'}') {
                return None;
            }
        }
    }

    fn export(&mut self, out: &mut Outline) {
        let start = self.at;
        for skip_type in [true, false] {
            self.at = start;
            if skip_type && !self.take("type") {
                continue;
            }
            if self.mark(b'*') {
                let name = self.take("as").then(|| {
                    self.blank();
                    self.word()
                });
                if let Some(path) = self.from() {
                    match name {
                        Some(name) => out.passed.push((name, path, None)),
                        None => out.stars.push(path),
                    }
                }
                return;
            }
            if self.mark(b'{') {
                let Some(list) = self.list() else { return };
                let after = self.at;
                match self.from() {
                    Some(path) => out.passed.extend(
                        list.into_iter()
                            .map(|(there, name)| (name, path.clone(), Some(there))),
                    ),
                    None => {
                        self.at = after;
                        out.declared.extend(list.into_iter().map(|(_, name)| name));
                    }
                }
                return;
            }
        }
        self.at = start;
        // A declaration: its name follows the words that say what it is. What it holds is
        // read by the caller, since it may import too.
        loop {
            self.blank();
            let here = self.at;
            match self.word().as_str() {
                "default" => {
                    out.declared.insert("default".into());
                    self.before = b'=';
                    return;
                }
                "const" | "let" | "var" | "function" | "class" | "interface" | "enum"
                | "namespace" | "type" | "declare" | "abstract" | "async" => {
                    self.mark(b'*');
                }
                "" => return,
                "import" => {
                    self.at = here;
                    return;
                }
                name => {
                    out.declared.insert(name.to_string());
                    return;
                }
            }
        }
    }
}

/// A string as the code sees it, near enough to read SQL in it.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'r' | 't' | '\n') => out.push(' '),
                Some(other) => out.push(other),
                None => {}
            },
            _ => out.push(c),
        }
    }
    out
}

/// Reads a whole file, since an export may stand anywhere at its top level.
pub fn outline(source: &str) -> Outline {
    let mut out = Outline::default();
    let mut scan = Scanner {
        text: source.as_bytes(),
        at: 0,
        before: 0,
        string_end: 0,
    };
    scan.code(true, &mut out);
    out
}

/// JSON as `tsconfig.json` may write it: with comments and commas before a closing bracket.
fn loose_json(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    let mut scan = Scanner {
        text: text.as_bytes(),
        at: 0,
        before: 0,
        string_end: 0,
    };
    let mut out: Vec<u8> = Vec::new();
    loop {
        scan.blank();
        let start = scan.at;
        match scan.peek() {
            None => break,
            Some(b'"') => {
                scan.string()?;
            }
            Some(byte) => {
                if matches!(byte, b'}' | b']') && out.last() == Some(&b',') {
                    out.pop();
                }
                scan.at += 1;
            }
        }
        out.extend(&scan.text[start..scan.at]);
    }
    serde_json::from_slice(&out).ok()
}

/// `paths` of a `tsconfig.json`: import patterns, and where each may lead.
type Paths = Vec<(String, Vec<String>)>;

/// The files and settings that decide what an import path means.
#[derive(Default)]
pub struct Modules {
    files: BTreeSet<String>,
    /// By directory.
    packages: BTreeMap<String, Value>,
    /// Directory by package name.
    names: BTreeMap<String, String>,
    configs: BTreeMap<String, Value>,
}

/// Where an import path leads.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    File(String),
    /// It should be in the checkout and is not.
    Missing,
    /// A package from elsewhere, or a file that is no code, such as a style sheet.
    Outside,
}

impl Modules {
    pub fn add_file(&mut self, path: &str) {
        self.files.insert(path.to_string());
    }

    /// Takes a `package.json` or a `tsconfig.json`; says so when it cannot be read.
    pub fn add_manifest(&mut self, path: &str, text: &str) -> Result<(), String> {
        let value = loose_json(text).ok_or(format!("{path}: not valid JSON, so not read"))?;
        let dir = parent(path).to_string();
        if path.ends_with("package.json") {
            if let Some(name) = value["name"].as_str() {
                self.names.insert(name.to_string(), dir.clone());
            }
            self.packages.insert(dir, value);
        } else {
            self.configs.insert(path.to_string(), value);
        }
        Ok(())
    }

    /// The nearest directory at or above a file's own that `there` holds for.
    fn above<T>(file: &str, there: impl Fn(&str) -> Option<T>) -> Option<T> {
        let mut dir = parent(file);
        loop {
            if let Some(found) = there(dir) {
                return Some(found);
            }
            if dir == "." {
                return None;
            }
            dir = parent(dir);
        }
    }

    /// The directory of the package a file belongs to.
    pub fn package_of(&self, file: &str) -> Option<String> {
        Self::above(file, |dir| {
            self.packages.contains_key(dir).then(|| dir.to_string())
        })
    }

    /// The file a path without a sure ending names, tried in the compiler's order.
    fn file(&self, path: &str) -> Option<String> {
        let known = |p: String| self.files.contains(&p).then_some(p);
        if let Some(found) = known(path.to_string()) {
            return Some(found);
        }
        // Code compiled in place is imported by the name it will have.
        for (written, sources) in [
            (".js", [".ts", ".tsx", ".d.ts"].as_slice()),
            (".jsx", &[".tsx"]),
            (".mjs", &[".mts", ".d.mts"]),
            (".cjs", &[".cts", ".d.cts"]),
        ] {
            if let Some(stem) = path.strip_suffix(written) {
                let mut sources = sources.iter();
                if let Some(found) = sources.find_map(|s| known(format!("{stem}{s}"))) {
                    return Some(found);
                }
            }
        }
        const ENDINGS: [&str; 9] = [
            ".ts", ".tsx", ".d.ts", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs",
        ];
        let with = |base: &str| ENDINGS.iter().find_map(|e| known(format!("{base}{e}")));
        with(path).or_else(|| with(&join(path, "index")))
    }

    /// An entry of `exports` or `imports`: a path, or one path for each condition.
    fn entry(&self, dir: &str, entry: &Value, star: &str) -> Option<String> {
        match entry {
            Value::String(path) => self.file(&resolve(dir, &path.replace('*', star))?),
            Value::Object(conditions) => {
                let mut each = conditions.values();
                each.find_map(|e| self.entry(dir, e, star))
            }
            Value::Array(list) => list.iter().find_map(|e| self.entry(dir, e, star)),
            _ => None,
        }
    }

    /// Looks `name` up in a table of patterns with at most one `*`; the longest wins.
    fn pattern<'a, T>(
        table: impl Iterator<Item = (&'a str, T)>,
        name: &'a str,
    ) -> Option<(T, &'a str)> {
        let mut best: Option<(usize, T, &str)> = None;
        for (pattern, value) in table {
            let (weight, star) = match pattern.split_once('*') {
                None if pattern == name => (usize::MAX, ""),
                Some((front, back)) => {
                    let rest = name.strip_prefix(front).and_then(|r| r.strip_suffix(back));
                    let Some(star) = rest else { continue };
                    (front.len(), star)
                }
                None => continue,
            };
            if best.as_ref().is_none_or(|(w, ..)| weight > *w) {
                best = Some((weight, value, star));
            }
        }
        best.map(|(_, value, star)| (value, star))
    }

    fn table(&self, dir: &str, table: &Value, name: &str) -> Option<String> {
        let entries = table.as_object()?.iter().map(|(k, v)| (k.as_str(), v));
        let (entry, star) = Self::pattern(entries, name)?;
        self.entry(dir, entry, star)
    }

    fn in_package(&self, dir: &str, inside: &str) -> Option<String> {
        let package = self.packages.get(dir)?;
        let exports = &package["exports"];
        let by_path = exports
            .as_object()
            .is_some_and(|o| o.keys().any(|k| k.starts_with('.')));
        if by_path {
            let name = if inside.is_empty() {
                ".".to_string()
            } else {
                format!("./{inside}")
            };
            return self.table(dir, exports, &name);
        }
        if !exports.is_null() {
            return self.entry(dir, exports, "").filter(|_| inside.is_empty());
        }
        if !inside.is_empty() {
            return self.file(&join(dir, inside));
        }
        ["types", "typings", "module", "main"]
            .iter()
            .find_map(|field| self.file(&resolve(dir, package[*field].as_str()?)?))
            .or_else(|| self.file(&join(dir, "index")))
    }

    /// The `paths` that hold for a file, as patterns from the root of the checkout, and the
    /// `baseUrl` when there is one. A config takes both from the one it extends.
    fn paths(&self, config: &str, depth: usize) -> (Paths, Option<String>) {
        let Some(value) = self.configs.get(config).filter(|_| depth < 10) else {
            return (Vec::new(), None);
        };
        let dir = parent(config);
        let extends = &value["extends"];
        let extended = extends.as_str().into_iter().chain(
            extends
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        );
        let (mut paths, mut base) = (Vec::new(), None);
        for other in extended.filter(|e| e.starts_with('.')) {
            let Some(other) = resolve(dir, other) else {
                continue;
            };
            let names = [
                other.clone(),
                format!("{other}.json"),
                join(&other, "tsconfig.json"),
            ];
            if let Some(found) = names.iter().find(|n| self.configs.contains_key(*n)) {
                let (more, its_base) = self.paths(found, depth + 1);
                if !more.is_empty() {
                    paths = more;
                }
                base = its_base.or(base);
            }
        }
        let options = &value["compilerOptions"];
        if let Some(own) = options["baseUrl"].as_str() {
            base = resolve(dir, own);
        }
        if let Some(own) = options["paths"].as_object() {
            let from = base.clone().unwrap_or_else(|| dir.to_string());
            let places = |list: &Value| -> Vec<String> {
                let list = list.as_array().into_iter().flatten();
                list.filter_map(|p| resolve(&from, p.as_str()?)).collect()
            };
            paths = own.iter().map(|(k, v)| (k.clone(), places(v))).collect();
        }
        (paths, base)
    }

    /// The file an import path means in `file`.
    pub fn target(&self, file: &str, written: &str) -> Target {
        // A bundler takes more after a question mark, such as `./logo.svg?url`.
        let written = written.split('?').next().unwrap_or("");
        let last = written.rsplit('/').next().unwrap_or("");
        let other_kind = |found: Option<String>| match found {
            Some(path) => Target::File(path),
            // `./cart.model` may be code; `./cart.css` is known to be none.
            None if last
                .rsplit_once('.')
                .is_some_and(|(stem, end)| !stem.is_empty() && NOT_CODE.contains(&end)) =>
            {
                Target::Outside
            }
            None => Target::Missing,
        };
        if written.starts_with("./") || written.starts_with("../") || matches!(written, "." | "..")
        {
            let path = resolve(parent(file), written);
            return other_kind(path.and_then(|p| self.file(&p)));
        }
        if written.starts_with('#') {
            let found = self.package_of(file).and_then(|dir| {
                let imports = &self.packages[&dir]["imports"];
                self.table(&dir, imports, written)
            });
            return found.map_or(Target::Outside, Target::File);
        }
        let config = Self::above(file, |dir| {
            ["tsconfig.json", "jsconfig.json"]
                .iter()
                .map(|name| join(dir, name))
                .find(|path| self.configs.contains_key(path))
        });
        let mut aliased = false;
        if let Some(config) = config {
            let (paths, base) = self.paths(&config, 0);
            let table = paths.iter().map(|(k, v)| (k.as_str(), v));
            if let Some((places, star)) = Self::pattern(table, written) {
                let mut places = places.iter();
                if let Some(found) = places.find_map(|p| self.file(&p.replace('*', star))) {
                    return Target::File(found);
                }
                // `*` alone matches every package too.
                aliased = star != written;
            }
            if let Some(found) = base.and_then(|b| self.file(&join(&b, written))) {
                return Target::File(found);
            }
        }
        let named = self.names.iter().find_map(|(name, dir)| {
            let rest = written.strip_prefix(name.as_str())?;
            let inside = rest.strip_prefix('/').or(rest.is_empty().then_some(""))?;
            Some((dir, inside))
        });
        match named {
            Some((dir, inside)) => other_kind(self.in_package(dir, inside)),
            None if aliased => other_kind(None),
            None => Target::Outside,
        }
    }
}

const NOT_CODE: [&str; 24] = [
    "css", "scss", "sass", "less", "json", "json5", "svg", "png", "jpg", "jpeg", "gif", "webp",
    "avif", "ico", "woff", "woff2", "ttf", "html", "md", "mdx", "txt", "wasm", "graphql", "sql",
];

/// Every file read, with what it imports and exports, and where each path leads.
pub struct Files<'a> {
    pub outlines: &'a BTreeMap<String, Outline>,
    pub modules: &'a Modules,
}

impl Files<'_> {
    fn file(&self, from: &str, written: &str) -> Option<String> {
        match self.modules.target(from, written) {
            Target::File(path) => Some(path),
            _ => None,
        }
    }

    /// The files that names taken from `file` come from: `file` itself, and those it passes
    /// the names on from.
    pub fn behind(&self, file: &str, names: &Names) -> BTreeSet<String> {
        let mut found = BTreeSet::from([file.to_string()]);
        let mut asked = BTreeSet::new();
        match names {
            Names::All => self.follow(file, None, &mut found, &mut asked),
            Names::Some(names) => {
                for name in names {
                    self.follow(file, Some(name), &mut found, &mut asked);
                }
            }
        }
        found
    }

    fn follow(
        &self,
        file: &str,
        name: Option<&str>,
        found: &mut BTreeSet<String>,
        asked: &mut BTreeSet<(String, Option<String>)>,
    ) {
        let Some(outline) = self.outlines.get(file) else {
            return;
        };
        if !asked.insert((file.to_string(), name.map(str::to_string)))
            || name.is_some_and(|n| outline.declared.contains(n))
        {
            return;
        }
        let mut pass = |written: &str, there: Option<&str>| {
            if let Some(next) = self.file(file, written) {
                found.insert(next.clone());
                self.follow(&next, there, found, asked);
            }
        };
        let mut told = false;
        for (given, written, there) in &outline.passed {
            if name.is_none_or(|n| n == given) {
                pass(written, there.as_deref());
                told = name.is_some();
            }
        }
        if told {
            return;
        }
        let giving: Vec<&String> = outline
            .stars
            .iter()
            .filter(|written| {
                let next = self.file(file, written);
                name.is_none_or(|n| next.is_some_and(|f| self.gives(&f, n, &mut BTreeSet::new())))
            })
            .collect();
        if !giving.is_empty() {
            giving.into_iter().for_each(|written| pass(written, name));
        } else if name.is_some_and(|n| n != "default") {
            // No file is known to declare the name, so any of them may.
            outline.stars.iter().for_each(|written| pass(written, None));
        }
    }

    /// Whether a file gives out a name, itself or through others.
    fn gives(&self, file: &str, name: &str, asked: &mut BTreeSet<String>) -> bool {
        let Some(outline) = self.outlines.get(file) else {
            return false;
        };
        if !asked.insert(file.to_string()) {
            return false;
        }
        outline.declared.contains(name)
            || outline.passed.iter().any(|(given, ..)| given == name)
            || outline.stars.iter().any(|written| {
                let next = self.file(file, written);
                next.is_some_and(|f| self.gives(&f, name, asked))
            })
    }
}
