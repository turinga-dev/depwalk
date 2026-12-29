//! Reads tasks from Jira Cloud: each ticket a JQL search finds is a task, and each "is
//! blocked by" link on it is an edge. It only sends GET requests.
//!
//! The request goes through `curl`, as the GitHub reader goes through `gh`. The credentials
//! come from the environment and reach curl on its standard input, so they are never in a
//! file, in the list of running processes or in a message.

use crate::config::Config;
use crate::reader::{Task, Wait};
use serde::Deserialize;
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

pub const EMAIL_VAR: &str = "DEPWALK_JIRA_EMAIL";
pub const TOKEN_VAR: &str = "DEPWALK_JIRA_TOKEN";

const FIELDS: &str = "summary,description,status,assignee,issuelinks";
const PAGE_SIZE: &str = "100";
/// Far more than any project holds; it only stops a search that never ends.
const PAGE_LIMIT: usize = 1000;

/// One page of `GET /rest/api/3/search/jql`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    issues: Vec<Ticket>,
    #[serde(default)]
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Ticket {
    key: String,
    fields: Fields,
}

#[derive(Debug, Deserialize)]
struct Fields {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    description: Option<Value>,
    status: Status,
    #[serde(default)]
    assignee: Option<Assignee>,
    #[serde(default)]
    issuelinks: Vec<Link>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    status_category: StatusCategory,
}

#[derive(Debug, Deserialize)]
struct StatusCategory {
    key: String,
}

