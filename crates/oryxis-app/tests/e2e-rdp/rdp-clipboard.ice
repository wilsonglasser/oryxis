viewport: 1200x750
mode: Zen
-----
# Text crosses the clipboard both ways. The text on this machine's
# clipboard is handed to the desktop when the desktop gets the keyboard
# (here: when it connects in front); the test server's clipboard echoes
# it back as `echo:<text>`, which the desktop offers and the app writes
# to this machine's clipboard.
# Run by the `rdp` CI job, not the E2E shards: it needs the server built.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
clipboard "from this machine"
pane rdp host "Test desktop"
settle 300
expect "Test desktop"
timeout 800
click "Test desktop"
wait "Unknown remote desktop certificate"
click "Trust and connect"
wait "● Test desktop, connected"
wait 1500
clipboard is "echo:from this machine"
