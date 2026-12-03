//! Level one end to end: issues in, answers out, with no GitHub call.

use depwalk::config::Config;
use depwalk::graph::{Graph, Kind, Snapshot};
use depwalk::{query, reader, render};

const CONFIG: &str = r#"
[task]
ref_patterns = ['#\d+', 'T-\d+']
alias_pattern = '^(T-\d+):'

[hold]
ignore = ['^<']
key_patterns = ['\bD-\d+\b']
"#;

fn issue(number: u64, title: &str, state: &str, lines: &[&str]) -> reader::Issue {
    reader::Issue {
        number,
        title: title.to_string(),
        body: Some(lines.join("\n")),
        state: state.to_string(),
    }
}

/// #1 closed. #2 held by D-7. #3 after #2 and the closed #1. #4 after #3, owned by gemini.
/// #5 ready. #6 held by the same decision in other words. #7 after T-005, an alias of #5.
/// #8 carries unfilled template text in Hold. #9 names an issue that is not a task.
fn issues() -> Vec<reader::Issue> {
    vec![
        issue(
            1,
            "Schema",
            "CLOSED",
            &["- **Owner:** claude", "- **Hold:** a signed contract"],
        ),
        issue(
            2,
            "Contract",
            "OPEN",
            &["- **Owner:** claude only", "- **Hold:** D-7: which product"],
        ),
        issue(
            3,
            "Server",
            "OPEN",
            &["- **Owner:** Claude", "- **After:** #2, #1"],
        ),
        issue(
            4,
            "Screen",
            "OPEN",
            &["- **Owner:** gemini", "- **After:** #3"],
        ),
        issue(
            5,
            "T-005: Cache",
            "OPEN",
            &["- **Owner:** gemini", "- **After:** none"],
        ),
        issue(
            6,
            "Invoice",
            "OPEN",
            &[
                "- **Owner:** claude",
                "- **Hold:** the answer to D-7 in decisions",
            ],
        ),
        issue(
            7,
            "Cached screen",
            "OPEN",
            &["- **Owner:** gemini", "- **After:** T-005"],
        ),
        issue(
            8,
            "Template",
            "OPEN",
            &[
                "- **Owner:** gemini",
                "- **Hold:** <external items; omit otherwise>",
            ],
        ),
        issue(
            9,
            "Stray",
            "OPEN",
            &["- **Owner:** gemini\r", "- **After:** #404"],
        ),
    ]
}

fn snapshot() -> Snapshot {
    Snapshot::new(
        reader::build(&Config::parse(CONFIG).unwrap(), issues(), 1_000).unwrap(),
        None,
    )
}

fn graph() -> Graph {
    Graph::new(snapshot())
}

fn ids(g: &Graph, nodes: &[usize]) -> Vec<String> {
    nodes.iter().map(|&n| g.nodes[n].id.clone()).collect()
}

#[test]
fn holds_with_one_key_meet_at_one_node() {
    let g = graph();
    assert_eq!(g.count(Kind::Task), 9);
    assert_eq!(
        g.count(Kind::External),
        1,
        "the closed task's hold and the template text make no node"
    );
    let hold = g.find("D-7").expect("found without the hold: prefix");
    assert_eq!(ids(&g, &g.waited_by[hold]), ["#2", "#6"]);
}

#[test]
fn owner_is_the_first_word_in_lower_case() {
    let g = graph();
    assert_eq!(
        g.nodes[g.find("2").unwrap()].owner.as_deref(),
        Some("claude")
    );
    assert_eq!(
        g.nodes[g.find("#3").unwrap()].owner.as_deref(),
        Some("claude")
    );
}

#[test]
fn deps_walks_to_the_root_cause_and_skips_closed_tasks() {
    let g = graph();
    let start = g.find("4").unwrap();
    let tree: Vec<(usize, String)> = query::deps_tree(&g, start)
        .iter()
        .map(|l| (l.depth, g.nodes[l.node].id.clone()))
        .collect();
    let expected = [(1, "#3"), (2, "#2"), (3, "hold:D-7")].map(|(d, id)| (d, id.to_string()));
    assert_eq!(tree, expected);
    assert_eq!(ids(&g, &query::roots(&g, start)), ["hold:D-7"]);
}

#[test]
fn an_alias_resolves_in_a_reference_and_on_the_command_line() {
    let g = graph();
    let cached = g.find("7").unwrap();
    assert_eq!(ids(&g, &g.waits_on[cached]), ["#5"]);
    assert_eq!(g.find("T-005"), g.find("#5"));
    assert_eq!(
        ids(&g, &query::roots(&g, cached)),
        ["#5"],
        "a ready task ends the chain"
    );
}

