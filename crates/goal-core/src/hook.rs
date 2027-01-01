//! Turns what Claude Code passes to its hooks into recorded events.

use crate::store::{NewEvent, Store};
use crate::{Result, clip, git};
use serde_json::Value;
use std::path::Path;

/// Characters kept of each string in a stored payload.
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
        "UserPromptSubmit" => ("prompt", text(input, "prompt")),
        "Stop" => ("reply", text(input, "last_assistant_message")),
        "SubagentStop" => ("subagent", text(input, "agent_type")),
        "PostToolUse" | "PostToolUseFailure" => match tool.as_str() {
            // Its own calls are not part of the work on the goal.
            "Bash" if text(arguments, "command").starts_with("neati-goal ") => return None,
            "Bash" => ("command", text(arguments, "command")),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let path = [
                    text(arguments, "file_path"),
                    text(arguments, "notebook_path"),
                ]
                .concat();
                // Scratch files elsewhere do not change the goal.
                let inside = Path::new(&path).strip_prefix(root).ok()?;
                ("edit", inside.to_string_lossy().into_owned())
            }
            _ => ("tool", tool),
        },
        _ => return None,
    };
    if line.is_empty() {
        return None;
    }
    let mut payload = input.clone();
    shorten(&mut payload);
    Some(NewEvent {
        agent: "claude",
        session: text(input, "session_id"),
        kind,
        text: clip(&line, MAX_FIELD),
        ok: name != "PostToolUseFailure",
        payload: payload.to_string(),
    })
}

fn shorten(value: &mut Value) {
    match value {
        Value::String(text) => *text = clip(text, MAX_FIELD),
        Value::Array(items) => items.iter_mut().for_each(shorten),
        Value::Object(fields) => fields.values_mut().for_each(shorten),
        _ => {}
    }
}
