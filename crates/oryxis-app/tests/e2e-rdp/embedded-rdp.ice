viewport: 1200x750
mode: Zen
-----
# The embedded RDP client, end to end in the real app: `pane rdp` starts
# the RDP test server (ORYXIS_RDP_TEST_SERVER, crates/oryxis-rdp/test-server)
# and opens a session to it in a pane, over NLA with the server's own
# certificate pinned. The picture it serves is checked pixel by pixel in
# the crate's tests; here the pane comes up connected, draws (see the
# screenshot), takes keys and the mouse, and closing it ends the session.
# Run by the `rdp` CI job, not the E2E shards: it needs the server built.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
# The session keeps sending updates, so the emulator never settles.
timeout 800
pane rdp
settle 300
wait 1500
settle 300
expect "RDP test desktop"
expect "● RDP test desktop, connected"
absent "Connecting..."
absent "Session ended"
# The desktop takes the pane's size first (Display Control): the server
# repaints its whole picture then, so the input checks below wait for it.
move (600.00, 400.00)
wait 400
move (601.00, 401.00)
pane pixel (1100, 600) is #ffffff
screenshot embedded-rdp
# Input reaches the server, which answers each kind on screen
# (crates/oryxis-rdp/test-server/src/main.rs). A key goes as its scan
# code, whatever this machine's layout types on it: the key that types
# ф under a Russian layout is the A key, cyan at the top-left. A key with
# no position (the emulator's plain typing) goes as the character it
# typed, orange beside it.
type ф@keya
pane pixel (20, 20) is #00ffff
type "z"
pane pixel (60, 20) is #ff8000
# A right click paints a purple square beside the pointer.
click right (600, 400)
pane pixel any is #8000ff
# A menu over the desktop keeps the keyboard while it is up: Q never
# reaches the server (its scan code would paint #101010 over the cyan
# square), and Esc closes the menu.
click right "RDP test desktop"
expect "Rename Tab"
type й@keyq
wait 500
pane pixel (20, 20) is #00ffff
type escape
# The emulator rebuilds no view after a key the global subscription
# answered (CLAUDE.md, harness caveats): a pointer move draws the frame
# every assertion after a key reads.
move (600, 400)
absent "Rename Tab"
# The P key makes the server send its pointer: the pane draws it over
# the picture at the local pointer (`pane pixel` reads the picture, so the
# screenshot is where it shows), the desktop under it untouched.
type з@keyp
pane pixel (20, 20) is #191919
move (900, 600)
screenshot rdp-pointer
pane pixel (905, 562) is #ffffff
# The app keeps its tab chords; Ctrl+Alt+Enter hands the desktop every
# key, Ctrl+Shift+W included (W's scan code paints its grey), and hands
# them back.
type ctrl+alt+enter
move (600, 400)
expect "All keys go to the remote desktop. Ctrl+Alt+Enter gives them back."
type ctrl+shift+ц@keyw
pane pixel (20, 20) is #111111
move (600, 400)
expect "RDP test desktop"
type ctrl+alt+enter
move (600, 400)
absent "All keys go to the remote desktop. Ctrl+Alt+Enter gives them back."
type ctrl+shift+w
settle 500
absent "RDP test desktop"
expect "No active connection"
