viewport: 1200x750
mode: Zen
-----
# A pane is not always a terminal: the grid, the strip, focus and
# closing treat a pane of another kind (the remote desktop's) like any
# pane, and nothing meant for a terminal reaches it. `pane blank` makes
# one that shows nothing and is connected to nothing, the only way to
# have one before the first real kind exists.
# `timeout 500` once the PTY is live, like pane-end-card.ice: the zen
# emulator never quiesces with a running shell.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
click (160, 20)
expect "Local Shell"
timeout 500
click "Local Shell"
# The sandbox's first shell scans PATH on a thread before it opens,
# silent to `settle`: wait for its tab.
wait "bash (default)"
settle 400
# Beside the focused shell, focused itself: the chip and the status bar
# name the focused pane, and the chip counts two panes.
pane blank "Blank pane"
settle 300
expect "Blank pane"
expect "● Blank pane"
expect "2"
screenshot pane-not-a-terminal
# Focus moves by a click on either half, like between two shells.
click (300, 400)
settle 300
expect "● bash (default)"
absent "● Blank pane"
click (900, 400)
settle 300
expect "● Blank pane"
# Typing while it has the focus reaches no terminal: an `exit` that
# leaked into the shell beside it would end that shell, and the pane
# would say so.
type "exit"
type enter
settle 800
absent "Session ended"
# Closing it leaves the shell alone in its tab.
type ctrl+shift+w
settle 400
absent "Blank pane"
expect "● bash (default)"
absent "Session ended"
# With no terminal tab in front it opens as a tab of its own, and closes
# like one.
click "Personal"
settle 300
pane blank "Lone blank"
settle 300
expect "Lone blank"
expect "● Lone blank"
type ctrl+shift+w
settle 400
absent "Lone blank"
expect "bash (default)"
# The control for the leak check above: the same `exit` typed into the
# shell does end it, and the pane says so.
type "exit"
type enter
settle 800
expect "Session ended"
