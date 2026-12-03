use depwalk::config::{self, Config};
use depwalk::graph::{Graph, Snapshot};
use depwalk::{query, reader, render};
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
  blockers         where each owner's tasks stand, and the external dependencies ranked
                   by how many open tasks each holds up

a node is an issue number (1021 or #1021), an alias from depwalk.toml, or a hold id
(hold:D-32) as the other commands print it.

options:
  --config <file>  default: depwalk.toml in this directory or one above it
  --from <file>    build from a saved `gh issue list --json number,title,body,state` file
  --owner <name>   blockers: count only this owner's tasks
  --all            blockers: list every external dependency, not the first ten
  --fresh          rebuild the snapshot before answering
  --json           print JSON
  --version        print the version
";

#[derive(Default)]
struct Args {
    command: String,
    node: Option<String>,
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
    if let Some(extra) = words.next() {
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

fn build(args: &Args, config: &Config, dir: &Path) -> Result<Snapshot, String> {
    let issues = match &args.from {
        Some(file) => {
            let text =
                std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
            reader::parse_issues(&text)?
        }
        None => reader::fetch(config, dir)?,
    };
    let snapshot = reader::build(config, issues, now())?;
    snapshot.save(&dir.join(&config.snapshot.path))?;
    Ok(snapshot)
}

/// Loads the snapshot into memory, building it first when it is missing, too old, of an
/// older layout, or when the caller asked for a fresh one.
fn load_graph(args: &Args, config: &Config, dir: &Path) -> Result<Graph, String> {
    let path = dir.join(&config.snapshot.path);
    let max_age = config.snapshot.max_age_minutes * 60;
    if !args.fresh && args.from.is_none() {
        if let Ok(snapshot) = Snapshot::load(&path) {
            if now().saturating_sub(snapshot.built_at) < max_age {
                return Ok(Graph::new(snapshot));
            }
        }
    }
    build(args, config, dir).map(Graph::new)
}

fn find(g: &Graph, args: &Args) -> Result<usize, String> {
    let name = args
        .node
        .as_deref()
        .ok_or(format!("{} needs a node", args.command))?;
    g.find(name)
        .ok_or(format!("{name} is not a node in the graph"))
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
            let g = Graph::new(build(args, &config, &dir)?);
            for warning in &g.warnings {
                println!("warning: {warning}");
            }
            println!("{}", render::footer(&g, now()));
        }
        "deps" | "blocks" | "blockers" => {
            let (config, dir) = load_config(args)?;
            let g = load_graph(args, &config, &dir)?;
            match args.command.as_str() {
                "deps" => {
                    let node = find(&g, args)?;
                    let (tree, roots) = (query::deps_tree(&g, node), query::roots(&g, node));
                    let text = render::deps_text(&g, node, &tree, &roots);
                    print(args, &g, text, render::deps_json(&g, node, &tree, &roots));
                }
                "blocks" => {
                    let node = find(&g, args)?;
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
