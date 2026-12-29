//! A machine that cannot read the tasks still answers questions about code.

use std::process::{Command, Output};

const CONFIG: &str = "[source]\nkind = \"jira\"\nurl = \"https://example.atlassian.net\"\njql = \"project = SHOP\"\n[[code]]\nlanguage = \"typescript\"\n";

fn depwalk(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_depwalk"))
        .args(args)
        .current_dir(dir)
        .env_remove("DEPWALK_JIRA_EMAIL")
        .env_remove("DEPWALK_JIRA_TOKEN")
        .output()
        .unwrap()
}

#[test]
fn only_a_question_about_code_is_answered_without_tasks() {
    let dir = std::env::temp_dir().join(format!("depwalk-no-tasks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("depwalk.toml"), CONFIG).unwrap();
    std::fs::write(dir.join("a.ts"), "import { b } from './b';\n").unwrap();
    std::fs::write(dir.join("b.ts"), "export const b = 1;\n").unwrap();

    let impact = depwalk(&dir, &["impact", "b.ts"]);
    let build = depwalk(&dir, &["build"]);
    let deps = depwalk(&dir, &["deps", "SHOP-1"]);
    let saved = dir.join(".depwalk/graph.json").exists();
    std::fs::remove_dir_all(&dir).unwrap();

    let text = String::from_utf8_lossy(&impact.stdout).into_owned();
    assert!(impact.status.success());
    assert!(text.contains("used by 1 files"), "{text}");
    assert!(text.contains("open tasks are not listed"), "{text}");
    assert!(!text.contains("no open task names it"), "{text}");
    assert!(!build.status.success());
    assert!(!deps.status.success());
    assert!(!saved, "a graph without tasks must not pass for a full one");
}
