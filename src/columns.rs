//! Which columns of a table a piece of SQL uses, and where it does not say.
//!
//! A column counts as used when its name stands in the SQL and may belong to a table the SQL
//! uses. A query may also take columns without writing them: `select *`, a whole row, an
//! insert without a list, or a list put together as the code runs. Then the table is
//! reported as used whole, so an answer can say "may use it" instead of leaving the code out.

use crate::code::{sql_names, word, Schema, SqlToken};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Uses {
    /// `(table, column)`.
    pub columns: BTreeSet<(String, String)>,
    /// Tables of which some columns are used without being written out.
    pub whole: BTreeSet<String>,
    /// Tables named only as the type of a row, as in `orders%rowtype`.
    pub rows: BTreeSet<String>,
}

/// Words that may follow a table's name and are no other name for it.
const NO_ALIAS: [&str; 38] = [
    "and",
    "as",
    "cross",
    "default",
    "do",
    "end",
    "except",
    "fetch",
    "for",
    "from",
    "full",
    "group",
    "having",
    "inner",
    "intersect",
    "into",
    "join",
    "left",
    "limit",
    "loop",
    "natural",
    "offset",
    "on",
    "order",
    "outer",
    "overriding",
    "returning",
    "right",
    "select",
    "set",
    "tablesample",
    "then",
    "union",
    "using",
    "values",
    "when",
    "where",
    "with",
];

/// Words after which a list of columns, or a condition on one, begins.
const BEFORE_COLUMN: [&str; 12] = [
    "and",
    "by",
    "distinct",
    "having",
    "not",
    "on",
    "or",
    "returning",
    "select",
    "set",
    "when",
    "where",
];

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn is_mark(tokens: &[SqlToken], at: usize, mark: u8) -> bool {
    tokens.get(at) == Some(&SqlToken::Mark(mark))
}

/// A table a query reads or writes.
struct Named {
    at: usize,
    table: String,
    alias: Option<(usize, String)>,
    /// After INTO, where a list of columns may follow.
    into: bool,
}

/// The tables with known columns that stand after FROM, JOIN, INTO, UPDATE or USING.
fn named(tokens: &[SqlToken], columns: &BTreeMap<String, BTreeSet<String>>) -> Vec<Named> {
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        let Some(keyword @ ("from" | "join" | "into" | "update" | "using")) = word(tokens, at)
        else {
            continue;
        };
        let mut name = at + 1;
        loop {
            if word(tokens, name) == Some("only") {
                name += 1;
            }
            let Some(table) = word(tokens, name).map(last) else {
                break;
            };
            let mut next = name + 1;
            if word(tokens, next) == Some("as") {
                next += 1;
            }
            let alias = word(tokens, next).filter(|w| !NO_ALIAS.contains(w));
            let alias = alias.map(|w| (next, w.to_string()));
            let after = next + usize::from(alias.is_some());
            if columns.contains_key(table) {
                found.push(Named {
                    at: name,
                    table: table.to_string(),
                    alias,
                    into: keyword == "into",
                });
            }
            if !matches!(keyword, "from" | "using") || !is_mark(tokens, after, b',') {
                break;
            }
            name = after + 1;
        }
    }
    found
}

