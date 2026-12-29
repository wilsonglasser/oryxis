viewport: 1200x750
mode: Zen
-----
# A saved Remote Desktop host opens the embedded client in a tab, the way
# a user opens it: from its card. `pane rdp host` starts the RDP test
# server (ORYXIS_RDP_TEST_SERVER) and saves a host pointing at it. Its
# certificate is self-signed, so the first dial stops on the question:
# Enter is REFUSE (a stray key never trusts a certificate), the pane says
# so, Reconnect asks again, "Trust and connect" pins it and connects, and
# the next open goes straight in. A host with no stored password asks for
# one, and the typed password survives the certificate question.
# Run by the `rdp` CI job, not the E2E shards: it needs the server built.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
pane rdp host "Test desktop"
pane rdp host "Asks" no password
settle 300
expect "Test desktop"
# The session keeps sending updates, so the emulator never settles.
timeout 800
click "Test desktop"
wait "Unknown remote desktop certificate"
expect "Refuse"
expect "Connect once"
expect "Trust and connect"
screenshot rdp-host-certificate
type enter
wait "The server's certificate was refused"
expect "Session ended"
absent "Unknown remote desktop certificate"
click "Reconnect"
wait "Unknown remote desktop certificate"
click "Trust and connect"
wait "● Test desktop, connected"
absent "Unknown remote desktop certificate"
pane pixel (20, 20) is #ff0000
screenshot rdp-host-connected
# The desktop's own verbs ride the tab menu (a connected desktop takes the
# right click and the Menu key); the terminal's rows are not offered.
click right (250.00, 20.00)
expect "Send Ctrl+Alt+Del"
expect "Open in the system's client"
absent "Copy Screen"
absent "Save Output As…"
click "Send Ctrl+Alt+Del"
absent "Send Ctrl+Alt+Del"
# The chord's last press is Delete (scan code 0x53), which the server
# paints grey in its key square.
pane pixel (20, 20) is #535353
# A bare Ctrl+W is the desktop's (it closes a window there); the app's
# Close Tab chord (Ctrl+Shift+W) closes the tab.
type ctrl+w
settle 300
expect "● Test desktop, connected"
type ctrl+shift+w
wait "No active connection"
# Pinned: the next open asks nothing.
click "Test desktop"
wait "● Test desktop, connected"
absent "Unknown remote desktop certificate"
pane pixel (20, 20) is #ff0000
type ctrl+shift+w
wait "No active connection"
# No stored password: the login is asked, then the certificate of this
# host's own server, and the typed password still logs in after it.
click "Asks"
wait "Remote desktop login"
type "oryxis-harness"
type enter
wait "Unknown remote desktop certificate"
click "Connect once"
wait "● Asks, connected"
pane pixel (20, 20) is #ff0000
