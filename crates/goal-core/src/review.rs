//! The review: steps written by the agent, checked against the diff and the recorded events.

use crate::git::{self, FileDiff};
use crate::store::{Event, Goal, Store};
use crate::{Result, clip};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;
use std::time::UNIX_EPOCH;

pub const MAX_STEPS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// What was wrong or missing before.
    Problem,
    /// A design choice.
    Decision,
    /// What the code does now.
    Change,
    /// How it was checked.
    Test,
    /// Something the user has to judge.
    Ask,
}

/// What the agent writes for one step.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub kind: Kind,
    pub title: String,
    pub why: String,
    #[serde(default)]
    pub file: Option<String>,
    /// First and last line, 1-based.
    #[serde(default)]
    pub lines: Option<(usize, usize)>,
    /// The command a `test` step relies on.
    #[serde(default)]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftReview {
    /// Short name for the goal, in place of the prompt that started it.
    #[serde(default)]
    pub title: Option<String>,
    pub summary: String,
    pub steps: Vec<Draft>,
}

/// What the recorded events say about the command of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proof {
    /// The last recorded run succeeded and no edit followed it.
    Passed,
    /// The last recorded run succeeded, but files were edited after it.
    Outdated,
    Failed,
    /// It ran, but whether the check passed is unknown, as in `test | tail` or in the background.
    Unclear,
    /// No such run was recorded.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub file: String,
    pub start: usize,
    pub end: usize,
    /// Text of the lines, to find them again after later edits.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub kind: Kind,
    pub title: String,
    pub why: String,
    pub place: Option<Place>,
    pub command: Option<String>,
    pub proof: Option<Proof>,
    /// Whether the lines changed since the review before this one.
    pub fresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: i64,
    /// Tree the review describes.
    pub tree: String,
    pub summary: String,
    pub steps: Vec<Step>,
    /// Changed files that no step shows.
    pub uncovered: Vec<String>,
    pub added: usize,
    pub removed: usize,
    pub files: usize,
}

/// Checks `draft` and stores it as the newest review of `goal`.
///
/// Every problem is reported at once, so that the agent can correct its draft in one go.
pub fn submit(store: &mut Store, goal: &Goal, draft: DraftReview) -> Result<Review> {
    let tree = git::snapshot(&goal.root)?;
    let changed = git::diff(&goal.root, &goal.base, &tree)?;
    let previous = store.latest_review(goal.id)?;
    let since = match &previous {
        Some(previous) => git::diff(&goal.root, &previous.tree, &tree)?,
        None => Vec::new(),
    };
    let events = store.events(goal.id)?;
    let edited = last_edit(goal, &changed);
    let mut problems = Vec::new();
    if draft.summary.trim().is_empty() {
        problems.push("summary is empty".to_owned());
    }
    if draft.steps.is_empty() || draft.steps.len() > MAX_STEPS {
        problems.push(format!("give 1 to {MAX_STEPS} steps"));
    }
    let mut steps = Vec::new();
    for (at, step) in draft.steps.into_iter().enumerate() {
        match check(goal, &tree, step, &events, edited) {
            Ok(mut step) => {
                step.fresh = previous.is_some()
                    && (step.place.as_ref())
                        .is_some_and(|p| touches(&since, &p.file, p.start..=p.end));
                steps.push(step);
            }
            Err(error) => problems.push(format!("step {}: {error}", at + 1)),
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("\n").into());
    }
    let shown = |file: &FileDiff| {
        (steps.iter().filter_map(|step| step.place.as_ref())).any(|place| place.file == file.path)
    };
    let mut review = Review {
        id: 0,
        tree,
        summary: draft.summary.trim().to_owned(),
        uncovered: (changed.iter().filter(|file| !shown(file)))
            .map(|file| file.path.clone())
            .collect(),
        added: changed.iter().map(|file| file.added).sum(),
        removed: changed.iter().map(|file| file.removed).sum(),
        files: changed.len(),
        steps,
    };
    review.id = store.save_review(goal, &review)?;
    if let Some(title) = draft.title.filter(|title| !title.trim().is_empty()) {
        store.rename(goal.id, &clip(title.trim(), 80))?;
    }
    Ok(review)
}

