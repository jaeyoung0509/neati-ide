//! Turns what Claude Code passes to its hooks into recorded events.

use crate::store::{NewEvent, Store};
use crate::{Result, clip, git};
use serde_json::Value;
use std::path::Path;

/// Characters kept of a prompt, a command or a reply.
const MAX_FIELD: usize = 4000;

/// Records one hook call. The first prompt in a repository without an open goal starts one.
pub fn receive(store: &Store, input: &Value) -> Result<()> {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    let Some(root) = git::root_of(Path::new(text("cwd"))) else {
        return Ok(());
    };
    let Some(event) = event(input, &root) else {
        return Ok(());
    };
    let goal = match store.open_goal(&root)? {
        Some(goal) => goal,
        None if event.kind == "prompt" && starts_goal(&event.text) => {
            let title = event.text.strip_prefix("/goal ").unwrap_or(&event.text);
            store.start_goal(&root, title)?
        }
        None => return Ok(()),
    };
    store.record(goal.id, &event)
}

/// Commands such as `/clear` do not describe a goal. `/goal <text>` does.
fn starts_goal(prompt: &str) -> bool {
    !prompt.starts_with('/') || prompt.starts_with("/goal ")
}

fn event(input: &Value, root: &Path) -> Option<NewEvent> {
    let text = |value: &Value, key: &str| {
        let found = value.get(key).and_then(Value::as_str);
        found.unwrap_or_default().trim().to_owned()
    };
    let tool = text(input, "tool_name");
    let arguments = input.get("tool_input").unwrap_or(&Value::Null);
    let name = text(input, "hook_event_name");
    let (kind, line) = match name.as_str() {
        "UserPromptSubmit" => match text(input, "prompt") {
            // Claude Code reports finished background work this way. The user did not write it.
            prompt if prompt.starts_with("<task-notification>") => return None,
            prompt => ("prompt", prompt),
        },
        "Stop" => ("reply", text(input, "last_assistant_message")),
        "SubagentStop" => ("subagent", text(input, "agent_type")),
        "PostToolUse" | "PostToolUseFailure" => match tool.as_str() {
            // Its own calls are not part of the work on the goal.
            "Bash" if text(arguments, "command").starts_with("neati-goal ") => return None,
            // Nothing tells later whether a command in the background succeeded.
            "Bash" if in_background(input) => ("background", text(arguments, "command")),
            "Bash" => ("command", text(arguments, "command")),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let path = [
                    text(arguments, "file_path"),
                    text(arguments, "notebook_path"),
                ]
                .concat();
                // Scratch files elsewhere do not change the goal.
                let path = Path::new(&path);
                let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
                let inside = path.strip_prefix(root).ok()?;
                ("edit", inside.to_string_lossy().into_owned())
            }
            _ => ("tool", tool),
        },
        _ => return None,
    };
    if line.is_empty() {
        return None;
    }
    Some(NewEvent {
        agent: "claude",
        session: text(input, "session_id"),
        kind,
        text: clip(&line, MAX_FIELD),
        ok: name != "PostToolUseFailure",
    })
}

/// Whether a command was started in the background, or moved there by the user.
fn in_background(input: &Value) -> bool {
    input["tool_input"]["run_in_background"] == true
        || input["tool_response"]["backgroundTaskId"].is_string()
}
