# depwalk

Walk a project's dependency graph and ask what blocks what in one call.

**Status: early.** Level one, the task graph, works, and so does the first part of level two: Go, Dart and TypeScript imports at package and file level, proto files with the code generated from them, database tables and functions with the queries that use them, and the requirements and screens that code and tasks mention. depwalk is being built for one project first and will be opened up for wider use once it has proved itself there. Commands, the config file and the snapshot format may still change.

## What it does

depwalk builds a graph from sources a project already has, then answers questions from memory. Level one reads GitHub issues or Jira tickets: each task is a node, each task it waits on is an edge, and each thing it waits on outside the project (an approval, an account, a device) is an external node.

```
$ depwalk deps 214
#214 ana | Cancel a subscription from the account screen
waits on:
  #212 ana | Subscription checkout on the server
    #209 ben | Contract for the recurring payment
      hold:D-7 | D-7: which payment product carries the subscription
    hold:D-7 (listed above)
  #198 ben | Account screen layout
root causes outside the project:
  hold:D-7 | D-7: which payment product carries the subscription
tasks in the chain that can start now:
  #198 ben | Account screen layout
graph: 120 tasks (64 open), 9 external, built 2 min ago
```

| Command | Answers |
|---|---|
| `depwalk build` | Reads the sources, writes the snapshot, and prints what it could not read. |
| `depwalk deps <node>` | What the node waits on, down to the root cause. |
| `depwalk blocks <node>` | The open tasks that wait on the node, directly and further down. |
| `depwalk blockers` | Where each owner's tasks stand, and the external dependencies ranked by how many open tasks each holds up. |
| `depwalk find <words>` | The lines of the project's documents that say the words, each with its file, line and the headings above it. |
| `depwalk impact <path>` | The code that imports a file, package or directory, directly and further down, and the open tasks that may change it or the code using it. Also takes a call, a table, a database function or a specification entry by name. |

A node is an issue number (`214` or `#214`), a Jira key (`SHOP-12`), an alias, or a hold id as the other commands print it (`hold:D-7`, or `D-7`). `impact` takes a path from the project root.

```
$ depwalk impact packages/ui/lib/src/theme.dart
packages/ui/lib/src/theme.dart (dart file)
used by 212 files and packages, 31 of them directly, in 3 packages:
  packages/ui  48 files, 31 directly
  packages/checkout  96 files, 0 directly
  apps/shop  68 files, 0 directly
open tasks that may change it:
  #231 ana | Dark theme colours
open tasks that may change code using it:
  #214 ana | Cancel a subscription from the account screen
graph: 120 tasks (64 open), 9 external, built 2 min ago, 540 code nodes
```

## Code

With a `[[code]]` entry in `depwalk.toml`, depwalk also reads source files. It works at package and file level: an import is written in the source or it is not, so every edge is exact. It runs no compiler, and for Go and Dart it reads only the import section at the top of each file.

| Language | Nodes | Edges |
|---|---|---|
| Go | Each directory with `.go` files is a package. | An import of a path inside the module named in `go.mod`. |
| Dart | Each directory with `pubspec.yaml` is a package; each `.dart` file under it is a file. | An `import`, `export` or `part` of a file in the checkout, by relative path or `package:` name, with every branch of a conditional import. |
| TypeScript | Each directory with `package.json` is a package; each TypeScript or JavaScript file under it is a file. | An `import`, `import()` or `require()` of a file in the checkout: by relative path, by the name of a package in the checkout and its `exports`, or by the `paths` and `baseUrl` of `tsconfig.json`. |
| Proto | Each `.proto` file is a file that carries the names of its services and calls. | An `import` of another proto file under the entry's path. |

**Index files.** In TypeScript, one file often passes on the names of many others. A name imported from it is followed through `export … from` to the file that declares it, so a change to one of those files reaches only the code that takes something from it, unless the index file uses it itself. When a name cannot be followed, or everything is imported at once, the import counts for every file it may come from: an answer may then hold a file too many, never one too few. The file that only passes a name on is not listed itself, because it does not use it. An import whose path is worked out as the code runs, such as `import(path)` or `import.meta.glob`, is not read.

**Generated code.** A generated file names its source in a header comment, such as `// source: shop/v1/orders.proto`. With the header patterns in `[generated]`, that line becomes an edge from the generated file (for Go, from its package) to the source. A change to a proto file then reaches the code generated from it and everything that imports that code. Go is counted by package and Dart by file, so the Go side is the coarser one: a package that holds the code of several proto files depends on all of them.