#[test]
fn blocks_separates_direct_from_further_down() {
    let g = graph();
    let blocked = query::blocks(&g, g.find("hold:D-7").unwrap());
    assert_eq!(ids(&g, &blocked.direct), ["#2", "#6"]);
    assert_eq!(ids(&g, &blocked.indirect), ["#3", "#4"]);
}

#[test]
fn blockers_ranks_holds_and_places_every_open_task() {
    let g = graph();
    let report = query::blockers(&g, None);
    assert_eq!(report.blockers.len(), 1);
    let top = &report.blockers[0];
    assert_eq!((g.nodes[top.node].id.as_str(), top.total), ("hold:D-7", 4));
    assert_eq!(top.by_owner["claude"], 3);
    assert_eq!(top.by_owner["gemini"], 1);

    let claude = &report.owners["claude"];
    assert_eq!(
        (
            claude.open,
            claude.ready,
            claude.held,
            claude.behind_hold,
            claude.behind_work
        ),
        (3, 0, 2, 1, 0)
    );
    let gemini = &report.owners["gemini"];
    assert_eq!(
        (
            gemini.open,
            gemini.ready,
            gemini.held,
            gemini.behind_hold,
            gemini.behind_work
        ),
        (5, 3, 0, 1, 1)
    );

    let only_gemini = query::blockers(&g, Some("gemini"));
    assert_eq!(only_gemini.blockers[0].total, 1);
}

#[test]
fn what_cannot_be_read_is_reported_not_guessed() {
    let mut list = issues();
    list.push(issue(
        10,
        "One line",
        "OPEN",
        &["- **Owner:** gemini - **After:** #5"],
    ));
    let snapshot = reader::build(&Config::parse(CONFIG).unwrap(), list, 0).unwrap();
    assert_eq!(
        snapshot.warnings,
        [
            "#9: After names #404, which is not an issue labelled task",
            "#10: the After field is not at the start of a line, so it was not read",
        ]
    );
}

#[test]
fn a_cycle_ends_instead_of_looping() {
    let list = vec![
        issue(1, "A", "OPEN", &["- **After:** #2"]),
        issue(2, "B", "OPEN", &["- **After:** #1"]),
    ];
    let g = Graph::new(Snapshot::new(
        reader::build(&Config::default(), list, 0).unwrap(),
        None,
    ));
    let a = g.find("1").unwrap();
    assert_eq!(
        query::deps_tree(&g, a).len(),
        2,
        "#2, then #1 marked as seen"
    );
    assert_eq!(ids(&g, &query::blocks(&g, a).direct), ["#2"]);
    assert!(query::roots(&g, a).is_empty());
}

#[test]
fn the_same_issues_give_the_same_snapshot() {
    let mut reversed = issues();
    reversed.reverse();
    let other = Snapshot::new(
        reader::build(&Config::parse(CONFIG).unwrap(), reversed, 1_000).unwrap(),
        None,
    );
    assert_eq!(
        serde_json::to_string(&snapshot()).unwrap(),
        serde_json::to_string(&other).unwrap()
    );
}

#[test]
fn a_snapshot_survives_the_disk() {
    let path = std::env::temp_dir()
        .join(format!("depwalk-test-{}", std::process::id()))
        .join("graph.json");
    snapshot().save(&path).unwrap();
    let g = Graph::new(Snapshot::load(&path).unwrap());
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    assert_eq!(g.nodes.len(), 10);
    assert_eq!(g.built_at, 1_000);
}

#[test]
fn text_answers_are_short_and_drop_link_addresses() {
    let list = vec![issue(
        1,
        "Pay",
        "OPEN",
        &[
            "- **Owner:** claude",
            "- **Hold:** approval ([brd.md](https://example.com/brd.md) §2)",
        ],
    )];
    let g = Graph::new(Snapshot::new(
        reader::build(&Config::default(), list, 0).unwrap(),
        None,
    ));
    let start = g.find("1").unwrap();
    let text = render::deps_text(
        &g,
        start,
        &query::deps_tree(&g, start),
        &query::roots(&g, start),
    );
    assert!(text.contains("| approval (brd.md §2)"), "{text}");
    assert!(!text.contains("https://"), "{text}");
    assert_eq!(
        render::footer(&g, 120),
        "graph: 1 tasks (1 open), 1 external, built 2 min ago"
    );
}

#[test]
fn an_unknown_config_key_is_an_error() {
    assert!(Config::parse("[task]\nafter = 'After'\n").is_err());
}
