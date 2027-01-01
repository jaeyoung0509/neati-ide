//! A goal from its first prompt to the second review, over a real git repository.

use goal_core::review::{DraftReview, Kind, Proof, locate, submit};
use goal_core::store::{Status, Store};
use goal_core::{git, hook};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Repo {
    dir: tempfile::TempDir,
    root: PathBuf,
    store: Store,
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(&root, &["add", "."]);
        git(
            &root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "start",
            ],
        );
        let store = Store::open(&dir.path().join("goals.db")).unwrap();
        Self { dir, root, store }
    }

    fn hook(&self, event: &str, more: Value) {
        let mut input = json!({"hook_event_name": event, "cwd": self.root, "session_id": "s"});
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        hook::receive(&self.store, &input).unwrap();
    }

    fn bash(&self, command: &str, ok: bool) {
        let event = if ok {
            "PostToolUse"
        } else {
            "PostToolUseFailure"
        };
        self.hook(
            event,
            json!({"tool_name": "Bash", "tool_input": {"command": command}}),
        );
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.root.join(file), text).unwrap();
        let path = self.root.join(file);
        self.hook(
            "PostToolUse",
            json!({"tool_name": "Write", "tool_input": {"file_path": path}}),
        );
    }

    fn submit(&mut self, steps: Value) -> Result<goal_core::review::Review, String> {
        let goal = self.store.open_goal(&self.root).unwrap().unwrap();
        let draft: DraftReview =
            serde_json::from_value(json!({"summary": "s", "steps": steps})).unwrap();
        submit(&mut self.store, &goal, draft).map_err(|error| error.to_string())
    }
}

#[test]
fn the_first_real_prompt_starts_the_goal_with_the_files_as_they_are() {
    let repo = Repo::new();
    std::fs::write(repo.root.join("mine.txt"), "not the agent's\n").unwrap();
    let index = git(&repo.root, &["status", "--porcelain"]);
    repo.hook("UserPromptSubmit", json!({"prompt": "/clear"}));
    let notice = "<task-notification>\n<task-id>b1</task-id>";
    repo.hook("UserPromptSubmit", json!({"prompt": notice}));
    assert_eq!(repo.store.open_goal(&repo.root).unwrap(), None);
    repo.hook(
        "UserPromptSubmit",
        json!({"prompt": "/goal add refunds\nwith tests"}),
    );
    let goal = repo.store.open_goal(&repo.root).unwrap().unwrap();
    assert_eq!(goal.title, "add refunds");
    assert_eq!(git(&repo.root, &["status", "--porcelain"]), index);

    repo.write("new.txt", "x\n");
    let tree = git::snapshot(&repo.root).unwrap();
    let changed = git::diff(&repo.root, &goal.base, &tree).unwrap();
    let paths: Vec<_> = changed.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        ["new.txt"],
        "files from before the goal are not its changes"
    );
}

#[test]
fn claims_about_commands_are_compared_with_the_recording() {
    let mut repo = Repo::new();
    repo.hook("UserPromptSubmit", json!({"prompt": "work"}));
    repo.bash("old test", true);
    repo.write("a.txt", "one\nTWO\nthree\n");
    repo.write("b.txt", "b\n");
    repo.bash("good test", true);
    repo.bash("bad test | tail", true);
    // Neither its own calls nor files elsewhere make a run outdated.
    repo.bash("neati-goal status", true);
    let scratch = json!({"tool_name": "Write", "tool_input": {"file_path": "/tmp/review.json"}});
    repo.hook("PostToolUse", scratch);
    repo.bash("bad test", false);
    let test =
        |command: &str| json!({"kind": "test", "title": "t", "why": "w", "command": command});
    let review = repo
        .submit(json!([
            {"kind": "change", "title": "t", "why": "w", "file": "a.txt", "lines": [2, 2]},
            test("old test"), test("good test"), test("bad test"), test("never ran"),
            test("bad test | tail"),
        ]))
        .unwrap();
    let proofs: Vec<_> = review.steps.iter().map(|step| step.proof).collect();
    use Proof::*;
    assert_eq!(
        proofs,
        [
            None,
            Some(Outdated),
            Some(Passed),
            Some(Failed),
            Some(Missing),
            Some(Unclear)
        ]
    );
    assert_eq!(review.uncovered, ["b.txt"]);
    assert_eq!((review.files, review.added, review.removed), (2, 2, 1));
    let goal = repo.store.open_goal(&repo.root).unwrap().unwrap();
    assert_eq!(goal.status, Status::Waiting);
}

#[test]
fn every_problem_of_a_draft_is_reported_and_nothing_is_stored() {
    let mut repo = Repo::new();
    repo.hook("UserPromptSubmit", json!({"prompt": "work"}));
    let error = repo
        .submit(json!([
            {"kind": "change", "title": "t", "why": "w", "file": "a.txt", "lines": [2, 9]},
            {"kind": "change", "title": "t", "why": "w", "file": "gone.txt", "lines": [1, 1]},
            {"kind": "test", "title": "t", "why": "w"},
        ]))
        .unwrap_err();
    assert_eq!(error.lines().count(), 3, "{error}");
    let goal = repo.store.open_goal(&repo.root).unwrap().unwrap();
    assert_eq!(repo.store.latest_review(goal.id).unwrap(), None);
}

