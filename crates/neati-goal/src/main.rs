//! One program for the three sides of a goal: the Claude Code hook that records it, the commands
//! Claude runs to write its review, and the Winc plugin that plays the review back.

mod language;
mod page;
mod plugin;
mod wire;

use goal_core::review::{self, DraftReview, Proof};
use goal_core::store::{self, Goal, Store};
use goal_core::{Result, git, hook};
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: neati-goal <command>
  start <title>   start a goal in this repository
  status          show the goal, what changed and the open requests
  review          read a review as JSON from standard input, check it and store it
  hook            record one Claude Code hook call from standard input
  plugin          run as the main process of the Winc plugin";

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let command = arguments.next().unwrap_or_default();
    let rest = arguments.collect::<Vec<_>>().join(" ");
    let result = match command.as_str() {
        "start" => start(&rest),
        "status" => status(),
        "review" => review(),
        "hook" => {
            // A recording problem must never stop the agent.
            if let Err(error) = record() {
                eprintln!("neati-goal: {error}");
            }
            Ok(())
        }
        "plugin" => plugin::run(),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn open() -> Result<Store> {
    Store::open(&store::default_path()?)
}

fn root() -> Result<PathBuf> {
    Ok(git::root_of(&std::env::current_dir()?).ok_or("not inside a git repository")?)
}

fn current(store: &Store) -> Result<Goal> {
    let goal = store.open_goal(&root()?)?;
    Ok(goal.ok_or("no open goal here. Start one with: neati-goal start <title>")?)
}

fn input() -> Result<String> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    Ok(text)
}

fn record() -> Result<()> {
    hook::receive(&open()?, &serde_json::from_str(&input()?)?)
}

fn start(title: &str) -> Result<()> {
    let goal = open()?.start_goal(&root()?, title)?;
    println!("goal {}: {}", goal.id, goal.title);
    Ok(())
}

fn status() -> Result<()> {
    let store = open()?;
    let goal = current(&store)?;
    println!("goal {}: {}", goal.id, goal.title);
    println!("\nchanged files (new line numbers):");
    for file in git::diff(&goal.root, &goal.base, &git::snapshot(&goal.root)?)? {
        let hunks = (file.hunks.iter())
            .map(|lines| format!("{}-{}", lines.start(), lines.end()))
            .collect::<Vec<_>>();
        let note = if file.deleted { " (deleted)" } else { "" };
        let (added, removed) = (file.added, file.removed);
        println!(
            "  {}{note} +{added} -{removed}  {}",
            file.path,
            hunks.join(", ")
        );
    }
    println!("\nrecorded commands:");
    for event in store
        .events(goal.id)?
        .iter()
        .filter(|event| event.kind == "command" || event.kind == "background")
    {
        println!(
            "  [{}] {}",
            match (event.ok, event.kind.as_str()) {
                (false, _) => "failed",
                (true, "background") => "in background",
                (true, _) => "ok",
            },
            event.text
        );
    }
    let requests = store.open_feedback(goal.id)?;
    if !requests.is_empty() {
        println!("\nopen requests from the user:");
    }
    for request in &requests {
        println!(
            "  #{} {} ({}): {}",
            request.id, request.step, request.place, request.text
        );
    }
    store.show_feedback(&requests)
}

fn review() -> Result<()> {
    let mut store = open()?;
    let goal = current(&store)?;
    let draft: DraftReview = serde_json::from_str(&input()?)?;
    let review = review::submit(&mut store, &goal, draft)?;
    println!("stored a review with {} steps", review.steps.len());
    for step in &review.steps {
        let note = match step.proof {
            Some(Proof::Missing) => "no recorded run of this exact command",
            Some(Proof::Failed) => "the last recorded run failed",
            Some(Proof::Outdated) => "files were edited after the last run",
            Some(Proof::Unclear) => {
                "whether it passed is unknown. Run it alone, in the foreground and without a pipe"
            }
            Some(Proof::Passed) | None => continue,
        };
        println!("warning: \"{}\": {note}", step.title);
    }
    for file in &review.uncovered {
        println!("warning: no step shows {file}");
    }
    Ok(())
}
