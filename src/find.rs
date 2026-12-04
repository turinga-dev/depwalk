//! Word search over the project's documents: which file and line says it.
//!
//! The documents are read as they are on disk at the moment of the question, so an answer
//! never comes from the snapshot and is never out of date.

use crate::code;
use crate::config::Config;
use serde_json::{json, Value};
use std::path::Path;

/// How many lines the text answer lists unless everything is asked for.
const SHOWN: usize = 15;
/// The longest piece of a line the text answer prints.
const WIDTH: usize = 180;

/// A line that says the words.
#[derive(Debug)]
pub struct Hit {
    /// From the project root, with forward slashes.
    pub file: String,
    /// Counted from 1.
    pub line: usize,
    /// The headings the line sits under, outermost first, joined with ` > `, without the
    /// title of the document. For a heading, its own text is the last part.
    pub heading: String,
    pub text: String,
    pub is_heading: bool,
    /// How many of the words the line itself says.
    in_line: usize,
}

#[derive(Debug)]
pub struct Found {
    /// The words asked for, in lower case.
    pub words: Vec<String>,
    /// How many of the words each hit says. Less than all of them when no line says all.
    pub matched: usize,
    /// Headings first, then the lines that say most of the words themselves, each group in
    /// document order.
    pub hits: Vec<Hit>,
}

/// `## Title` outside a code block: its level and title.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let title = line[level..].strip_prefix(' ')?;
    (1..=6).contains(&level).then(|| (level, title.trim()))
}

/// The lines that say the words, in any letter case. A word counts for a line when the line
/// says it, or when a heading above the line does and the line says another of the words.
/// A word with a space in it is a phrase. When no line says every word, the lines that say
/// the most of them are returned.
pub fn search(config: &Config, root: &Path, words: &[String]) -> Result<Found, String> {
    let mut asked: Vec<String> = Vec::new();
    for word in words.iter().map(|w| w.trim().to_lowercase()) {
        if !word.is_empty() && !asked.contains(&word) {
            asked.push(word);
        }
    }
    if asked.is_empty() {
        return Err("find needs one or more words".into());
    }
    let documents = code::documents(config, root)?;
    if documents.is_empty() {
        return Err(
            "there are no documents to search; add [find] paths or [cite] documents to depwalk.toml"
                .into(),
        );
    }

    let mut hits: Vec<(usize, Hit)> = Vec::new();
    for (file, text) in &documents {
        let mut above: Vec<(usize, &str)> = Vec::new();
        let mut in_code = false;
        for (at, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.starts_with("```") {
                in_code = !in_code;
            }
            let title = heading(line).filter(|_| !in_code);
            if let Some((level, title)) = title {
                above.retain(|&(outer, _)| outer < level);
                above.push((level, title));
            }
            if line.is_empty() {
                continue;
            }
            let lower = line.to_lowercase();
            let in_line = asked.iter().filter(|w| lower.contains(w.as_str())).count();
            if in_line == 0 {
                continue;
            }
            // The title of the whole document says nothing about where in it the line is.
            let skip = usize::from(above.len() > 1 && above[0].0 == 1);
            let titles: Vec<&str> = above[skip..].iter().map(|&(_, title)| title).collect();
            let path = titles.join(" > ");
            let path_lower = path.to_lowercase();
            let matched = asked
                .iter()
                .filter(|w| lower.contains(w.as_str()) || path_lower.contains(w.as_str()))
                .count();
            hits.push((
                matched,
                Hit {
                    file: file.clone(),
                    line: at + 1,
                    heading: path,
                    text: line.to_string(),
                    is_heading: title.is_some(),
                    in_line,
                },
            ));
        }
    }

    let matched = hits.iter().map(|&(matched, _)| matched).max().unwrap_or(0);
    let mut hits: Vec<Hit> = hits
        .into_iter()
        .filter(|&(count, _)| count == matched)
        .map(|(_, hit)| hit)
        .collect();
    // The sort is stable, so each group keeps the order of the documents and their lines.
    hits.sort_by_key(|hit| (!hit.is_heading, asked.len() - hit.in_line));
    Ok(Found {
        words: asked,
        matched,
        hits,
    })
}

/// A piece of the line around the first of the words it says.
fn piece(text: &str, words: &[String]) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let length = text.chars().count();
    if length <= WIDTH {
        return text;
    }
    let lower = text.to_lowercase();
    let first = words
        .iter()
        .filter_map(|w| lower.find(w.as_str()))
        .min()
        .map_or(0, |byte| lower[..byte].chars().count());
    let start = first.saturating_sub(WIDTH / 3).min(length - WIDTH);
    let cut: String = text.chars().skip(start).take(WIDTH).collect();
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        cut.trim(),
        if start + WIDTH < length { "…" } else { "" }
    )
}

pub fn text(found: &Found, all: bool) -> String {
    let asked = found.words.join(" ");
    if found.hits.is_empty() {
        return format!("no document says \"{asked}\"\n");
    }
    let mut files: Vec<&str> = found.hits.iter().map(|hit| hit.file.as_str()).collect();
    files.dedup();
    files.sort_unstable();
    files.dedup();
    let count = format!("{} lines in {} documents", found.hits.len(), files.len());
    let mut out = if found.matched == found.words.len() {
        format!("\"{asked}\": {count}\n")
    } else {
        format!(
            "no line says all of \"{asked}\"; {count} say {} of the {} words\n",
            found.matched,
            found.words.len()
        )
    };
    let shown = if all {
        found.hits.len()
    } else {
        found.hits.len().min(SHOWN)
    };
    for hit in &found.hits[..shown] {
        out.push_str(&format!("{}:{}", hit.file, hit.line));
        if !hit.heading.is_empty() {
            out.push_str(&format!("  [{}]", hit.heading));
        }
        out.push('\n');
        if !hit.is_heading {
            out.push_str(&format!("    {}\n", piece(&hit.text, &found.words)));
        }
    }
    if shown < found.hits.len() {
        out.push_str(&format!(
            "… {} more; add a word to narrow it, or --all\n",
            found.hits.len() - shown
        ));
    }
    out
}

pub fn json(found: &Found) -> Value {
    let hits: Vec<Value> = found
        .hits
        .iter()
        .map(|hit| {
            json!({
                "file": hit.file,
                "line": hit.line,
                "heading": hit.heading,
                "text": hit.text,
            })
        })
        .collect();
    json!({
        "words": found.words,
        "matched": found.matched,
        "total": found.hits.len(),
        "hits": hits,
    })
}
