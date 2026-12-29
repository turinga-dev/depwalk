//! Jira tickets in, answers out, with no call to Jira. The tickets are made up.

use depwalk::config::Config;
use depwalk::graph::{Graph, Snapshot};
use depwalk::{jira, reader};
use serde_json::{json, Value};

const CONFIG: &str = r#"
[source]
kind = "jira"
url = "https://example.atlassian.net"
jql = "project = SHOP"
"#;

fn status(category: &str) -> Value {
    json!({ "name": "Any name", "statusCategory": { "key": category } })
}

/// A link as Jira writes it on the ticket: `side` is where the other ticket stands.
fn link(side: &str, key: &str, category: &str) -> Value {
    json!({
        "type": { "name": "Blocks", "inward": "is blocked by", "outward": "blocks" },
        side: { "key": key, "fields": { "status": status(category) } }
    })
}

fn ticket(key: &str, category: &str, links: Vec<Value>) -> Value {
    json!({
        "key": key,
        "fields": {
            "summary": format!("Title of {key}"),
            "description": null,
            "status": status(category),
            "assignee": null,
            "issuelinks": links
        }
    })
}

/// SHOP-10 waits on SHOP-9, which waits on the finished SHOP-2. SHOP-10 also names a
/// ticket of another project that is open, and one that is done.
fn tickets() -> Vec<Value> {
    let mut nine = ticket(
        "SHOP-9",
        "indeterminate",
        vec![
            link("inwardIssue", "SHOP-2", "done"),
            link("outwardIssue", "SHOP-10", "new"),
        ],
    );
    nine["fields"]["assignee"] = json!({ "displayName": "Ana Example" });
    let bold =
        |text: &str| json!({ "type": "text", "text": text, "marks": [{ "type": "strong" }] });
    let item = |content: Value| json!({ "type": "listItem", "content": [{ "type": "paragraph", "content": content }] });
    nine["fields"]["description"] = json!({
        "type": "doc",
        "content": [
            { "type": "paragraph", "content": [{ "type": "text", "text": "Some words." }] },
            { "type": "bulletList", "content": [
                item(json!([bold("May touch: "), { "type": "text", "text": "src/cart.go", "marks": [{ "type": "code" }] }])),
                item(json!([bold("Hold:"), { "type": "text", "text": " a signed contract" }]))
            ] }
        ]
    });
    vec![
        ticket(
            "SHOP-10",
            "new",
            vec![
                link("inwardIssue", "SHOP-9", "indeterminate"),
                link("inwardIssue", "PAY-1", "new"),
                link("inwardIssue", "PAY-2", "done"),
            ],
        ),
        nine,
        ticket("SHOP-2", "done", vec![]),
    ]
}

fn stage(config: &str) -> depwalk::graph::TaskStage {
    let config = Config::parse(config).unwrap();
    let answer = json!({ "issues": tickets(), "isLast": true }).to_string();
    let tasks = jira::parse(&config, &answer).unwrap();
    reader::build_tasks(&config, tasks, 1_000).unwrap()
}

fn waits_on(g: &Graph, name: &str) -> Vec<String> {
    let node = g.find(name).unwrap();
    let ids = g.waits_on[node].iter().map(|&n| g.nodes[n].id.clone());
    ids.collect()
}

#[test]
fn blocked_by_links_are_edges_in_one_direction() {
    let g = Graph::new(Snapshot::new(stage(CONFIG), None));
    assert_eq!(waits_on(&g, "SHOP-10"), ["SHOP-9"]);
    assert_eq!(waits_on(&g, "SHOP-2"), [""; 0]);
    assert!(waits_on(&g, "SHOP-9").contains(&"SHOP-2".to_string()));
    assert!(!waits_on(&g, "SHOP-9").contains(&"SHOP-10".to_string()));
}

#[test]
fn the_config_says_which_links_count() {
    let turned = CONFIG.to_string() + "waits_on = [\"blocks\"]\n";
    let g = Graph::new(Snapshot::new(stage(&turned), None));
    assert!(waits_on(&g, "SHOP-9").contains(&"SHOP-10".to_string()));
    assert!(waits_on(&g, "SHOP-10").is_empty());
}

#[test]
fn a_ticket_gives_its_state_owner_and_fields() {
    let stage = stage(CONFIG);
    let ids: Vec<&str> = stage.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids[..3], ["SHOP-2", "SHOP-9", "SHOP-10"], "by number");
    let open: Vec<bool> = stage.nodes.iter().map(|n| n.open).collect();
    assert_eq!(open[..3], [false, true, true]);
    assert_eq!(stage.nodes[1].owner.as_deref(), Some("ana"));
    assert_eq!(stage.touches, [(1, "src/cart.go".to_string())]);
    assert_eq!(stage.nodes[3].title, "a signed contract");
}

#[test]
fn only_an_open_ticket_outside_the_search_is_reported() {
    assert_eq!(
        stage(CONFIG).warnings,
        ["SHOP-10: waits on PAY-1, which is not a ticket that source.jql finds"]
    );
}

#[test]
fn an_empty_or_partial_answer_is_an_error() {
    let config = Config::parse(CONFIG).unwrap();
    let none = jira::parse(&config, r#"{"issues":[]}"#).unwrap_err();
    assert!(none.contains("no tickets"), "{none}");
    let partial = json!({ "issues": tickets(), "nextPageToken": "x" }).to_string();
    assert!(jira::parse(&config, &partial).is_err());
}
