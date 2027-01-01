use super::*;
use goal_core::hook;
use goal_core::review::{DraftReview, submit};
use std::io::BufReader;
use std::process::Command;

struct Bench {
    _dir: tempfile::TempDir,
    root: PathBuf,
    plugin: Plugin<Vec<u8>>,
}

impl Bench {
    /// A repository with a review of two steps in `a.txt`, and the page open.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        let git = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["init", "-q"])
            .status();
        assert!(git.unwrap().success());
        std::fs::write(root.join("a.txt"), "1\n2\n3\n").unwrap();
        let mut store = Store::open(&dir.path().join("goals.db")).unwrap();
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "cwd": root, "prompt": "work"});
        hook::receive(&store, &prompt).unwrap();
        std::fs::write(root.join("a.txt"), "1\n2\nthree\n").unwrap();
        let goal = store.open_goal(&root).unwrap().unwrap();
        let draft: DraftReview = serde_json::from_value(json!({"summary": "s", "steps": [
            {"kind": "change", "title": "changed", "why": "w", "file": "a.txt", "lines": [3, 3]},
            {"kind": "ask", "title": "judge", "why": "w", "file": "a.txt", "lines": [1, 1]},
        ]}))
        .unwrap();
        submit(&mut store, &goal, draft).unwrap();
        let mut bench = Self {
            _dir: dir,
            plugin: Plugin::new(Vec::new(), store),
            root,
        };
        let workspace = json!({"path": bench.root, "remote": null});
        bench.send(
            "winc/initialize",
            json!({"workspace": workspace, "settings": {"language": "en"}}),
        );
        bench.send("winc/pageOpened", json!({"page": "playback", "tab": 1}));
        bench
    }

    /// Delivers a message and returns what the plugin sent because of it.
    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.deliver(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn deliver(&mut self, message: Value) -> Vec<Value> {
        self.plugin.receive(&message).unwrap();
        let sent = std::mem::take(&mut self.plugin.out);
        let mut input = BufReader::new(sent.as_slice());
        std::iter::from_fn(|| wire::read(&mut input)).collect()
    }

    fn click(&mut self, id: &str) -> Vec<Value> {
        self.send("winc/click", json!({"page": "playback", "id": id}))
    }
}

fn find<'a>(sent: &'a [Value], method: &str) -> &'a Value {
    let found = sent.iter().find(|message| message["method"] == method);
    &found.unwrap_or_else(|| panic!("no {method} in {sent:#?}"))["params"]
}

#[test]
fn next_opens_the_code_of_the_step_and_notes_it_there() {
    let mut bench = Bench::new();
    let path = bench.root.join("a.txt");
    let sent = bench.click("next");
    assert_eq!(
        *find(&sent, "winc/openFile"),
        json!({"path": path, "line": 3, "view": "text"})
    );
    let document = json!({"document": 7, "revision": 1, "path": path, "text": "1\n2\nthree\n"});
    let sent = bench.send("winc/documentOpened", document);
    let notes = find(&sent, "winc/setDecorations");
    assert_eq!(
        (&notes["document"], &notes["items"][0]["line"]),
        (&json!(7), &json!(3))
    );

    let sent = bench.click("next");
    assert_eq!(find(&sent, "winc/openFile")["line"], 1);
    assert_eq!(find(&sent, "winc/setDecorations")["items"][0]["line"], 1);
    assert!(
        bench.click("next").is_empty(),
        "there is no step after the last"
    );
}

#[test]
fn quick_mode_plays_only_what_needs_a_judgement() {
    let mut bench = Bench::new();
    bench.click("mode:quick");
    let sent = bench.click("next");
    assert_eq!(find(&sent, "winc/openFile")["line"], 1);
}

#[test]
fn a_request_is_stored_and_handed_to_the_claude_terminal() {
    let mut bench = Bench::new();
    bench.click("next");
    let sent = bench.send(
        "winc/submit",
        json!({"page": "playback", "id": "request", "value": " again "}),
    );
    let id = sent
        .iter()
        .find(|m| m["method"] == "winc/listTerminals")
        .unwrap()["id"]
        .clone();
    let goal = bench.plugin.goal.clone().unwrap();
    let request = &bench.plugin.store.open_feedback(goal.id).unwrap()[0];
    assert_eq!(
        (request.place.as_str(), request.text.as_str()),
        ("a.txt:3", "again")
    );

    let terminals = json!([{"tab": 1, "title": "zsh", "active": true},
                           {"tab": 2, "title": "work", "process": "claude", "active": false},
                           {"tab": 3, "title": "claude-notes", "process": "zsh", "active": true}]);
    let sent =
        bench.deliver(json!({"jsonrpc": "2.0", "id": id, "result": {"terminals": terminals}}));
    let paste = find(&sent, "winc/pasteTerminalText");
    assert_eq!(
        (&paste["tab"], &paste["text"]),
        (&json!(2), &json!("/neati:fix"))
    );
}

#[test]
fn approving_closes_the_goal() {
    let mut bench = Bench::new();
    bench.click("approve");
    assert_eq!(bench.plugin.store.open_goal(&bench.root).unwrap(), None);
    assert_eq!(bench.plugin.goal.as_ref().unwrap().status, Status::Approved);
}

#[test]
fn the_language_setting_changes_the_page_at_once() {
    let mut bench = Bench::new();
    let sent = bench.send(
        "winc/settingsChanged",
        json!({"settings": {"language": "ko"}}),
    );
    assert!(find(&sent, "winc/render").to_string().contains("리뷰 재생"));
    let sent = bench.send(
        "winc/settingsChanged",
        json!({"settings": {"language": "en"}}),
    );
    let page = find(&sent, "winc/render").to_string();
    assert!(page.contains("Play review"));
    let korean = |c: char| ('가'..='힣').contains(&c);
    assert!(!page.contains(korean), "{page}");
}
