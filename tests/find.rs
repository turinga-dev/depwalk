//! `depwalk find`: words in, the lines of the documents that say them out.

use depwalk::config::Config;
use depwalk::find;
use std::path::PathBuf;

/// A small project on disk, removed when the test ends.
struct Project(PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let root = std::env::temp_dir().join(format!("depwalk-find-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        Project(root)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const FILES: &[(&str, &str)] = &[
    ("docs/spec.md", "# Spec\n\n## Payments\n\n### Refunds\n\nA deposit goes back within five days.\n\n| R-7 | **Refund a deposit.** Paid by card. |\n\n## Orders\n\nAn order has a deposit.\n```\n# not a heading\nrefund in code\n```\n"),
    ("docs/archive/old.md", "Refund a deposit long ago.\n"),
    ("docs/notes.txt", "Refund a deposit, in a file that is no document.\n"),
    ("AGENTS.md", "# Rules\n\nRefund questions go to the founder.\n"),
];

const CONFIG: &str = "[find]\npaths = [\"docs\", \"AGENTS.md\"]\nexclude = [\"archive\"]\n";

fn ask(project: &Project, config: &str, words: &[&str]) -> find::Found {
    let config = Config::parse(config).unwrap();
    let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
    find::search(&config, &project.0, &words).unwrap()
}

fn places(found: &find::Found) -> Vec<(&str, usize)> {
    found
        .hits
        .iter()
        .map(|hit| (hit.file.as_str(), hit.line))
        .collect()
}

#[test]
fn lines_that_say_every_word_come_with_file_line_and_headings() {
    let project = Project::new("all", FILES);
    let found = ask(&project, CONFIG, &["Refund", "deposit"]);
    assert_eq!(found.matched, 2);
    assert_eq!(
        places(&found),
        [("docs/spec.md", 9), ("docs/spec.md", 7)],
        "the line that says both, then the line that says one under a heading that says the other; \
         nothing from the archive, a text file, or lines that say one word only"
    );
    assert_eq!(found.hits[0].heading, "Payments > Refunds");
    let text = find::text(&found, false);
    assert!(
        text.starts_with("\"refund deposit\": 2 lines in 1 documents\n"),
        "{text}"
    );
    assert!(
        text.contains("docs/spec.md:9  [Payments > Refunds]\n    | R-7 |"),
        "{text}"
    );
    assert_eq!(find::json(&found)["hits"][1]["line"], 7);
}

#[test]
fn a_heading_is_found_and_a_code_block_holds_no_heading() {
    let project = Project::new("heading", FILES);
    let found = ask(&project, CONFIG, &["REFUNDS"]);
    assert_eq!(places(&found), [("docs/spec.md", 5)]);
    assert!(found.hits[0].is_heading);

    let code = ask(&project, CONFIG, &["refund in code"]);
    assert_eq!(
        places(&code),
        [("docs/spec.md", 16)],
        "a phrase is one word"
    );
    assert_eq!(code.hits[0].heading, "Orders");
}

#[test]
fn without_a_line_that_says_all_the_closest_lines_are_given() {
    let project = Project::new("closest", FILES);
    let found = ask(&project, CONFIG, &["refund", "founder", "zebra"]);
    assert_eq!(found.matched, 2);
    assert_eq!(places(&found), [("AGENTS.md", 3)]);
    assert!(find::text(&found, false)
        .starts_with("no line says all of \"refund founder zebra\"; 1 lines in 1 documents say 2 of the 3 words\n"));

    let none = ask(&project, CONFIG, &["zebra"]);
    assert!(none.hits.is_empty());
    assert_eq!(find::text(&none, false), "no document says \"zebra\"\n");
}

#[test]
fn the_documents_of_cite_are_searched_when_find_names_none() {
    let project = Project::new("cite", FILES);
    let config = "[cite]\ndocuments = [\"docs\"]\nexclude = [\"archive\"]\n";
    assert!(ask(&project, config, &["founder"]).hits.is_empty());
    assert!(ask(&project, config, &["long ago"]).hits.is_empty());
    assert_eq!(
        places(&ask(&project, config, &["goes back"])),
        [("docs/spec.md", 7)]
    );

    let nothing = Config::parse("").unwrap();
    assert!(find::search(&nothing, &project.0, &["refund".to_string()]).is_err());
}
