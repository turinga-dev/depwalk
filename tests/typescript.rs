//! TypeScript files in, import edges and impact answers out. The files are made up.

use depwalk::code;
use depwalk::config::Config;
use depwalk::graph::{Graph, Snapshot, TaskStage};
use depwalk::typescript::{outline, Names};
use std::path::{Path, PathBuf};

/// A small project on disk, removed when the test ends.
struct Project(PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let root = std::env::temp_dir().join(format!("depwalk-ts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        Project(root)
    }

    fn graph(&self) -> Graph {
        graph(&self.0, "[[code]]\nlanguage = \"typescript\"\n")
    }

    fn graph_with_sql(&self) -> Graph {
        graph(
            &self.0,
            "[[code]]\nlanguage = \"typescript\"\n[sql]\nmigrations = [\"db\"]\n",
        )
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn graph(root: &Path, config: &str) -> Graph {
    let config = Config::parse(config).unwrap();
    let tasks = TaskStage {
        built_at: 0,
        source: String::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        aliases: Default::default(),
        warnings: Vec::new(),
        touches: Vec::new(),
        cites: Vec::new(),
    };
    Graph::new(Snapshot::new(tasks, code::scan(&config, root).unwrap()))
}

fn imports(g: &Graph, path: &str) -> Vec<String> {
    let node = g.find(path).unwrap_or_else(|| panic!("{path} is no node"));
    let mut ids: Vec<String> = g.imports[node]
        .iter()
        .map(|&n| g.nodes[n].id.clone())
        .collect();
    ids.sort();
    ids
}

fn some(names: &[&str]) -> Names {
    Names::Some(names.iter().map(|n| n.to_string()).collect())
}

#[test]
fn every_form_of_import_is_read() {
    let found = outline(
        r#"
import "./setup";
import cart, { type Item, add as put } from './cart';
import type { Price } from "./price";
import type from "./named-type";
import * as tax from "./tax"; // import "./comment"
/* import "./block" */
import { a, } from "./a"
const late = await import("./late");
const old = require("./old");
type T = typeof import("./types");
const skipped = import(path) + thing.import("./member") + import.meta.url;
"#,
    );
    let want = [
        ("./setup", Names::All),
        ("./cart", some(&["default", "Item", "add"])),
        ("./price", some(&["Price"])),
        ("./named-type", some(&["default"])),
        ("./tax", Names::All),
        ("./a", some(&["a"])),
        ("./late", Names::All),
        ("./old", Names::All),
        ("./types", Names::All),
    ];
    let want: Vec<_> = want.into_iter().map(|(p, n)| (p.to_string(), n)).collect();
    assert_eq!(found.imports, want);
}

#[test]
fn text_that_looks_like_an_import_is_not_one() {
    let found = outline(
        r#"
const code = `
import x from "./in-a-template";
${load(`nested ${import("./real")}`)}
export * from "./in-a-template";
`;
const pattern = /['"`]/;
const half = total / 2; const other = 1 / 3;
export const Page = () => <p>Don't stop {show("it's")} <br /></p>;
const sample = 'import y from "./in-a-string"';
function inner() { const s = "}"; }
export { tail } from "./tail";
"#,
    );
    assert_eq!(found.imports, [("./real".to_string(), Names::All)]);
    assert!(found.stars.is_empty());
    assert_eq!(
        found.passed.len(),
        1,
        "still in step at the end of the file"
    );
    assert!(found.declared.contains("Page"));
}

#[test]
fn every_form_of_export_is_read() {
    let found = outline(
        r#"
export * from "./all";
export * as money from "./money";
export { a, b as c, type D } from "./some";
export type { E } from "./types";
export const one = 1;
export async function two() {}
export function* three() {}
export abstract class Four {}
export interface Five { export: string }
export type Six = string;
export declare const enum Seven {}
const eight = 8;
export { eight, eight as nine };
export default function named() {}
"#,
    );
    assert_eq!(found.stars, ["./all"]);
    let passed: Vec<(&str, &str, Option<&str>)> = found
        .passed
        .iter()
        .map(|(name, path, there)| (name.as_str(), path.as_str(), there.as_deref()))
        .collect();
    assert_eq!(
        passed,
        [
            ("money", "./money", None),
            ("a", "./some", Some("a")),
            ("c", "./some", Some("b")),
            ("D", "./some", Some("D")),
            ("E", "./types", Some("E")),
        ]
    );
    let declared: Vec<&str> = found.declared.iter().map(String::as_str).collect();
    assert_eq!(
        declared,
        ["Five", "Four", "Seven", "Six", "default", "eight", "nine", "one", "three", "two"]
    );
}

const SHOP: &[(&str, &str)] = &[
    ("package.json", r#"{ "name": "shop", "workspaces": ["packages/*"] }"#),
    ("packages/core/package.json", r#"{ "name": "@shop/core", "exports": { ".": { "types": "./dist/index.d.ts", "import": "./src/index.ts" }, "./parts/*": "./src/*.ts" } }"#),
    ("packages/core/src/index.ts", "export * from './cart.js';\nexport { tax } from './tax';\nexport * from './more';\n"),
    ("packages/core/src/cart.ts", "export const cart = 1;\n"),
    ("packages/core/src/tax.ts", "import { rate } from './rate';\nexport const tax = rate;\n"),
    ("packages/core/src/rate.ts", "export const rate = 1;\n"),
    ("packages/core/src/more/index.ts", "export const { x, y } = make();\n"),
    ("apps/web/package.json", r##"{ "name": "web", "imports": { "#env": "./src/env.ts" } }"##),
    ("apps/web/tsconfig.json", "{\n  // comments and a last comma are fine here\n  \"extends\": \"../../tsconfig.base\",\n}\n"),
    ("tsconfig.base.json", "{}"),
    ("apps/web/src/env.ts", "export const env = 1;\n"),
    ("apps/web/src/cart-page.tsx", "import { cart } from '@shop/core';\nimport React from 'react';\nimport './page.css';\nimport logo from './logo.svg?url';\n"),
    ("apps/web/src/tax-page.tsx", "import { tax } from '@shop/core';\nimport { env } from '#env';\n"),
    ("apps/web/src/all-page.tsx", "import * as core from '@shop/core';\n"),
    ("apps/web/src/part-page.tsx", "import { rate } from '@shop/core/parts/rate';\nimport { gone } from './gone';\n"),
    ("apps/web/node_modules/@shop/core/index.ts", "import '../../../src/env';\n"),
];

#[test]
fn a_name_is_followed_through_an_index_file() {
    let project = Project::new("index", SHOP);
    let g = project.graph();
    let index = "packages/core/src/index.ts";
    assert_eq!(
        imports(&g, "apps/web/src/cart-page.tsx"),
        ["packages/core/src/cart.ts", index]
    );
    assert_eq!(
        imports(&g, "apps/web/src/tax-page.tsx"),
        ["apps/web/src/env.ts", index, "packages/core/src/tax.ts"]
    );
    assert_eq!(imports(&g, index), [""; 0], "passing on is not using");
}

#[test]
fn everything_at_once_reaches_every_file_behind_it() {
    let project = Project::new("all", SHOP);
    assert_eq!(
        imports(&project.graph(), "apps/web/src/all-page.tsx"),
        [
            "packages/core/src/cart.ts",
            "packages/core/src/index.ts",
            "packages/core/src/more/index.ts",
            "packages/core/src/tax.ts"
        ]
    );
}

#[test]
fn a_name_nobody_declares_counts_for_every_file_it_may_come_from() {
    let mut files = SHOP.to_vec();
    files.push(("apps/web/src/x.ts", "import { x } from '@shop/core';\n"));
    let project = Project::new("unknown", &files);
    let found = imports(&project.graph(), "apps/web/src/x.ts");
    assert!(found.contains(&"packages/core/src/more/index.ts".to_string()));
    assert!(!found.contains(&"packages/core/src/tax.ts".to_string()));
}

#[test]
fn only_a_missing_file_of_the_checkout_is_reported() {
    let project = Project::new("missing", SHOP);
    let g = project.graph();
    assert_eq!(
        imports(&g, "apps/web/src/part-page.tsx"),
        ["packages/core/src/rate.ts"]
    );
    assert_eq!(
        g.warnings,
        ["apps/web/src/part-page.tsx: names ./gone, which is not in the checkout"]
    );
    assert!(g
        .find("apps/web/node_modules/@shop/core/index.ts")
        .is_none());
    let node = g.find("apps/web/src/env.ts").unwrap();
    assert_eq!(g.group_of(node).0, "apps/web");
}

#[test]
fn tsconfig_paths_lead_to_files() {
    let project = Project::new(
        "paths",
        &[
            ("tsconfig.base.json", ""),
            ("config/tsconfig.json", "{ \"compilerOptions\": { /* shared */ \"baseUrl\": \"..\", \"paths\": { \"@/*\": [\"src/*\"], \"@/ui/*\": [\"design/*\"], }, } }"),
            ("tsconfig.json", r#"{ "extends": "./config/tsconfig.json" }"#),
            ("src/cart.ts", "import { b } from '@/ui/button';\nimport { p } from '@/price';\nimport x from 'design/button';\nimport '@/gone';\nimport '@other/package';\n"),
            ("src/price.ts", "export const p = 1;\n"),
            ("design/button.ts", "export const b = 1;\nexport default b;\n"),
        ],
    );
    let g = project.graph();
    assert_eq!(
        imports(&g, "src/cart.ts"),
        ["design/button.ts", "src/price.ts"]
    );
    assert_eq!(
        g.warnings,
        ["src/cart.ts: names @/gone, which is not in the checkout"]
    );
}

#[test]
fn files_that_pass_names_round_in_a_circle_end() {
    let project = Project::new(
        "circle",
        &[
            ("a.ts", "export * from './b';\nexport const a = 1;\n"),
            ("b.ts", "export * from './a';\nexport const b = 1;\n"),
            ("use.ts", "import { b, none } from './a';\n"),
        ],
    );
    assert_eq!(imports(&project.graph(), "use.ts"), ["a.ts", "b.ts"]);
}

const DATABASE: &[(&str, &str)] = &[
    ("db/1.sql", "create table shop.orders (id int);\ncreate table shop.lines (id int);\ncreate table shop.log (id int);\n\
create function shop.write_log() returns trigger language plpgsql as $$ begin insert into shop.log values (1); return new; end $$;\n\
create function shop.check_line() returns trigger language plpgsql as $$ begin return new; end $$;\n\
create function shop.close_order(int) returns void language sql as $$ update shop.orders set id = $1 $$;\n\
create function shop.old() returns trigger language plpgsql as $$ begin return new; end $$;\n\
create trigger log_it after update of id or delete on shop.orders for each row execute function shop.write_log();\n\
create trigger check_it before insert on shop.lines for each row execute procedure shop.check_line();\n\
create trigger old_one before insert on shop.lines for each row execute function shop.old();\n"),
    ("db/2.sql", "drop trigger old_one on shop.lines;\ncreate or replace view shop.open_orders as select o.id from shop.orders o;\n"),
];

fn with_database(name: &str, source: &str) -> Vec<String> {
    let mut files = DATABASE.to_vec();
    files.push(("src/a.ts", source));
    imports(&Project::new(name, &files).graph_with_sql(), "src/a.ts")
}

#[test]
fn sql_in_a_string_leads_to_tables_views_and_functions() {
    let source = r#"
import { query } from "somewhere";
await query("select shop.close_order($1)", [id]);
await query(`select l.id from shop.lines l join shop.open_orders o on o.id = ${id}`);
const sample = "Choose from orders"; // select * from shop.log
"#;
    assert_eq!(
        with_database("sql", source),
        ["function:close_order", "table:lines", "table:open_orders"]
    );
}

#[test]
fn a_write_leads_to_the_function_its_trigger_runs() {
    let writes = |name, sql: &str| with_database(name, &format!("run(\"{sql}\");\n"));
    assert_eq!(
        writes("insert", "insert into shop.lines\\nvalues (1)"),
        ["function:check_line", "table:lines"],
        "a dropped trigger runs nothing"
    );
    assert_eq!(
        writes("update", "update shop.orders set id = 2"),
        ["function:write_log", "table:orders"]
    );
    assert_eq!(
        writes("read", "select id from shop.orders"),
        ["table:orders"]
    );
    assert_eq!(
        writes("other", "insert into shop.orders values (1)"),
        ["table:orders"]
    );
    assert_eq!(
        writes(
            "upsert",
            "insert into shop.orders values (1) on conflict (id) do update set id = 2"
        ),
        ["function:write_log", "table:orders"]
    );
}

#[test]
fn functions_and_views_lead_on_to_what_they_use() {
    let g = Project::new("chain", DATABASE).graph_with_sql();
    assert_eq!(
        imports(&g, "function:close_order"),
        ["function:write_log", "table:orders"]
    );
    assert_eq!(imports(&g, "function:write_log"), ["table:log"]);
    assert_eq!(imports(&g, "table:open_orders"), ["table:orders"]);
}

#[test]
fn names_given_to_a_query_builder_are_read() {
    let source = r#"
await db.from("open_orders").select();
await db.rpc("close_order", { id });
await db.insertInto("lines").values(line).execute();
const list = Array.from("abc");
"#;
    assert_eq!(
        with_database("builder", source),
        [
            "function:check_line",
            "function:close_order",
            "table:lines",
            "table:open_orders"
        ]
    );
}

#[test]
fn a_name_put_together_as_the_code_runs_is_no_edge() {
    let source = "query(`select * from shop.${name}`); query(`select * from orders_${year}`);\n";
    assert_eq!(with_database("built", source), [""; 0]);
}
