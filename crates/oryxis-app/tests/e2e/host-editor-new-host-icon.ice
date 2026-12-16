viewport: 1200x750
mode: Zen
-----
# Issue #306: the icon of a host not saved yet opens the icon / color
# picker too (it was a static badge until the first save); the choice
# waits in the form and the first save writes it. The badge itself is
# drawn, not text: the screenshot check covers it, this pins the door.
click "Skip"
click "Continue without password"
expect "Create host"
click "Continue"
expect "New Host"
absent "Custom icon"
click (830, 455)
settle 250
expect "Custom icon"
expect "Reset to auto"
click "Cancel"
settle 250
absent "Custom icon"
expect "New Host"
