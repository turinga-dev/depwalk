//! Level two, cut A: source files in, import edges and impact answers out.

use depwalk::code::{self, dart_directives, go_imports};
use depwalk::config::Config;
use depwalk::graph::{Graph, Kind, Snapshot};
use depwalk::{query, reader, render};
use std::path::{Path, PathBuf};

const CONFIG: &str = r#"
[[code]]
language = "go"
path = "backend"

[[code]]
language = "dart"
"#;

/// A small project on disk, removed when the test ends.
struct Project(PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let root = std::env::temp_dir().join(format!("depwalk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = Project(root);
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.0.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn root(&self) -> &Path {
        &self.0
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Go: server -> api -> store. Dart: app/main -> ui barrel -> ui/button -> ui/theme, and the
/// app's own home screen -> ui/button. `other/` is a second Go module and is not read.
const FILES: &[(&str, &str)] = &[
    ("backend/go.mod", "module example.com/shop/backend\n\ngo 1.22\n"),
    ("backend/cmd/server/main.go", "package main\n\nimport (\n\t\"fmt\"\n\tapi \"example.com/shop/backend/internal/api\"\n)\n\nfunc main() { fmt.Println(api.X) }\n"),
    ("backend/internal/api/api.go", "// Package api.\npackage api\n\nimport \"example.com/shop/backend/internal/store\"\n\nvar X = store.Y\n"),
    ("backend/internal/api/api_test.go", "package api_test\n\nimport (\n\t\"testing\"\n\n\t\"example.com/shop/backend/internal/api\"\n)\n"),
    ("backend/internal/store/store.go", "package store\n\nvar Y = 1\n"),
    ("backend/other/go.mod", "module example.com/other\n"),
    ("backend/other/x.go", "package other\n\nimport \"example.com/shop/backend/internal/store\"\n"),
    ("backend/.cache/skip.go", "package skip\n"),
    ("packages/ui/pubspec.yaml", "name: shop_ui # the widgets\nversion: 1.0.0\n"),
    ("packages/ui/lib/shop_ui.dart", "library;\n\nexport 'src/button.dart';\n"),
    ("packages/ui/lib/src/button.dart", "import 'package:flutter/material.dart';\nimport 'theme.dart';\n\nclass Button {}\n"),
    ("packages/ui/lib/src/theme.dart", "import 'dart:ui';\n\nconst x = 'import \\'nothing.dart\\';';\n"),
    ("apps/shop/pubspec.yaml", "name: shop\n"),
    ("apps/shop/lib/main.dart", "import 'package:shop_ui/shop_ui.dart';\nimport 'home.dart';\n\nvoid main() {}\n"),
    ("apps/shop/lib/home.dart", "import 'package:shop_ui/src/button.dart' show Button;\nimport 'package:shop/gone.dart';\n"),
    ("apps/shop/build/generated.dart", "import 'package:shop_ui/shop_ui.dart';\n"),
];

fn issue(number: u64, owner: &str, touch: &str) -> reader::Issue {
    reader::Issue {
        number,
        title: format!("Task {number}"),
        body: Some(format!("- **Owner:** {owner}\n- **May touch:** {touch}\n")),
        state: "OPEN".to_string(),
    }
}

fn graph(project: &Project) -> Graph {
    let config = Config::parse(CONFIG).unwrap();
    let issues = vec![
        issue(
            1,
            "ana",
            "`backend/internal/store/store.go`, `docs/notes.md`",
        ),
        issue(2, "ben", "`backend/cmd/`"),
        issue(3, "ana", "`packages/ui/lib/src/theme.dart`"),
        issue(4, "ben", "`apps/shop/lib/new_screen.dart`"),
    ];
    let tasks = reader::build(&config, issues, 0).unwrap();
    let code = code::scan(&config, project.root()).unwrap();
    Graph::new(Snapshot::new(tasks, code))
}

fn ids(g: &Graph, nodes: &[usize]) -> Vec<String> {
    nodes.iter().map(|&n| g.nodes[n].id.clone()).collect()
}

#[test]
fn go_imports_stop_at_the_first_declaration() {
    let source = "// Copyright.\n/* block */\npackage a\n\nimport \"one\"\nimport (\n\t_ \"two\" // why\n\t. \"three\"\n\tx `four`\n)\nimport y \"five\"\n\nvar s = \"import \\\"six\\\"\"\nimport \"seven\"\n";
    assert_eq!(go_imports(source), ["one", "two", "three", "four", "five"]);
    assert!(go_imports("not go at all").is_empty());
}

#[test]
fn dart_directives_take_every_branch_and_skip_part_of() {
    let source = "// A file.\n/* outer /* nested */ still */\n@TestOn('vm')\nlibrary shop.main;\n\nimport 'a.dart';\nimport \"b.dart\" as b show X;\nimport 'stub.dart'\n    if (dart.library.io) 'io.dart'\n    if (dart.library.html) 'web.dart';\nexport 'c.dart';\npart 'd.g.dart';\n\nclass A { final s = 'import e.dart'; }\nimport 'late.dart';\n";
    assert_eq!(
        dart_directives(source),
        [
            "a.dart",
            "b.dart",
            "stub.dart",
            "io.dart",
            "web.dart",
            "c.dart",
            "d.g.dart"
        ]
    );
    assert!(dart_directives("part of 'library.dart';\n\nclass B {}\n").is_empty());
}

#[test]
fn packages_and_files_become_nodes() {
    let project = Project::new("nodes", FILES);
    let g = graph(&project);
    let code: Vec<String> = g
        .nodes
        .iter()
        .filter(|n| n.kind.is_code())
        .map(|n| format!("{} ({})", n.id, n.title))
        .collect();
    assert_eq!(
        code,
        [
            "apps/shop (dart package)",
            "apps/shop/lib/home.dart (dart file)",
            "apps/shop/lib/main.dart (dart file)",
            "backend/cmd/server (go package)",
            "backend/internal/api (go package)",
            "backend/internal/store (go package)",
            "packages/ui (dart package)",
            "packages/ui/lib/shop_ui.dart (dart file)",
            "packages/ui/lib/src/button.dart (dart file)",
            "packages/ui/lib/src/theme.dart (dart file)",
        ],
        "the other module, the hidden directory and build/ are not read"
    );
    assert_eq!(g.count(Kind::Task), 4);
    assert_eq!(
        g.warnings,
        ["apps/shop/lib/home.dart: names package:shop/gone.dart, which is not in the checkout"]
    );
}

#[test]
fn impact_follows_go_imports_between_packages() {
    let project = Project::new("go", FILES);
    let g = graph(&project);
    let impact = query::impact(&g, &g.code_at("backend/internal/store"));
    assert_eq!(ids(&g, &impact.direct), ["backend/internal/api"]);
    assert_eq!(ids(&g, &impact.indirect), ["backend/cmd/server"]);
    assert_eq!(
        ids(&g, &impact.tasks_on_targets),
        ["#1"],
        "a Go file names its package"
    );
    assert_eq!(
        ids(&g, &impact.tasks_on_users),
        ["#2"],
        "a directory names what is under it"
    );

    let by_file = g.code_at("backend/internal/store/store.go");
    assert_eq!(ids(&g, &by_file), ["backend/internal/store"]);
}

#[test]
fn impact_follows_dart_imports_between_files() {
    let project = Project::new("dart", FILES);
    let g = graph(&project);
    let impact = query::impact(&g, &g.code_at("packages/ui/lib/src/theme.dart"));
    assert_eq!(ids(&g, &impact.direct), ["packages/ui/lib/src/button.dart"]);
    assert_eq!(
        ids(&g, &impact.indirect),
        [
            "apps/shop/lib/home.dart",
            "apps/shop/lib/main.dart",
            "packages/ui/lib/shop_ui.dart"
        ],
        "through the barrel file's export and the package: import"
    );
    assert_eq!(ids(&g, &impact.tasks_on_targets), ["#3"]);
    assert!(
        impact.tasks_on_users.is_empty(),
        "a file not written yet touches only its package"
    );

    let text = render::impact_text(&g, "packages/ui/lib/src/theme.dart", &impact, false);
    assert!(text.starts_with("packages/ui/lib/src/theme.dart (dart file)\nused by 4 files and packages, 1 of them directly, in 2 packages:\n  packages/ui  2 files, 1 directly\n  apps/shop  2 files, 0 directly\n"), "{text}");
}

#[test]
fn a_package_directory_names_everything_under_it() {
    let project = Project::new("dir", FILES);
    let g = graph(&project);
    let targets = g.code_at("packages/ui/");
    assert_eq!(targets.len(), 4, "the package and its three files");
    let impact = query::impact(&g, &targets);
    assert_eq!(
        ids(&g, &impact.direct),
        ["apps/shop/lib/home.dart", "apps/shop/lib/main.dart"]
    );
    assert!(impact.indirect.is_empty());

    let app = query::impact(&g, &g.code_at("apps/shop"));
    assert_eq!(
        ids(&g, &app.tasks_on_targets),
        ["#4"],
        "the new file's package"
    );
    assert!(g.code_at("apps/shop/lib/new_screen.dart").is_empty());
    assert!(g.code_at("docs").is_empty());
}

#[test]
fn the_fingerprint_changes_only_when_a_source_file_does() {
    let project = Project::new("fingerprint", FILES);
    let config = Config::parse(CONFIG).unwrap();
    let before = code::fingerprint(&config, project.root()).unwrap().unwrap();
    assert_eq!(
        code::fingerprint(&config, project.root()).unwrap().unwrap(),
        before
    );
    assert_eq!(
        code::scan(&config, project.root())
            .unwrap()
            .unwrap()
            .fingerprint,
        before
    );

    project.write("README.md", "not code\n");
    assert_eq!(
        code::fingerprint(&config, project.root()).unwrap().unwrap(),
        before
    );

    project.write("backend/internal/store/more.go", "package store\n");
    assert_ne!(
        code::fingerprint(&config, project.root()).unwrap().unwrap(),
        before
    );

    assert_eq!(
        code::fingerprint(&Config::default(), project.root()).unwrap(),
        None
    );
}

#[test]
fn level_one_answers_ignore_code() {
    let project = Project::new("levels", FILES);
    let g = graph(&project);
    let report = query::blockers(&g, None);
    assert_eq!(report.owners["ana"].open, 2);
    assert_eq!(report.owners["ana"].ready, 2);
    assert!(report.blockers.is_empty());
    assert_eq!(render::footer(&g, 0), "graph: 4 tasks (4 open), 0 external, built 0 min ago, 10 code nodes, 1 warnings (run `depwalk build` to see them)");
}

/// A contract file, the Go and Dart code generated from it, and code that uses those.
const CONTRACT: &[(&str, &str)] = &[
    ("proto/shop/v1/money.proto", "syntax = \"proto3\";\npackage shop.v1;\nimport \"google/protobuf/timestamp.proto\";\nmessage Money { string rpc = 1; }\n"),
    ("proto/shop/v1/orders.proto", "syntax = \"proto3\";\n// service Fake { rpc No(A) returns (B); }\nimport public \"shop/v1/money.proto\";\nservice OrderService {\n  rpc PlaceOrder(PlaceOrderRequest) returns (PlaceOrderResponse);\n  rpc CancelOrder(CancelOrderRequest) returns (CancelOrderResponse) {}\n}\nservice AuditService { rpc List(A) returns (stream B); }\n"),
    ("backend/go.mod", "module example.com/shop/backend\n"),
    ("backend/gen/shop/v1/orders.pb.go", "// Code generated by protoc-gen-go. DO NOT EDIT.\n// source: shop/v1/orders.proto\n\npackage shopv1\n"),
    ("backend/gen/shop/v1/money.pb.go", "// Code generated by protoc-gen-go. DO NOT EDIT.\n// source: shop/v1/money.proto\n\npackage shopv1\n"),
    ("backend/internal/orders/handler.go", "package orders\n\nimport shopv1 \"example.com/shop/backend/gen/shop/v1\"\n"),
    ("backend/internal/orders/dbgen/orders.sql.go", "// Code generated by sqlc. DO NOT EDIT.\n// source: orders.sql\n\npackage dbgen\n"),
    ("packages/api/pubspec.yaml", "name: shop_api\n"),
    ("packages/api/lib/src/gen/shop/v1/orders.pb.dart", "// This is a generated file - do not edit.\n//\n// Generated from shop/v1/orders.proto.\n\nimport 'dart:core';\n"),
    ("packages/api/lib/src/gen/google/timestamp.pb.dart", "// Generated from google/protobuf/timestamp.proto.\n"),
    ("packages/api/lib/shop_api.dart", "export 'src/gen/shop/v1/orders.pb.dart';\n"),
];

const CONTRACT_CONFIG: &str = r#"
[[code]]
language = "go"
path = "backend"

[[code]]
language = "dart"

[[code]]
language = "proto"
path = "proto"

[generated]
header_patterns = ['^//\s*[Ss]ource: (\S+)', '^// Generated from (\S+)\.$']
roots = ["proto", "{dir}/../queries"]
"#;

fn contract_graph(project: &Project) -> Graph {
    let config = Config::parse(CONTRACT_CONFIG).unwrap();
    let tasks = reader::build(&config, Vec::new(), 0).unwrap();
    Graph::new(Snapshot::new(
        tasks,
        code::scan(&config, project.root()).unwrap(),
    ))
}

#[test]
fn a_proto_outline_lists_imports_services_and_calls() {
    let outline = code::proto_outline(CONTRACT[1].1);
    assert_eq!(outline.imports, ["shop/v1/money.proto"]);
    assert_eq!(
        outline.labels,
        [
            "OrderService",
            "OrderService.PlaceOrder",
            "OrderService.CancelOrder",
            "AuditService",
            "AuditService.List"
        ]
    );
    assert!(
        code::proto_outline(CONTRACT[0].1).labels.is_empty(),
        "a field called rpc is no call"
    );
}

#[test]
fn a_contract_change_reaches_generated_code_and_its_users() {
    let project = Project::new("contract", CONTRACT);
    let g = contract_graph(&project);
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);

    let money = query::impact(&g, &g.code_at("proto/shop/v1/money.proto"));
    assert_eq!(
        ids(&g, &money.direct),
        ["backend/gen/shop/v1", "proto/shop/v1/orders.proto"],
        "the Go package generated from it, and the proto that imports it"
    );
    assert_eq!(
        ids(&g, &money.indirect),
        [
            "backend/internal/orders",
            "packages/api/lib/shop_api.dart",
            "packages/api/lib/src/gen/shop/v1/orders.pb.dart",
        ]
    );

    let text = render::impact_text(&g, "x", &money, false);
    assert!(
        text.contains("\n  backend/gen/shop/v1  directly\n"),
        "{text}"
    );
    assert!(
        text.contains("\n  proto/shop/v1  1 files, 1 directly\n"),
        "a proto file is counted by its directory: {text}"
    );
    assert!(
        text.contains("\n  packages/api  2 files, 0 directly\n"),
        "{text}"
    );
}

#[test]
fn a_call_name_finds_its_proto_file() {
    let project = Project::new("labels", CONTRACT);
    let g = contract_graph(&project);
    let orders = g.code_at("proto/shop/v1/orders.proto");
    assert_eq!(g.labelled("PlaceOrder"), orders);
    assert_eq!(g.labelled("OrderService.CancelOrder"), orders);
    assert_eq!(g.labelled("AuditService"), orders);
    assert!(g.labelled("Order").is_empty(), "part of a name is no match");
    assert!(g.code_at("PlaceOrder").is_empty());
}

/// Migrations, a file of queries, the code sqlc generated from it, and code that uses that.
const DATABASE: &[(&str, &str)] = &[
    ("backend/migrations/0001_init.sql", "-- +goose Up\nCREATE TABLE orders (id uuid PRIMARY KEY, note text DEFAULT 'DROP TABLE orders');\nCREATE TABLE IF NOT EXISTS public.\"order_lines\" (id uuid);\ncreate table old_carts (id uuid);\n/* CREATE TABLE in_a_comment (id uuid); */\nCREATE FUNCTION touch() RETURNS trigger AS $body$ BEGIN CREATE TABLE in_a_function (id int); END $body$ LANGUAGE plpgsql;\n\n-- +goose Down\nDROP TABLE orders;\nDROP TABLE order_lines;\n"),
    ("backend/migrations/0002_carts.sql", "-- +goose Up\nALTER TABLE old_carts RENAME TO carts;\nALTER TABLE orders RENAME COLUMN note TO remark;\nCREATE UNLOGGED TABLE scratch (id int);\nCREATE TABLE scratch_two (id int);\nDROP TABLE IF EXISTS scratch, scratch_two;\n"),
    ("backend/migrations/0003_undo.down.sql", "DROP TABLE carts;\n"),
    ("backend/internal/orders/queries/orders.sql", "-- name: GetOrder :one\nSELECT o.id, extract(epoch FROM o.made_at) FROM public.orders AS o\nJOIN order_lines l ON l.order_id = o.id WHERE o.remark = 'from carts' AND o.id = $1;\n"),
    ("backend/internal/orders/queries/carts.sql", "-- name: Move :exec\nWITH recent AS (SELECT id FROM old_carts)\nINSERT INTO carts (id) SELECT id FROM recent, orders o WHERE o.id = $1;\n-- UPDATE order_lines SET id = $1;\n"),
    ("backend/internal/orders/dbgen/carts.sql.go", "// Code generated by sqlc. DO NOT EDIT.\n// source: carts.sql\n\npackage dbgen\n"),
    ("backend/internal/orders/store.go", "package orders\n\nimport \"example.com/shop/backend/internal/orders/dbgen\"\n"),
];

fn database_graph(project: &Project) -> Graph {
    let config = format!(
        "{CONTRACT_CONFIG}\n[sql]\nmigrations = [\"backend/migrations\"]\nqueries = [\"backend\"]\n"
    );
    let config = Config::parse(&config).unwrap();
    let tasks = reader::build(&config, Vec::new(), 0).unwrap();
    Graph::new(Snapshot::new(
        tasks,
        code::scan(&config, project.root()).unwrap(),
    ))
}

fn database_project(name: &str) -> Project {
    let files: Vec<_> = CONTRACT.iter().chain(DATABASE).copied().collect();
    Project::new(name, &files)
}

#[test]
fn migrations_leave_the_tables_that_exist_now() {
    let project = database_project("tables");
    let g = database_graph(&project);
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);
    let tables: Vec<&str> = g
        .nodes
        .iter()
        .filter(|n| n.kind == Kind::Table)
        .map(|n| n.id.as_str())
        .collect();
    assert_eq!(
        tables,
        ["table:carts", "table:order_lines", "table:orders"],
        "created, renamed and dropped in order; nothing from a comment, a string, a function body or a down part"
    );
    let carts = &g.nodes[g.code_at("table:carts")[0]];
    assert_eq!(
        carts.title,
        "table, created in backend/migrations/0001_init.sql"
    );
    assert!(
        g.code_at("backend/migrations/0001_init.sql").is_empty(),
        "a migration is no query file"
    );
}

#[test]
fn a_table_change_reaches_its_queries_and_their_users() {
    let project = database_project("queries");
    let g = database_graph(&project);

    let lines = query::impact(&g, &g.code_at("table:order_lines"));
    assert_eq!(
        ids(&g, &lines.direct),
        ["backend/internal/orders/queries/orders.sql"],
        "a table named only in a comment of carts.sql is not used by it"
    );

    let carts = query::impact(&g, &g.code_at("table:carts"));
    assert_eq!(
        ids(&g, &carts.direct),
        ["backend/internal/orders/queries/carts.sql"],
        "a table named only inside a string of orders.sql is not used by it"
    );
    assert_eq!(
        ids(&g, &carts.indirect),
        ["backend/internal/orders", "backend/internal/orders/dbgen"],
        "the generated package, then the package that imports it"
    );

    let orders = query::impact(&g, &g.code_at("table:orders"));
    assert_eq!(
        ids(&g, &orders.direct),
        [
            "backend/internal/orders/queries/carts.sql",
            "backend/internal/orders/queries/orders.sql"
        ],
        "with a schema and an alias, and second in a comma list"
    );
}

/// Functions the migrations define, replace, drop and rename, and a file of queries that
/// calls one.
const FUNCTIONS: &[(&str, &str)] = &[
    ("backend/migrations/0004_functions.sql", "-- +goose Up\nCREATE FUNCTION order_total(target uuid) RETURNS int AS $$ SELECT count(*) FROM order_lines WHERE order_id = target $$ LANGUAGE sql;\nCREATE FUNCTION order_summary(target uuid) RETURNS int AS $$ SELECT 0 $$ LANGUAGE sql;\nCREATE FUNCTION gone(a int, b int) RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql;\nCREATE FUNCTION old_name() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql;\nREVOKE ALL ON FUNCTION order_total(uuid) FROM PUBLIC;\n"),
    ("backend/migrations/0005_summary.sql", "-- +goose Up\nCREATE OR REPLACE FUNCTION public.order_summary(target uuid) RETURNS int LANGUAGE sql AS $fn$ SELECT order_total(target) $fn$;\nDROP FUNCTION IF EXISTS gone(int, int);\nALTER FUNCTION old_name() RENAME TO new_name;\n\n-- +goose Down\nDROP FUNCTION order_summary(uuid);\n"),
    ("backend/internal/orders/queries/totals.sql", "-- name: Summary :one\nSELECT * FROM order_summary($1);\n-- new_name()\n"),
];

#[test]
fn a_function_is_a_node_between_its_tables_and_its_callers() {
    let files: Vec<_> = CONTRACT
        .iter()
        .chain(DATABASE)
        .chain(FUNCTIONS)
        .copied()
        .collect();
    let project = Project::new("functions", &files);
    let g = database_graph(&project);
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);
    let functions: Vec<&str> = g
        .nodes
        .iter()
        .filter(|n| n.kind == Kind::Function)
        .map(|n| n.id.as_str())
        .collect();
    assert_eq!(
        functions,
        [
            "function:new_name",
            "function:order_summary",
            "function:order_total",
            "function:touch"
        ],
        "created, replaced, dropped and renamed in order"
    );
    let summary = &g.nodes[g.code_at("function:order_summary")[0]];
    assert_eq!(
        summary.title,
        "function, defined in backend/migrations/0005_summary.sql"
    );

    let total = query::impact(&g, &g.code_at("function:order_total"));
    assert_eq!(
        ids(&g, &total.direct),
        ["function:order_summary"],
        "called in the body the function has now; naming it in REVOKE is no call"
    );
    assert_eq!(
        ids(&g, &total.indirect),
        ["backend/internal/orders/queries/totals.sql"]
    );

    let renamed = query::impact(&g, &g.code_at("function:new_name"));
    assert!(
        renamed.direct.is_empty(),
        "a call in a comment is no call: {:?}",
        ids(&g, &renamed.direct)
    );

    let lines = query::impact(&g, &g.code_at("table:order_lines"));
    assert_eq!(
        ids(&g, &lines.direct),
        [
            "backend/internal/orders/queries/orders.sql",
            "function:order_total"
        ],
        "a table reaches the function whose body reads it"
    );
    assert!(ids(&g, &lines.indirect)
        .iter()
        .any(|id| id == "backend/internal/orders/queries/totals.sql"));
}

/// Two specifications, a note, an archived note, and code that mentions their entries.
const PRODUCT: &[(&str, &str)] = &[
    ("docs/brd.md", "# Requirements\n\n| ID | Requirement |\n|---|---|\n| F-C-01 | **Place an order.** From the checkout (S-02). See F-C-02. |\n| F-C-02 | **Cancel an order.** Within an hour. |\n"),
    ("docs/screens.md", "# Screens\n\n### S-01 Cart\nShows the cart, for F-C-01.\n\n### S-02 Checkout\n"),
    ("docs/notes.md", "See F-C-02 and F-C-77, and ticket TS-01.\n"),
    ("docs/archive/old.md", "F-C-01 as it was.\n"),
    ("backend/go.mod", "module example.com/shop/backend\n"),
    ("backend/internal/orders/place.go", "package orders\n\n// Place implements F-C-01 on S-02.\nfunc Place() {}\n"),
    ("backend/gen/orders.pb.go", "// Code generated by protoc-gen-go. DO NOT EDIT.\n// source: orders.proto\n\n// F-C-02\npackage gen\n"),
    ("packages/ui/pubspec.yaml", "name: shop_ui\n"),
    ("packages/ui/lib/cart.dart", "// The cart, S-01.\n"),
    ("packages/ui/lib/app.dart", "import 'cart.dart';\n"),
];

const PRODUCT_CONFIG: &str = r#"
[[code]]
language = "go"
path = "backend"

[[code]]
language = "dart"

[generated]
header_patterns = ['^// source: (\S+)']

[cite]
documents = ["docs"]
exclude = ["archive"]

[[cite.kind]]
name = "requirement"
defined_in = ["docs/brd.md"]
definition = '^\| (F-[A-Z]+-\d+) \| \*\*(.+?)\*\*'
mention = '\bF-[A-Z]+-\d+\b'

[[cite.kind]]
name = "screen"
defined_in = ["docs/screens.md"]
definition = '^### (S-\d{2}) (.+)$'
mention = '(?:^|[^A-Za-z0-9-])(S-\d{2})\b'
"#;

fn product_graph(project: &Project, config: &str) -> Graph {
    let config = Config::parse(config).unwrap();
    let mut done = issue(2, "ben", "`docs/notes.md`");
    done.title = "Cart, first version (S-01)".to_string();
    done.state = "CLOSED".to_string();
    let mut open = issue(1, "ana", "`packages/ui/lib/cart.dart`");
    open.title = "Cart polish (S-01, S-09)".to_string();
    let tasks = reader::build(&config, vec![open, done], 0).unwrap();
    let code = code::scan(&config, project.root()).unwrap();
    Graph::new(Snapshot::new(tasks, code))
}

#[test]
fn specification_entries_are_nodes_with_their_titles() {
    let project = Project::new("entries", PRODUCT);
    let g = product_graph(&project, PRODUCT_CONFIG);
    let entries: Vec<(&str, &str)> = g
        .nodes
        .iter()
        .filter(|n| n.kind == Kind::Spec)
        .map(|n| (n.id.as_str(), n.title.as_str()))
        .collect();
    assert_eq!(
        entries,
        [
            ("F-C-01", "requirement: Place an order."),
            ("F-C-02", "requirement: Cancel an order."),
            ("S-01", "screen: Cart"),
            ("S-02", "screen: Checkout"),
        ]
    );
    assert_eq!(
        g.warnings,
        ["F-C-77 is mentioned in 1 files, first in docs/notes.md, but no document defines it"]
    );
    assert!(g.code_at("docs/archive/old.md").is_empty());
    assert_eq!(g.code_at("docs/notes.md").len(), 1, "a document is a node");

    let quiet = PRODUCT_CONFIG.replace(
        "mention = '\\bF-",
        "warn_undefined = false\nmention = '\\bF-",
    );
    assert!(product_graph(&project, &quiet).warnings.is_empty());

    let ignoring = PRODUCT_CONFIG.replace("[cite]\n", "[cite]\nignore = [\"docs/notes.md\"]\n");
    let g = product_graph(&project, &ignoring);
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);
    let cancel = query::impact(&g, &g.code_at("F-C-02"));
    assert!(
        cancel.cited_by.is_empty(),
        "an ignored file mentions nothing"
    );
    assert_eq!(g.code_at("docs/notes.md").len(), 1, "it is still a node");
}