impl Status {
    /// Every Jira status, whatever its name, is in one of three categories.
    fn open(&self) -> bool {
        self.status_category.key != "done"
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Assignee {
    #[serde(default)]
    display_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    #[serde(rename = "type")]
    kind: LinkKind,
    #[serde(default)]
    inward_issue: Option<Linked>,
    #[serde(default)]
    outward_issue: Option<Linked>,
}

/// How a link reads from each of its ends, such as `is blocked by` and `blocks`.
#[derive(Debug, Deserialize)]
struct LinkKind {
    inward: String,
    outward: String,
}

#[derive(Debug, Deserialize)]
struct Linked {
    key: String,
    fields: LinkedFields,
}

#[derive(Debug, Deserialize)]
struct LinkedFields {
    status: Status,
}

/// Reads every ticket the configured search finds.
pub fn fetch(config: &Config) -> Result<Vec<Task>, String> {
    let url = search_url(config.source.url.as_deref())?;
    let jql = config.source.jql.as_deref().unwrap_or("").trim();
    if jql.is_empty() {
        return Err("source.jql must say which tickets are tasks".into());
    }
    let user = credentials(|name| std::env::var(name).ok())?;

    let mut tasks = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..PAGE_LIMIT {
        let answer = get(&request(&url, &user, jql, token.as_deref()))?;
        let page = parse_page(&answer)?;
        tasks.extend(page.issues.into_iter().map(|t| task(config, t)));
        match page.next_page_token {
            Some(next) => token = Some(next),
            None => return found(tasks),
        }
    }
    Err(format!("Jira sent more than {PAGE_LIMIT} pages"))
}

/// Reads a saved answer of the search, without calling Jira.
pub fn parse(config: &Config, json: &str) -> Result<Vec<Task>, String> {
    let page = parse_page(json)?;
    if page.next_page_token.is_some() {
        return Err("the saved Jira answer is only the first page of the tickets".into());
    }
    found(page.issues.into_iter().map(|t| task(config, t)).collect())
}

/// Jira can answer a search it may not run for this user with an empty list instead of an
/// error. An empty graph would look like a project with nothing left to do.
fn found(tasks: Vec<Task>) -> Result<Vec<Task>, String> {
    if tasks.is_empty() {
        return Err(format!(
            "Jira found no tickets: check source.jql, and that the token in {TOKEN_VAR} has \
             not expired and may read the project"
        ));
    }
    Ok(tasks)
}

fn parse_page(json: &str) -> Result<Page, String> {
    serde_json::from_str(json).map_err(|e| format!("the Jira answer could not be read: {e}"))
}

/// The address of the search. The config file comes with a checkout, so it must not be able
/// to send the user's token anywhere but to Atlassian.
fn search_url(base: Option<&str>) -> Result<String, String> {
    let base = base.ok_or("source.url must name the Jira site")?;
    let base = base.trim().trim_end_matches('/');
    let wrong = || {
        format!(
            "source.url must be https://<site>.atlassian.net or \
             https://api.atlassian.com/ex/jira/<cloud id>, not {base}"
        )
    };
    let word = |text: &str| {
        !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let rest = base.strip_prefix("https://").ok_or_else(wrong)?;
    let site = rest.strip_suffix(".atlassian.net").is_some_and(word);
    let gateway = rest
        .strip_prefix("api.atlassian.com/ex/jira/")
        .is_some_and(word);
    if !site && !gateway {
        return Err(wrong());
    }
    Ok(format!("{base}/rest/api/3/search/jql"))
}

/// `email:token`, as basic authentication takes it.
fn credentials(var: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let read = |name: &str| {
        let value = var(name).map(|v| v.trim().to_string()).unwrap_or_default();
        if value.is_empty() {
            return Err(format!(
                "set {EMAIL_VAR} and {TOKEN_VAR} to read Jira; {name} is not set"
            ));
        }
        if value.chars().any(char::is_control) {
            return Err(format!("{name} holds a character that cannot be sent"));
        }
        Ok(value)
    };
    Ok(format!("{}:{}", read(EMAIL_VAR)?, read(TOKEN_VAR)?))
}

/// The request as a curl config file.
fn request(url: &str, user: &str, jql: &str, page: Option<&str>) -> String {
    let mut out = String::from("silent\nshow-error\nget\nmax-time = 60\nproto = \"=https\"\n");
    let mut line = |name: &str, value: &str| {
        out.push_str(&format!("{name} = {}\n", quoted(value)));
    };
    line("url", url);
    line("user", user);
    line("header", "Accept: application/json");
    line("data-urlencode", &format!("jql={jql}"));
    line("data-urlencode", &format!("fields={FIELDS}"));
    line("data-urlencode", &format!("maxResults={PAGE_SIZE}"));
    if let Some(page) = page {
        line("data-urlencode", &format!("nextPageToken={page}"));
    }
    // The status follows the body on a line of its own.
    out.push_str("write-out = \"\\n%{http_code}\"\n");
    out
}

/// A value in a curl config file. Nothing in it can end the line and start another option.
fn quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn get(request: &str) -> Result<String, String> {
    // -q comes first: it keeps a curl config file of the user's from changing the request.
    let mut curl = Command::new("curl")
        .args(["-q", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if let Some(mut stdin) = curl.stdin.take() {
        stdin
            .write_all(request.as_bytes())
            .map_err(|e| format!("could not run curl: {e}"))?;
    }
    let output = curl
        .wait_with_output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Jira could not be reached: {}", reason.trim()));
    }
    body(&String::from_utf8_lossy(&output.stdout))
}

/// Splits the answer from the status behind it, and turns a refusal into a message.
fn body(answer: &str) -> Result<String, String> {
    let (body, status) = answer.rsplit_once('\n').unwrap_or(("", answer));
    match status.trim() {
        "200" => Ok(body.to_string()),
        "401" => Err(format!(
            "Jira refused the sign-in (401): check {EMAIL_VAR} and {TOKEN_VAR}"
        )),
        status => {
            let said: Vec<String> = serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|v| v["errorMessages"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect();
            Err(format!("Jira answered {status}: {}", said.join(" "))
                .trim_end_matches([':', ' '])
                .to_string())
        }
    }
}

fn task(config: &Config, ticket: Ticket) -> Task {
    let fields = ticket.fields;
    let waits = |wording: &str| {
        let mut wanted = config.source.waits_on.iter();
        wanted.any(|w| w.eq_ignore_ascii_case(wording))
    };
    let waits_on = fields
        .issuelinks
        .into_iter()
        .filter_map(|link| {
            // The link names the other ticket on the side it is on, and that side's wording
            // is how the link reads from this ticket.
            let inward = link.inward_issue.filter(|_| waits(&link.kind.inward));
            let outward = link.outward_issue.filter(|_| waits(&link.kind.outward));
            inward.or(outward)
        })
        .map(|other| Wait {
            open: other.fields.status.open(),
            id: other.key,
        })
        .collect();
    Task {
        id: ticket.key,
        title: fields.summary,
        body: match fields.description {
            Some(Value::String(text)) => text,
            Some(document) => text_of(&document),
            None => String::new(),
        },
        open: fields.status.open(),
        owner: fields.assignee.map(|a| a.display_name),
        waits_on,
    }
}

/// A Jira description as the Markdown a task's fields are written in: Jira keeps it as a
/// tree. Only what a field line can hold is kept: lines, list items, bold and code.
fn text_of(document: &Value) -> String {
    let mut out = String::new();
    write_node(document, &mut out);
    out
}

fn write_node(node: &Value, out: &mut String) {
    let end_line = |out: &mut String| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    };
    let children = |out: &mut String| {
        for child in node["content"].as_array().into_iter().flatten() {
            write_node(child, out);
        }
    };
    match node["type"].as_str().unwrap_or("") {
        "text" => {
            let text = node["text"].as_str().unwrap_or("");
            let marks = node["marks"].as_array();
            let has = |name: &str| marks.is_some_and(|m| m.iter().any(|m| m["type"] == name));
            let mark = match (has("code"), has("strong")) {
                (true, _) => "`",
                (_, true) => "**",
                _ => "",
            };
            // The spaces around marked text stay outside the marks, as Markdown wants them.
            let inner = text.trim();
            if mark.is_empty() || inner.is_empty() {
                out.push_str(text);
            } else {
                let start = text.len() - text.trim_start().len();
                out.push_str(&text[..start]);
                out.push_str(&format!("{mark}{inner}{mark}"));
                out.push_str(&text[start + inner.len()..]);
            }
        }
        "hardBreak" => out.push('\n'),
        "mention" => out.push_str(node["attrs"]["text"].as_str().unwrap_or("")),
        "inlineCard" => out.push_str(node["attrs"]["url"].as_str().unwrap_or("")),
        "listItem" => {
            end_line(out);
            out.push_str("- ");
            children(out);
            end_line(out);
        }
        "paragraph" | "heading" | "codeBlock" => {
            children(out);
            end_line(out);
        }
        _ => children(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_only_goes_to_atlassian() {
        for good in [
            "https://example.atlassian.net",
            "https://example.atlassian.net/",
            "https://api.atlassian.com/ex/jira/0000-1111",
        ] {
            let url = search_url(Some(good)).unwrap();
            assert!(url.ends_with("/rest/api/3/search/jql"), "{url}");
        }
        for bad in [
            "http://example.atlassian.net",
            "https://example.com",
            "https://example.com/x.atlassian.net",
            "https://example.com#.atlassian.net",
            "https://user@example.atlassian.net",
            "https://api.atlassian.com.example.com/ex/jira/0000",
            "https://api.atlassian.com/ex/jira/0000/../../other",
            "https://.atlassian.net",
        ] {
            assert!(search_url(Some(bad)).is_err(), "{bad}");
        }
        assert!(search_url(None).is_err());
    }

    #[test]
    fn missing_credentials_are_named_and_never_shown() {
        let none = credentials(|_| None).unwrap_err();
        assert!(none.contains(EMAIL_VAR) && none.contains(TOKEN_VAR));
        let broken = credentials(|_| Some("made-up\nurl".into())).unwrap_err();
        assert!(!broken.contains("made-up"), "{broken}");
        let both = credentials(|name| Some(format!(" {name}\n"))).unwrap();
        assert_eq!(both, format!("{EMAIL_VAR}:{TOKEN_VAR}"));
    }

    #[test]
    fn a_value_cannot_add_an_option_to_the_request() {
        let text = request(
            "https://x",
            "a:b",
            "project = \"A\"\nurl = \"y\"",
            Some("n\\1"),
        );
        let urls = text.lines().filter(|l| l.starts_with("url")).count();
        assert_eq!(urls, 1, "{text}");
        assert!(
            text.contains(r#"jql=project = \"A\"\nurl = \"y\"""#),
            "{text}"
        );
        assert!(text.contains(r#""nextPageToken=n\\1""#), "{text}");
        assert!(text.lines().any(|l| l == "get"), "only ever a GET");
    }

    #[test]
    fn a_refusal_becomes_a_message() {
        assert_eq!(body("{\"issues\":[]}\n200").unwrap(), "{\"issues\":[]}");
        assert!(body("\n401").unwrap_err().contains(TOKEN_VAR));
        assert_eq!(
            body("{\"errorMessages\":[\"Unknown field.\"]}\n400").unwrap_err(),
            "Jira answered 400: Unknown field."
        );
        assert_eq!(body("<html>\n503").unwrap_err(), "Jira answered 503");
    }
}