**Database.** With a `[sql]` section, each table is a node and each file of queries is a file that uses the tables it names. The tables are those the migrations leave: `CREATE TABLE`, `DROP TABLE` and `ALTER TABLE … RENAME TO` are applied in file-name order. A query file uses a table when the table's name follows `FROM`, `JOIN`, `INTO`, `UPDATE`, `USING` or `TRUNCATE`; a name that is no known table, such as a subquery's, makes no edge. Code generated from a query file (by sqlc, for example) joins it through its header comment, so a change to a table reaches its queries, the generated code and everything that imports it. A function or procedure the migrations define is a node too, `function:<name>`: `CREATE`, `CREATE OR REPLACE`, `DROP` and `ALTER … RENAME TO` are applied in the same order, and functions that differ only in their arguments are one node. A query file uses a function when it calls it, and the dollar-quoted body of a function is read the same way, so a change to a table reaches the functions that read it and the queries that call those. A view is a node as `table:<name>`, with edges to what its query uses. A trigger makes no node: whatever inserts into, updates, deletes from or truncates its table gets an edge to the function the trigger runs.

SQL inside the strings and templates of TypeScript files is read the same way, so a change to a table, a view or a function reaches the code that queries it. So are names given to a query builder, such as `.from("orders")`, `.rpc("close_order")` or `.insertInto("orders")`. A table name put together as the code runs cannot be followed, so the build warns about it. The models of an ORM, and a function name put together as the code runs, are not found and give no warning.

**Columns.** Each column the migrations leave is a node as `column:<table>.<column>`, and `depwalk impact orders.state` lists the queries, functions and code that name it. When a query does not say which of its tables a column belongs to, it counts for each table that has one of that name. Some queries use columns without writing them out: `select *`, a whole row, an insert without a list, a list put together as the code runs, or a query builder. They are listed apart, as code that may be affected. Indexes, constraints, defaults and policies of the migrations are not read, and a view's own columns are not nodes.

SQL inside strings of Go and Dart is not read.

**Specifications.** With a `[cite]` section, each entry a specification defines, such as a requirement or a screen, is a node named by its id, and each document is a node. A file that mentions an entry's id gets an edge to it: a document, a source file of any configured language (a Go file stands for its package), or an open task. Generated code is skipped, because its source carries the mention. `depwalk impact R-12` then lists what mentions the entry, and `impact` on a file lists the entries it mentions. A mention is a weaker edge than an import: it says the two belong together, so it is followed one step and no further. An id that is mentioned but defined nowhere is a warning; a file that writes made-up ids on purpose, such as a test of the ids, goes in `ignore`.

**Lookup by name.** `depwalk impact PlaceOrder` finds the proto file that declares that call. A service name, or `Service.Call`, works too, and so does the name of a table or a database function: `depwalk impact orders`.

**Finding by words.** `depwalk find refund deposit` lists the lines of the documents that say every word, in any letter case, as `file:line` with the headings the line sits under, without the document's title. A word also counts for a line when a heading above it says the word and the line says another of the words, so a rule is found under its section's name. Quote a phrase to keep it together: `depwalk find "within five days"`. Headings come first, then the lines that say the most words themselves. When no line says every word, the lines that say the most of them are listed and the answer says so. The documents are read from disk at the moment of the question: `find` uses no snapshot and no network, so it always matches the checkout. It searches the `[find]` paths, or the `[cite]` documents when none are given.

A task joins the code through the paths in its **May touch** line: a file, a directory (everything under it), a Go file (its package), or a file not written yet (the package it will sit in).

The code part of the snapshot is rebuilt whenever a source file is added, removed or changed, so an `impact` answer always matches the checkout. This needs no network. Where the tasks have never been read and cannot be, such as on a machine without the sign-in, `impact` answers from the code alone and says that open tasks are not listed.

| Option | Effect |
|---|---|
| `--json` | Prints JSON. |
| `--fresh` | Rebuilds the snapshot before answering. |
| `--owner <name>` | `blockers`: counts only this owner's tasks. |
| `--all` | `blockers`, `impact` and `find`: lists everything, not only the first lines. |
| `--config <file>` | Uses this config file. |
| `--from <file>` | Builds from a saved `gh issue list --json number,title,body,state` file, or a saved Jira search, without calling either. |

Only open nodes hold work back: a closed task is skipped, and an external node stays open for as long as an open task names it.

## Principles

- **Generated, never hand-written.** Every node and edge comes from text in a source. The snapshot is a build output; do not commit it.
- **No model in the build.** Readers are deterministic, so a build is exact, repeatable and costs no tokens. What a reader cannot turn into an edge is reported as a warning, not guessed.
- **Slow write, fast read.** The build does the slow work once (a few seconds for a GitHub call). Each query loads the snapshot into memory and answers in milliseconds.
- **The project describes its own format.** `depwalk.toml` says which issues are nodes and which lines make edges. depwalk holds no project-specific code.

## Install