#[test]
fn a_second_review_marks_only_the_lines_that_changed_since_the_first() {
    let mut repo = Repo::new();
    repo.hook("UserPromptSubmit", json!({"prompt": "work"}));
    let steps = json!([
        {"kind": "change", "title": "first", "why": "w", "file": "a.txt", "lines": [1, 1]},
        {"kind": "change", "title": "third", "why": "w", "file": "a.txt", "lines": [3, 3]},
    ]);
    repo.write("a.txt", "1\n2\n3\n");
    let review = repo.submit(steps.clone()).unwrap();
    assert!(review.steps.iter().all(|step| !step.fresh));
    let goal = repo.store.open_goal(&repo.root).unwrap().unwrap();
    repo.store
        .add_feedback(goal.id, "third", "a.txt:3", "check again")
        .unwrap();
    let requests = repo.store.open_feedback(goal.id).unwrap();
    assert_eq!(requests.len(), 1);
    repo.store.show_feedback(&requests).unwrap();

    repo.write("a.txt", "1\n2\nthree!\n");
    let review = repo.submit(steps).unwrap();
    let fresh: Vec<_> = review.steps.iter().map(|step| step.fresh).collect();
    assert_eq!(fresh, [false, true]);
    assert_eq!(repo.store.open_feedback(goal.id).unwrap(), []);
    assert_eq!(repo.store.latest_review(goal.id).unwrap(), Some(review));
}

#[test]
fn lines_are_found_again_after_edits_above_them() {
    let mut repo = Repo::new();
    repo.hook("UserPromptSubmit", json!({"prompt": "work"}));
    let step =
        json!([{"kind": "change", "title": "t", "why": "w", "file": "a.txt", "lines": [2, 3]}]);
    let review = repo.submit(step).unwrap();
    assert_eq!(review.steps[0].kind, Kind::Change);
    let place = review.steps[0].place.clone().unwrap();
    assert_eq!(locate(&place, "zero\none\ntwo\nthree\n"), Some(3..=4));
    assert_eq!(locate(&place, "one\n2\nthree\n"), None);
    assert_eq!(locate(&place, ""), None);
}

#[cfg(unix)]
#[test]
fn recorded_commands_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    let mode = std::fs::metadata(repo.dir.path().join("goals.db"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_run_in_the_background_proves_nothing() {
    let mut repo = Repo::new();
    repo.hook("UserPromptSubmit", json!({"prompt": "work"}));
    let asked =
        json!({"tool_name": "Bash", "tool_input": {"command": "slow", "run_in_background": true}});
    repo.hook("PostToolUse", asked);
    let moved = json!({"tool_name": "Bash", "tool_input": {"command": "moved"}, "tool_response": {"backgroundTaskId": "b1"}});
    repo.hook("PostToolUse", moved);
    let test =
        |command: &str| json!({"kind": "test", "title": "t", "why": "w", "command": command});
    let review = repo.submit(json!([test("slow"), test("moved")])).unwrap();
    assert!(
        review
            .steps
            .iter()
            .all(|step| step.proof == Some(Proof::Unclear))
    );
}

#[test]
fn a_request_the_agent_has_not_read_survives_its_review() {
    let mut repo = Repo::new();
    repo.hook("UserPromptSubmit", json!({"prompt": "work"}));
    let goal = repo.store.open_goal(&repo.root).unwrap().unwrap();
    repo.store.add_feedback(goal.id, "s", "", "read").unwrap();
    let shown = repo.store.open_feedback(goal.id).unwrap();
    repo.store.show_feedback(&shown).unwrap();
    repo.store
        .add_feedback(goal.id, "s", "", "too late")
        .unwrap();
    repo.submit(json!([{"kind": "ask", "title": "t", "why": "w"}]))
        .unwrap();
    let left = repo.store.open_feedback(goal.id).unwrap();
    assert_eq!(
        left.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(),
        ["too late"]
    );
}

#[test]
fn files_outside_a_sparse_checkout_are_not_deletions() {
    let repo = Repo::new();
    std::fs::create_dir(repo.root.join("far")).unwrap();
    std::fs::write(repo.root.join("far/b.txt"), "b\n").unwrap();
    git(&repo.root, &["add", "."]);
    git(
        &repo.root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "far",
        ],
    );
    let before = git::snapshot(&repo.root).unwrap();
    git(&repo.root, &["sparse-checkout", "set", "near"]);
    assert!(!repo.root.join("far/b.txt").exists());
    let after = git::snapshot(&repo.root).unwrap();
    assert_eq!(git::diff(&repo.root, &before, &after).unwrap(), []);
    let left = std::fs::read_dir(repo.root.join(".git")).unwrap();
    assert!(
        left.flatten()
            .all(|file| !file.file_name().to_string_lossy().starts_with("neati"))
    );
}

#[test]
fn edits_through_a_symlinked_path_are_recorded() {
    let repo = Repo::new();
    repo.hook("UserPromptSubmit", json!({"prompt": "work"}));
    let link = repo.dir.path().join("link");
    std::os::unix::fs::symlink(&repo.root, &link).unwrap();
    let edit = json!({"tool_name": "Edit", "tool_input": {"file_path": link.join("a.txt")}});
    repo.hook("PostToolUse", edit);
    let goal = repo.store.open_goal(&repo.root).unwrap().unwrap();
    let last = repo.store.events(goal.id).unwrap().pop().unwrap();
    assert_eq!((last.kind.as_str(), last.text.as_str()), ("edit", "a.txt"));
}
