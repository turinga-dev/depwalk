# depwalk

Walk a project's dependency graph and ask what blocks what in one call.

**Status: early.** Nothing is released yet. depwalk is being built for one project first and will be opened up for wider use once it has proved itself there.

## What it will do

depwalk builds a graph from sources a project already has, then answers questions from memory.

- `depwalk build` reads the sources and writes one snapshot file.
- `depwalk deps <node>` lists everything a node waits on, down to the root cause.
- `depwalk blocks <node>` lists everything that waits on a node, directly and indirectly.
- `depwalk blockers` lists the current root blockers, ranked by how much each one holds up.

The first level covers tasks: GitHub issues and the dependencies written in them, including external dependencies such as a pending account or a missing machine. Later levels add code, screens, API calls and database tables.

## Principles

- **Generated, never hand-written.** Every node and edge comes from something written in a source. The graph is a build output and is not committed.
- **No model in the build.** Readers are deterministic, so a build is exact, repeatable and costs no tokens.
- **Slow write, fast read.** The build does the slow work once. Each query loads the snapshot into memory and answers from there.
- **The project describes its own format.** A `depwalk.toml` file in the project says which issues are nodes and which lines make edges. depwalk holds no project-specific code.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT), at your option.
