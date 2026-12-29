use depwalk::config::{self, Config, SourceKind};
use depwalk::graph::{Graph, Snapshot, TaskStage};
use depwalk::{code, find, jira, query, reader, render};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "\
depwalk: walk a project's dependency graph

usage: depwalk <command> [options]

commands:
  build            read the sources and write the snapshot; prints what could not be read
  deps <node>      what the node waits on, down to the root cause
  blocks <node>    the open tasks that wait on the node, directly and further down
  impact <path>    the code that imports a file, package or directory, and the open
                   tasks that may change it or the code using it
  blockers         where each owner's tasks stand, and the external dependencies ranked
                   by how many open tasks each holds up
  find <words>     the lines of the project's documents that say the words, each with
                   its file, line and headings; quote a phrase to keep it together

a node is an issue number (1021 or #1021), a Jira key (SHOP-12), an alias from
depwalk.toml, or a hold id (hold:D-32) as the other commands print it.

options:
  --config <file>  default: depwalk.toml in this directory or one above it
  --from <file>    build from a saved `gh issue list --json number,title,body,state` file,
                   or from a saved Jira search when the source is Jira
  --owner <name>   blockers: count only this owner's tasks
  --all            blockers, impact and find: list everything, not only the first lines
  --fresh          rebuild the snapshot before answering
  --json           print JSON
  --version        print the version
";

#[derive(Default)]
struct Args {
    command: String,
    node: Option<String>,
    /// The words after the first, which only `find` takes.
    more: Vec<String>,
    config: Option<PathBuf>,
    from: Option<PathBuf>,
    owner: Option<String>,
    fresh: bool,
    all: bool,
    json: bool,
}

fn parse_args(raw: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut args = Args::default();
    let mut words = Vec::new();
    let mut raw = raw;
    while let Some(arg) = raw.next() {
        let mut value = |name: &str| raw.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--config" => args.config = Some(value("--config")?.into()),
            "--from" => args.from = Some(value("--from")?.into()),
            "--owner" => args.owner = Some(value("--owner")?.to_lowercase()),
            "--fresh" => args.fresh = true,
            "--all" => args.all = true,
            "--json" => args.json = true,
            "--help" | "-h" => words.insert(0, "help".to_string()),
            "--version" | "-V" => words.insert(0, "version".to_string()),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            _ => words.push(arg),
        }
    }
    let mut words = words.into_iter();
    args.command = words.next().unwrap_or_else(|| "help".to_string());
    args.node = words.next();
    args.more = words.collect();
    if let Some(extra) = args.more.first().filter(|_| args.command != "find") {
        return Err(format!("unexpected argument {extra}"));
    }
    Ok(args)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The config and the directory its relative paths start from.
fn load_config(args: &Args) -> Result<(Config, PathBuf), String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    match args.config.clone().or_else(|| config::find(&cwd)) {
        Some(path) => {
            let dir = path
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok((Config::load(&path)?, dir.to_path_buf()))
        }
        // Without a file the defaults apply: issues labelled `task` in this repository.
        None => Ok((Config::default(), cwd)),
    }
}

fn read_tasks(args: &Args, config: &Config, dir: &Path) -> Result<TaskStage, String> {
    let saved = args
        .from
        .as_ref()
        .map(|file| std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display())))
        .transpose()?;
    match config.source.kind {
        SourceKind::Github => {
            let issues = match saved {
                Some(text) => reader::parse_issues(&text)?,
                None => reader::fetch(config, dir)?,
            };
            reader::build(config, issues, now())
        }
        SourceKind::Jira => {
            let tasks = match saved {
                Some(text) => jira::parse(config, &text)?,
                None => jira::fetch(config)?,
            };
            reader::build_tasks(config, tasks, now())
        }
    }
}

