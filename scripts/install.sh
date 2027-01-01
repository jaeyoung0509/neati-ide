#!/bin/bash
# Builds neati-goal and puts it where the Winc plugin and the Claude Code plugin expect it.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --package neati-goal
for plugin in winc-plugin claude-plugin; do
  mkdir -p "$plugin/bin"
  # Replaced, not overwritten: macOS kills a running program whose file changes.
  rm -f "$plugin/bin/neati-goal"
  cp target/release/neati-goal "$plugin/bin/neati-goal"
done
echo "Winc:        Settings > Plugins > Add Plugin > $PWD/winc-plugin"
echo "Claude Code: claude --plugin-dir $PWD/claude-plugin"