/// When a changed file was last written, whoever wrote it.
fn last_edit(goal: &Goal, changed: &[FileDiff]) -> i64 {
    let modified = |file: &FileDiff| {
        let time = std::fs::metadata(goal.root.join(&file.path))
            .ok()?
            .modified()
            .ok()?;
        Some(time.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
    };
    changed.iter().filter_map(modified).max().unwrap_or(0)
}

fn check(goal: &Goal, tree: &str, draft: Draft, events: &[Event], edited: i64) -> Result<Step> {
    if draft.title.trim().is_empty() || draft.why.trim().is_empty() {
        return Err("title and why must not be empty".into());
    }
    let place = match (draft.file, draft.lines) {
        (None, None) => None,
        (Some(file), Some((start, end))) => {
            let text = git::show(&goal.root, tree, &file)
                .ok_or_else(|| format!("{file} is not a file of this repository"))?;
            let count = text.lines().count();
            if start == 0 || start > end || end > count {
                return Err(format!("lines {start}-{end} are not in {file} (1-{count})").into());
            }
            let lines: Vec<_> = text.lines().skip(start - 1).take(end - start + 1).collect();
            Some(Place {
                file,
                start,
                end,
                text: lines.join("\n"),
            })
        }
        _ => return Err("give file and lines together".into()),
    };
    if draft.kind == Kind::Change && place.is_none() {
        return Err("a change step needs file and lines".into());
    }
    let command = draft.command.filter(|command| !command.trim().is_empty());
    if draft.kind == Kind::Test && command.is_none() {
        return Err("a test step needs the command that was run".into());
    }
    Ok(Step {
        kind: draft.kind,
        title: clip(draft.title.trim(), 120),
        why: draft.why.trim().to_owned(),
        proof: command
            .as_deref()
            .map(|command| proof(events, command, edited)),
        place,
        command,
        fresh: false,
    })
}

/// Looks for the last recorded run of exactly `command`. `edited` is the time of the last edit.
fn proof(events: &[Event], command: &str, edited: i64) -> Proof {
    let run = events
        .iter()
        .rposition(|event| is_run(event) && event.text == command.trim());
    match run {
        None => Proof::Missing,
        Some(at) if !events[at].ok => Proof::Failed,
        Some(at) if edited > events[at].at => Proof::Outdated,
        Some(at) if events[at..].iter().any(|event| event.kind == "edit") => Proof::Outdated,
        Some(at) if events[at].kind == "background" || hides_status(command) => Proof::Unclear,
        Some(_) => Proof::Passed,
    }
}

fn is_run(event: &Event) -> bool {
    event.kind == "command" || event.kind == "background"
}

/// Whether `command` can succeed although the check in it failed: the shell reports only the last
/// part of a pipe or a sequence. `a && b` reports both.
fn hides_status(command: &str) -> bool {
    let mut quote = None;
    let mut previous = ' ';
    let mut characters = command.trim().chars().peekable();
    while let Some(c) = characters.next() {
        let next = characters.peek().copied();
        match (quote, c) {
            // A backslash is an ordinary character between single quotes.
            (Some(open), _) if c == open && (c == '\'' || previous != '\\') => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') if previous != '\\' => quote = Some(c),
            (None, '|') if next == Some('|') || previous == '|' => return true,
            (None, '|') if !command.contains("pipefail") => return true,
            (None, ';' | '\n') => return true,
            (None, '&') if next == Some('&') || previous == '&' => {}
            (None, '&') if previous != '>' && next != Some('>') => return true,
            _ => {}
        }
        previous = c;
    }
    false
}

fn touches(files: &[FileDiff], path: &str, lines: RangeInclusive<usize>) -> bool {
    (files.iter().filter(|file| file.path == path)).any(|file| {
        (file.hunks.iter()).any(|hunk| hunk.start() <= lines.end() && lines.start() <= hunk.end())
    })
}

/// The lines of `place` in the current `text` of its file: the match closest to where they were.
pub fn locate(place: &Place, text: &str) -> Option<RangeInclusive<usize>> {
    let lines: Vec<_> = text.lines().collect();
    let wanted: Vec<_> = place.text.split('\n').collect();
    (lines.windows(wanted.len()).enumerate())
        .filter(|(_, window)| *window == wanted)
        .map(|(at, _)| at + 1)
        .min_by_key(|start| start.abs_diff(place.start))
        .map(|start| start..=start + wanted.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::hides_status;

    #[test]
    fn only_commands_that_report_the_check_itself_count() {
        for command in [
            "cargo test",
            "cd a && cargo test 2>&1",
            "grep 'a|b;c' x",
            "set -o pipefail && t | tail",
        ] {
            assert!(!hides_status(command), "{command}");
        }
        for command in [
            "t | tail -5",
            "t 2>&1 | tail",
            "t || true",
            "t; echo done",
            "t\necho",
            "t &",
            r"grep 'a\' x | tail",
        ] {
            assert!(hides_status(command), "{command}");
        }
    }
}
