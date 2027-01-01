---
name: fix
description: Work through the change requests the user left during the playback review in Winc.
disable-model-invocation: true
allowed-tools: Bash(neati-goal status) Bash(neati-goal review *)
---

1. Run `neati-goal status` and read the open requests from the user. Each names the review step and the lines it is about.
2. Handle every request. When you disagree with one or it cannot be done, leave the code as it is and explain that in an `ask` step of the new review.
3. Run the checks that cover the change.
4. Write a new review with the `neati:playback` skill. Winc marks the steps whose lines changed, and the user reviews only those.
