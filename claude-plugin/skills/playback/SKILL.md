---
name: playback
description: Write the step-by-step review of the current goal that the Winc editor plays back. Use when the work on a goal is finished or the user asks for a playback review.
allowed-tools: Bash(neati-goal status) Bash(neati-goal review *) Read Grep Glob
---

Write a review that lets the user judge this goal without reading the whole diff.

1. Run `neati-goal status`. It lists the changed files with their new line numbers and the commands that were recorded.
2. Read the changed code. Describe what is there now, not what you meant to write.
3. If a check ran only inside a pipe (`test | tail`), or files were edited after it, run it again on its own. Its exit status is what the user is shown.
4. Pipe the review to `neati-goal review` as JSON:

```bash
neati-goal review <<'JSON'
{
  "title": "A short name for the goal",
  "summary": "One or two sentences: what is different for the user now.",
  "steps": [
    {"kind": "problem", "title": "...", "why": "...", "file": "src/a.rs", "lines": [10, 18]},
    {"kind": "decision", "title": "...", "why": "..."},
    {"kind": "change", "title": "...", "why": "...", "file": "src/a.rs", "lines": [20, 41]},
    {"kind": "test", "title": "...", "why": "...", "command": "cargo test refunds"},
    {"kind": "ask", "title": "...", "why": "...", "file": "src/a.rs", "lines": [33, 33]}
  ]
}
JSON
```

Rules for the steps:

- Write in the language the user writes in. 4 to 8 steps, 12 at most.
- Order them as a story: the problem, the decisions, the changes, the checks, and last what the user has to judge.
- `why` says why, in one to three sentences. The code is already on screen beside it.
- `lines` is the smallest range that shows the point, rarely more than 30 lines. It needs `file`. A `change` needs both.
- `command` of a `test` step is copied exactly from the recorded commands. It is compared with the recording, and the user sees whether it passed, failed or never ran. Leave out checks that did not happen.
- `ask` is for real judgement calls: trade-offs, unverified assumptions, risky or missing behaviour. Say what you are unsure of. If there is nothing, leave it out.

If the command reports problems, correct the JSON and run it again. If it warns about files that no step shows, add a step when the change matters. Then tell the user in one line that the review is ready in Winc.