#[test]
fn a_mention_is_an_edge_that_is_followed_one_step() {
    let project = Project::new("mentions", PRODUCT);
    let g = product_graph(&project, PRODUCT_CONFIG);
    let asked = |id: &str| query::impact(&g, &g.code_at(id));

    let place = asked("F-C-01");
    assert_eq!(
        ids(&g, &place.cited_by),
        ["backend/internal/orders", "docs/screens.md"],
        "a Go file stands for its package; the archive and the defining document do not count"
    );
    assert_eq!(
        ids(&g, &asked("F-C-02").cited_by),
        ["docs/notes.md"],
        "generated code is skipped, and so is the document that defines it"
    );
    assert_eq!(
        ids(&g, &asked("S-02").cited_by),
        ["backend/internal/orders", "docs/brd.md"]
    );

    let cart = asked("S-01");
    assert_eq!(
        ids(&g, &cart.cited_by),
        ["packages/ui/lib/cart.dart"],
        "not the file that imports cart.dart, and TS-01 is no mention of S-01"
    );
    assert!(cart.direct.is_empty() && cart.indirect.is_empty());
    assert_eq!(ids(&g, &cart.tasks_citing), ["#1"], "open tasks only");
    assert_eq!(
        render::impact_text(&g, "S-01", &cart, false),
        "S-01 (screen: Cart)\nmentioned by 1 files and packages, in 1 packages:\n  packages/ui  1 files\nopen tasks that mention it:\n  #1 ana | Cart polish (S-01, S-09)\n"
    );

    let file = asked("packages/ui/lib/cart.dart");
    assert_eq!(ids(&g, &file.cites), ["S-01"]);
    assert_eq!(ids(&g, &file.direct), ["packages/ui/lib/app.dart"]);
    let text = render::impact_text(&g, "x", &file, false);
    assert!(
        text.contains("\nmentions:\n  S-01 (screen: Cart)\n"),
        "{text}"
    );
}
