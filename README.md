# neati-ide

A prototype that records what Claude Code does **per goal** and lets you **play the work back step by step, next to the code**, inside the [Winc](https://github.com/DEEIX-AI/Winc) editor.

You keep using the official, unmodified `claude` in a terminal. Hooks record the work.

```
claude (terminal) ──hooks──▶ neati-goal ──▶ ~/.neati-goal/goals.db ──▶ Winc plugin (Goal panel)
       ▲                                                                        │
       └───────────────── /neati:fix ◀── change requests ───────────────────────┘
```

## Install

You need Rust, Git, Winc 0.4 or later, and Claude Code.

```bash
git clone https://github.com/jaeyoung0509/neati-ide.git
cd neati-ide
./scripts/install.sh
```

In Winc, open **Settings → Plugins → Add Plugin**, add the `winc-plugin` folder and allow its permissions.

## Usage

The panel's interface is currently in Korean only. The labels are given in parentheses below.

1. In a Winc terminal, go to the repository you want to work on and start Claude Code. Replace the path with the place where you cloned this repository.

   ```bash
   claude --plugin-dir /path/to/neati-ide/claude-plugin
   ```

2. Work as usual. Your first request (or `/goal …`) becomes the goal.
3. When the work is done, enter `/neati:playback`. Claude writes a review, and it appears in the Goal panel.
4. Press **Next** (다음) to jump to the code of each step. **Needs judgement** (판단할 것만) plays only the steps that need your decision, checks without a confirmed pass, and steps that changed since the last review.
5. To change something, type a request on that step. The panel puts `/neati:fix` into the terminal running Claude, and you press Enter yourself. The next review marks the steps that changed.
6. Press **Approve goal** (Goal 승인) to finish. Your next request starts a new goal.

## Good to know

- Test results come from the **recorded runs**, not from what Claude says. If files changed after a run, or a pipe hides whether it passed, the review says so.
- The recorded prompts, commands and replies are stored only on your computer, in `~/.neati-goal/goals.db`. Set `NEATI_GOAL_DB` to use another location.
- To keep the state before and after the work, it creates `refs/neati-goal/…` refs in your repository. It does not touch your branches, index or working files.

## Limitations

- The full flow has not been clicked through in an installed Winc app yet. The panel and the jumps to code were checked by connecting the plugin to the renderer in Winc's source.
- Winc lets a plugin open files only right after a click, so there is no hands-free playback. Jumping to a line in the diff view is not possible either.
- Codex is not supported yet.

## Structure

- `crates/goal-core`: storage, snapshots, hook handling and review validation. Independent of any interface.
- `crates/neati-goal`: the executable, with the commands and the Winc plugin.
- `winc-plugin`, `claude-plugin`: the folders to register in each program.