/// Loads the snapshot into memory, rebuilding only the stage that is out of date: the task
/// stage when it is missing, too old or asked for fresh, the code stage when a source file
/// or the code config changed. With `force`, both are rebuilt.
fn load_graph(args: &Args, config: &Config, dir: &Path, force: bool) -> Result<Graph, String> {
    let path = dir.join(&config.snapshot.path);
    let max_age = config.snapshot.max_age_minutes * 60;
    let fresh = force || args.fresh || args.from.is_some();
    let (old_tasks, old_code) = match Snapshot::load(&path) {
        Ok(old) => (Some(old.tasks), old.code),
        Err(_) => (None, None),
    };

    let mut changed = false;
    let tasks = match old_tasks {
        Some(old) if !fresh && now().saturating_sub(old.built_at) < max_age => old,
        old => match (read_tasks(args, config, dir), old) {
            (Ok(tasks), _) => {
                changed = true;
                tasks
            }
            // Offline, or the source is down: an older answer with its age shown beats none.
            (Err(reason), Some(old)) if !fresh => {
                eprintln!("depwalk: tasks were not refreshed ({reason}); using the last build");
                old
            }
            // What uses some code does not depend on the tasks. Nothing is saved, so the next
            // question tries to read them again.
            (Err(reason), None) if args.command == "impact" && !config.code.is_empty() => {
                eprintln!("depwalk: tasks could not be read ({reason}); answering from code only");
                let code = code::scan(config, dir)?;
                return Ok(Graph::new(Snapshot::new(TaskStage::not_read(now()), code)));
            }
            (Err(reason), _) => return Err(reason),
        },
    };

    let fingerprint = code::fingerprint(config, dir)?;
    let code = match old_code {
        Some(old) if !force && fingerprint.as_deref() == Some(&old.fingerprint) => Some(old),
        _ => {
            changed = true;
            code::scan(config, dir)?
        }
    };

    let snapshot = Snapshot::new(tasks, code);
    if changed {
        snapshot.save(&path)?;
    }
    Ok(Graph::new(snapshot))
}

fn find_node(g: &Graph, args: &Args) -> Result<usize, String> {
    let name = args
        .node
        .as_deref()
        .ok_or(format!("{} needs a node", args.command))?;
    let node = g
        .find(name)
        .ok_or(format!("{name} is not a node in the graph"))?;
    if g.nodes[node].kind.is_code() {
        return Err(format!("{name} is code; ask `depwalk impact {name}`"));
    }
    Ok(node)
}

fn print(args: &Args, g: &Graph, text: String, json: serde_json::Value) {
    if args.json {
        println!("{json}");
    } else {
        print!("{text}");
        println!("{}", render::footer(g, now()));
    }
}

fn run(args: &Args) -> Result<(), String> {
    match args.command.as_str() {
        "help" => print!("{USAGE}"),
        "version" => println!("depwalk {}", env!("CARGO_PKG_VERSION")),
        "build" => {
            let (config, dir) = load_config(args)?;
            let g = load_graph(args, &config, &dir, true)?;
            for warning in &g.warnings {
                println!("warning: {warning}");
            }
            println!("{}", render::footer(&g, now()));
        }
        "find" => {
            let (config, dir) = load_config(args)?;
            let words: Vec<String> = args.node.iter().chain(&args.more).cloned().collect();
            let found = find::search(&config, &dir, &words)?;
            if args.json {
                println!("{}", find::json(&found));
            } else {
                print!("{}", find::text(&found, args.all));
            }
        }
        "deps" | "blocks" | "blockers" | "impact" => {
            let (config, dir) = load_config(args)?;
            let g = load_graph(args, &config, &dir, false)?;
            match args.command.as_str() {
                "impact" => {
                    let path = args.node.as_deref().ok_or("impact needs a path")?;
                    if g.code_count() == 0 {
                        return Err(
                            "the graph holds no code; add a [[code]] entry to depwalk.toml".into(),
                        );
                    }
                    // A name that is no path may be a label, such as a call in a proto file,
                    // a table, a function or a column (`table.column`) of the database.
                    let mut targets = g.code_at(path);
                    if targets.is_empty() {
                        targets = g.labelled(path);
                    }
                    if targets.is_empty() {
                        targets = g.code_at(&format!("table:{}", path.to_lowercase()));
                    }
                    if targets.is_empty() {
                        targets = g.code_at(&format!("function:{}", path.to_lowercase()));
                    }
                    if targets.is_empty() {
                        targets = g.code_at(&format!("column:{}", path.to_lowercase()));
                    }
                    if targets.is_empty() {
                        return Err(format!("{path} names no code in the graph"));
                    }
                    let impact = query::impact(&g, &targets);
                    let text = render::impact_text(&g, path, &impact, args.all);
                    print(args, &g, text, render::impact_json(&g, path, &impact));
                }
                "deps" => {
                    let node = find_node(&g, args)?;
                    let (tree, roots) = (query::deps_tree(&g, node), query::roots(&g, node));
                    let text = render::deps_text(&g, node, &tree, &roots);
                    print(args, &g, text, render::deps_json(&g, node, &tree, &roots));
                }
                "blocks" => {
                    let node = find_node(&g, args)?;
                    let blocked = query::blocks(&g, node);
                    let text = render::blocks_text(&g, node, &blocked);
                    print(args, &g, text, render::blocks_json(&g, node, &blocked));
                }
                _ => {
                    let report = query::blockers(&g, args.owner.as_deref());
                    let text = render::blockers_text(&g, &report, args.all);
                    print(args, &g, text, render::blockers_json(&g, &report));
                }
            }
        }
        other => return Err(format!("unknown command {other}; run `depwalk help`")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("depwalk: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("depwalk: {message}");
            ExitCode::FAILURE
        }
    }
}