/// Reads one piece of SQL. `rows` are the tables whose rows it is given as `new` and `old`,
/// which is how the function of a trigger sees them.
pub fn columns_used(source: &str, schema: &Schema, rows: &BTreeSet<String>) -> Uses {
    let columns = &schema.columns;
    let tokens = sql_names(source);
    let mut uses = Uses::default();

    let named = named(&tokens, columns);
    let mut tables: BTreeSet<&str> = rows.iter().map(String::as_str).collect();
    // What stands for a row of which tables: the table's own name, or another one.
    let mut row_of: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for row in ["new", "old"] {
        if !rows.is_empty() {
            row_of.insert(row, tables.clone());
        }
    }
    let mut declared = BTreeSet::new();
    for one in &named {
        tables.insert(&one.table);
        declared.insert(one.at);
        row_of.entry(&one.table).or_default().insert(&one.table);
        if let Some((at, alias)) = &one.alias {
            declared.insert(*at);
            row_of.entry(alias).or_default().insert(&one.table);
        }
        if one.into {
            // `into orders values (…)` and `into orders (select …)` have no list.
            let list = one.alias.as_ref().map_or(one.at, |(at, _)| *at) + 1;
            let has_list = is_mark(&tokens, list, b'(')
                && !matches!(word(&tokens, list + 1), Some("select" | "with" | "values"));
            let writes = one.at >= 2 && word(&tokens, one.at - 2) == Some("insert");
            if writes && !has_list && word(&tokens, list) != Some("default") {
                uses.whole.insert(one.table.clone());
            }
        }
    }
    for at in 0..tokens.len() {
        let Some(table) = word(&tokens, at).map(last) else {
            continue;
        };
        let row_type =
            is_mark(&tokens, at + 1, b'%') && word(&tokens, at + 2).is_some_and(|w| w == "rowtype");
        let cast = at >= 2 && is_mark(&tokens, at - 1, b':') && is_mark(&tokens, at - 2, b':');
        if columns.contains_key(table) && (row_type || cast) {
            uses.rows.insert(table.to_string());
            uses.whole.insert(table.to_string());
        }
    }

    // Whether a comma in the brackets around here divides columns, and not values.
    let mut lists = vec![true];
    for at in 0usize..=tokens.len() {
        let before = at.checked_sub(1);
        let mark_before = |mark| before.is_some_and(|b| is_mark(&tokens, b, mark));
        let word_before = before.and_then(|b| word(&tokens, b));
        let in_list = *lists.last().unwrap_or(&true);
        let starts_list = mark_before(b'(')
            && in_list
            && at >= 2
            && named.iter().any(|n| {
                n.into && (n.at == at - 2 || n.alias.as_ref().is_some_and(|(a, _)| *a == at - 2))
            });
        let at_column = word_before.is_some_and(|w| BEFORE_COLUMN.contains(&w))
            || (in_list && mark_before(b','))
            || starts_list;
        match tokens.get(at) {
            // The text ends where a column should come: the rest is added as the code runs.
            None => {
                if at_column {
                    uses.whole.extend(tables.iter().map(|t| t.to_string()));
                }
            }
            Some(SqlToken::Mark(b'(')) => {
                let query = matches!(word(&tokens, at + 1), Some("select" | "with"));
                let columns = named.iter().any(|n| {
                    let name = n.alias.as_ref().map_or(n.at, |(a, _)| *a);
                    n.into && name + 1 == at
                });
                lists.push(query || columns);
            }
            Some(SqlToken::Mark(b')')) => {
                if lists.len() > 1 {
                    lists.pop();
                }
            }
            Some(SqlToken::Mark(b'*')) => {
                let row = before
                    .filter(|_| mark_before(b'.'))
                    .and_then(|b| word(&tokens, b.checked_sub(1)?));
                if let Some(row) = row {
                    match row_of.get(last(row)) {
                        Some(of) => uses.whole.extend(of.iter().map(|t| t.to_string())),
                        None => uses.whole.extend(tables.iter().map(|t| t.to_string())),
                    }
                } else if mark_before(b',')
                    || matches!(
                        word_before,
                        Some("select" | "distinct" | "all" | "returning")
                    )
                {
                    uses.whole.extend(tables.iter().map(|t| t.to_string()));
                }
            }
            Some(SqlToken::Word(name)) if !declared.contains(&at) => {
                let column = last(name);
                let row = name.rsplit_once('.').map(|(front, _)| last(front));
                let of = row.and_then(|r| row_of.get(r)).unwrap_or(&tables);
                if column == "_" {
                    if row.is_some_and(|r| row_of.contains_key(r)) || (row.is_none() && at_column) {
                        uses.whole.extend(of.iter().map(|t| t.to_string()));
                    }
                    continue;
                }
                for table in of {
                    if columns.get(*table).is_some_and(|c| c.contains(column)) {
                        uses.columns.insert((table.to_string(), column.to_string()));
                    }
                }
                // A row used as a value, as in `to_jsonb(o)` or `select o from orders o`.
                let value = mark_before(b'(')
                    || mark_before(b',')
                    || matches!(word_before, Some("select" | "distinct" | "returning"));
                let ends = b"),:;";
                let ends = at + 1 == tokens.len()
                    || ends.iter().any(|m| is_mark(&tokens, at + 1, *m))
                    || matches!(word(&tokens, at + 1), Some("from" | "as" | "order"));
                if let Some(of) = row_of.get(name.as_str()).filter(|_| value && ends) {
                    uses.whole.extend(of.iter().map(|t| t.to_string()));
                }
            }
            _ => {}
        }
    }
    uses
}

/// Whether a query takes its table's name from the code as it runs.
pub fn table_unknown(source: &str) -> bool {
    let tokens = sql_names(source);
    let has = |wanted: &[&str]| {
        (0..tokens.len()).any(|at| word(&tokens, at).is_some_and(|w| wanted.contains(&w)))
    };
    has(&["select", "insert", "delete", "merge"])
        && (1..tokens.len()).any(|at| {
            matches!(word(&tokens, at - 1), Some("from" | "join" | "into"))
                && word(&tokens, at).is_some_and(|w| last(w) == "_")
        })
}
