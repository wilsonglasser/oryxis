viewport: 1200x750
mode: Zen
-----
# The embedded RDP client, end to end in the real app: `pane rdp` starts
# the RDP test server (ORYXIS_RDP_TEST_SERVER, crates/oryxis-rdp/test-server)
# and opens a session to it in a pane, over NLA with the server's own
# certificate pinned. The picture it serves is checked pixel by pixel in
# the crate's tests; here the pane comes up connected, draws (see the
# screenshot), and closing it ends the session.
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
screenshot embedded-rdp
type ctrl+shift+w
settle 500
absent "RDP test desktop"
expect "No active connection"
