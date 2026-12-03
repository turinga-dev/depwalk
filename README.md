# depwalk

Walk a project's dependency graph and ask what blocks what in one call.

**Status: early.** Level one, the task graph, works. depwalk is being built for one project first and will be opened up for wider use once it has proved itself there. Commands, the config file and the snapshot format may still change.

## What it does

depwalk builds a graph from sources a project already has, then answers questions from memory. Level one reads GitHub issues: each task issue is a node, each task it waits on is an edge, and each thing it waits on outside the project (an approval, an account, a device) is an external node.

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

A node is an issue number (`214` or `#214`), an alias, or a hold id as the other commands print it (`hold:D-7`, or `D-7`).

| Option | Effect |
|---|---|
| `--json` | Prints JSON. |
| `--fresh` | Rebuilds the snapshot before answering. |
| `--owner <name>` | `blockers`: counts only this owner's tasks. |
| `--all` | `blockers`: lists every external dependency, not the first ten. |
| `--config <file>` | Uses this config file. |
| `--from <file>` | Builds from a saved `gh issue list --json number,title,body,state` file, without calling GitHub. |

Only open nodes hold work back: a closed task is skipped, and an external node stays open for as long as an open task names it.

## Principles

- **Generated, never hand-written.** Every node and edge comes from text in a source. The snapshot is a build output; do not commit it.
- **No model in the build.** Readers are deterministic, so a build is exact, repeatable and costs no tokens. What a reader cannot turn into an edge is reported as a warning, not guessed.
- **Slow write, fast read.** The build does the slow work once (a few seconds for a GitHub call). Each query loads the snapshot into memory and answers in milliseconds.
- **The project describes its own format.** `depwalk.toml` says which issues are nodes and which lines make edges. depwalk holds no project-specific code.

## Install

Download the binary for your platform from the [releases](https://github.com/turinga-dev/depwalk/releases) and put it on your `PATH`, or build it with `cargo install --git https://github.com/turinga-dev/depwalk`.

The build step calls the [GitHub CLI](https://cli.github.com/) (`gh`), which must be installed and signed in. Queries need nothing but the snapshot.

## Configure

Put `depwalk.toml` at the root of the project. depwalk looks for it in the working directory and then in each directory above. Every key is optional; the values below are the defaults unless a comment says otherwise.

```toml
[source]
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

[hold]
ignore = []                   # a hold matching one of these is not a hold, e.g. ['^<']
# When a pattern matches, the match names the node, so holds worded differently meet at one
# node. Without a match, holds with the same text share a node named by a short hash.
key_patterns = []             # e.g. ['\bD-\d+\b'] for decision ids

[snapshot]
path = ".depwalk/graph.json"  # relative to depwalk.toml; add .depwalk/ to .gitignore
max_age_minutes = 15          # a query rebuilds a snapshot older than this
```

## Develop

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`src/query.rs` works on an in-memory graph and never touches a file or the network, so another front end, such as a long-running server, can reuse it unchanged. A version tag (`v0.1.0`) builds the release binaries.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT), at your option.
