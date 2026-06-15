# Demo recording for the README GIF, scripted for charmbracelet/vhs.
# Generate with:  vhs docs/demo.tape   →   docs/demo.gif
#
# Prereqs:
#   cargo build --release
#   ./target/release/graphtatui --config examples/demo.dataset.toml import
# (For a meatier demo, import YAGO3-10 and seed Albert_Einstein instead.)
#
# Note: this drives the command palette (`:`) rather than the `/` fuzzy finder,
# because the finder loads its node list on a background thread — palette
# commands are synchronous and record deterministically.

Output docs/demo.gif

Set Shell bash
Set FontSize 16
Set Width 1200
Set Height 720
Set Padding 16
Set Theme "Catppuccin Mocha"

Hide
Type "export PATH=$PWD/target/release:$PATH" Enter
Type "clear" Enter
Show

Type "graphtatui --config examples/demo.dataset.toml tui" Enter
Sleep 2s

# Seed a node via the command palette (deterministic, no async load).
Type ":seed /c/en/cat" Sleep 500ms Enter
Sleep 1.5s

# Expand its neighbourhood and walk the graph.
Type "b" Sleep 2s
Type "j" Sleep 500ms
Type "b" Sleep 2s

# Shortest path between two nodes, highlighted on the canvas.
Type ":path /c/en/puppy /c/en/kitten" Sleep 500ms Enter
Sleep 2.5s

# Stats dashboard, then cycle the themes.
Type "s" Sleep 2s
Type "s"
Type "t" Sleep 1.5s
Type "t" Sleep 1.5s
Type "t" Sleep 1s

# Step back through focus history, then quit.
Type "u" Sleep 1.2s
Type "q"
Sleep 800ms