Download the binary for your platform from the [releases](https://github.com/turinga-dev/depwalk/releases) and put it on your `PATH`, or build it with `cargo install --git https://github.com/turinga-dev/depwalk`.

The build step calls the [GitHub CLI](https://cli.github.com/) (`gh`), which must be installed and signed in, or Jira when the tasks are there. Queries need nothing but the snapshot.

## Configure

Put `depwalk.toml` at the root of the project. depwalk looks for it in the working directory and then in each directory above. Every key is optional; the values below are the defaults unless a comment says otherwise.

```toml
[source]
kind = "github"               # or "jira", see "Tasks from Jira"
# repo = "owner/name"         # default: the repository of the working directory
label = "task"                # issues with this label are the task nodes

[task]
# The line that carries a field. {name} is replaced by the field's name and the first
# capture group is its value. The default matches "- **After:** #12, #15".
field_line = '^- \*\*{name}:\*\*[ \t]*(.*)$'
owner_field = "Owner"         # its first word, in lower case, is the owner
depends_field = "After"       # names the tasks this one waits on
hold_field = "Hold"           # names what this task waits on outside the project
# What a reference to a task looks like in depends_field. A match that starts with # is an
# issue number; any other match is looked up as an alias.
ref_patterns = ['#\d+']
# alias_pattern = '^(T-\d+):' # no default: matched on the title, group 1 is another name
touch_field = "May touch"     # names the paths the task may change
touch_pattern = '`([^`]+)`'   # what a path looks like in touch_field; group 1 is the path

[hold]
ignore = []                   # a hold matching one of these is not a hold, e.g. ['^<']
# When a pattern matches, the match names the node, so holds worded differently meet at one
# node. Without a match, holds with the same text share a node named by a short hash.
key_patterns = []             # e.g. ['\bD-\d+\b'] for decision ids

[snapshot]
path = ".depwalk/graph.json"  # relative to depwalk.toml; add .depwalk/ to .gitignore
max_age_minutes = 15          # a query re-reads the tasks when they are older than this

# One entry per body of code. There is none by default, and the graph then holds tasks only.
[[code]]
language = "go"               # "go", "dart", "typescript" or "proto"
path = "backend"              # Go: the directory holding go.mod. Default: "."
exclude = ["build", "node_modules"]  # directory names not read; dot-directories never are

[[code]]
language = "dart"
path = "."                    # Dart: a directory above every pubspec.yaml to read

[[code]]
language = "typescript"
path = "."                    # TypeScript: a directory above every package.json to read

[[code]]
language = "proto"
path = "proto"                # Proto: the root that imports are written from

[generated]
# Matched against each of a file's first lines; group 1 is the path of its source.
header_patterns = []          # e.g. ['^//\s*[Ss]ource: (\S+)', '^// Generated from (\S+)\.$']
# Where that path may start from, tried in order. {dir} is the generated file's directory.
roots = ["."]                 # e.g. ["proto", "{dir}/../queries"]
header_lines = 12             # how many lines from the top are looked at

# Tables and the files of queries that use them. Both lists are empty by default.
[sql]
migrations = ["db/migrations"]   # directories of migration files, read in name order
queries = ["backend"]            # every other .sql file under these is a file of queries
# A migration is read up to the first line that matches, so what undoes it is not applied.
# Files named *.down.sql are never read.
migration_stop = '^--\s*\+goose\s+Down'

# What `depwalk find` searches. With no paths, the [cite] documents are searched.
[find]
paths = ["docs", "README.md"]  # directories of .md files, and single files
exclude = ["archive"]          # directory names under them that are not searched

# Entries of the specifications and where they are mentioned. Nothing is read by default.
[cite]
documents = ["docs"]          # every .md file under these is a document
exclude = ["archive"]         # directory names under them that are not read
ignore = []                   # files and directories whose mentions are not read

[[cite.kind]]                 # one per kind of entry
name = "requirement"
defined_in = ["docs/requirements.md"]
# Matched on each line: group 1 is the id and group 2, when there is one, the title.
definition = '^\| (R-\d+) \| \*\*(.+?)\*\*'
# A mention anywhere. With a group, the mention is group 1; without, the whole match.
mention = '\bR-\d+\b'
warn_undefined = true         # false: an id no document defines is not a warning
```

### Tasks from Jira

```toml
[source]
kind = "jira"
url = "https://api.atlassian.com/ex/jira/<cloud id>"  # or https://<site>.atlassian.net
jql = "project = SHOP"        # finished tickets too, so a link to one resolves
waits_on = ["is blocked by"]  # the default: links as they read on the ticket that waits
```

Each ticket the search finds is a task named by its key, and each link in `waits_on` is an edge. A ticket is closed when its status is in Jira's "Done" category. The assignee's first name is the owner, unless the description has an owner field. The other `[task]` fields and holds are read from the description, as for an issue.

depwalk only reads from Jira. It takes the sign-in from the environment, `DEPWALK_JIRA_EMAIL` and `DEPWALK_JIRA_TOKEN`, and sends it only to Atlassian. Use an [API token with scopes](https://support.atlassian.com/atlassian-account/docs/manage-api-tokens-for-your-atlassian-account/) that has `read:jira-work` alone; such a token needs the `api.atlassian.com` address. The request goes through `curl`, which Windows, macOS and most Linux systems already have.

If the tasks cannot be re-read, for example offline, a query answers from the last build and says so; the footer shows its age.

## Develop

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`src/query.rs` works on an in-memory graph and never touches a file or the network, so another front end, such as a long-running server, can reuse it unchanged. A version tag (`v0.1.0`) builds the release binaries.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT), at your option.
