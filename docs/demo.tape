# Demo recording for the README GIF, scripted for charmbracelet/vhs.
# Generate with:  vhs docs/demo.tape   →   docs/demo.gif
#
# Prereqs: `cargo build --release`, then import the bundled demo once:
#   ./target/release/graphtatui --config examples/demo.dataset.toml import
# (For a meatier demo, import YAGO3-10 and seed `Albert_Einstein` instead.)

Output docs/demo.gif

Set Shell bash
Set FontSize 16
Set Width 1200
Set Height 720
Set Padding 16
Set Theme "Catppuccin Mocha"

Hide
Type "export PATH=$PWD/target/release:$PATH" Enter
Show

Type "graphtatui --config examples/demo.dataset.toml tui" Enter
Sleep 1.5s

# Fuzzy-find a node to seed.
Type "/" Sleep 600ms
Type "cat" Sleep 1s
Enter Sleep 1.5s

# Expand its neighbourhood, then explore.
Type "b" Sleep 2s
Type "j" Sleep 600ms
Type "b" Sleep 2s

# Open the stats dashboard, then cycle themes.
Type "s" Sleep 2s
Type "s"
Type "t" Sleep 1.5s
Type "t" Sleep 1.5s
Type "t" Sleep 1s

# Back-navigate and quit.
Type "u" Sleep 1.2s
Type "q"
Sleep 800ms
