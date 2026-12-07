viewport: 1240x2300
mode: Zen
-----
# Issue #296: a saved host gets a shortcut that opens it in a new tab,
# like a click on its card. The chord is the device's (device.json, on
# the vault's entry), recorded in the host editor's Terminal section,
# and a chord something else holds is refused. The tall viewport keeps
# the row above the fold (the emulator's wheel does not reach panels).
#
# The host points at a port nothing answers on: the tab and its connect
# card are what prove the chord fired.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
click "Continue"
settle 400
find "Label"
type "127.0.0.1"
click (1028, 219)
type "chordhost"
click (1145, 608)
type ctrl+a
type "1"
settle 200
click "Save"
settle 700
click right "chordhost"
settle 300
click "Edit"
settle 500
click "Terminal Settings"
settle 400
expect "Shortcut"
# The command palette's chord is the table's: refused, nothing recorded.
click "Record"
settle 200
type ctrl+shift+p
settle 300
absent "Ctrl + Shift + P"
type ctrl+alt+h
settle 300
expect "Ctrl + Alt + H"
type escape
settle 400

# A restart keeps it (the device's file), and the chord opens the host.
reset
settle
expect "chordhost"
timeout 800
type ctrl+alt+h
settle 600
expect "SSH 127.0.0.1:1"
