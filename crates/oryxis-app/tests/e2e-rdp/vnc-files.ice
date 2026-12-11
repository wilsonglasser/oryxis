viewport: 1200x750
mode: Zen
-----
# A VNC desktop whose server has a file transfer opens its files in the
# two-pane browser: the desktop tab's menu "Files", the server on the
# right. `pane vnc host "Label" files` starts the TightVNC file transfer
# test server (ORYXIS_VNC_TEST_TIGHTFT: libvncserver with TightVNC 1.x's
# extension, crates/oryxis-vnc/tests/servers), its root holding
# readme.txt. TightVNC 1.x has no rename or delete: the menu says only
# what the protocol does. A download is proved by the file still drawn
# once the remote pane moved away, an upload by the folder drawn once the
# local pane moved into it.
# Run by the `rdp` CI job, not the E2E shards.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
pane vnc host "Desk files" files
settle 300
# The session keeps sending updates, so the emulator never settles.
timeout 800
click "Desk files"
wait "● Desk files, connected"
click right "Desk files"
click "Files"
wait "readme.txt"
# The remote row's menu: transfers and a new folder, nothing else.
click right (673, 165)
expect "Download to local"
expect "New folder"
absent "Rename"
absent "Delete"
absent "Properties"
click "New folder"
type "made"
type enter
wait "made"
# Down: double-click is a transfer on a desktop's files.
click double "readme.txt"
wait 1500
# Into the new (empty) folder: the readme still drawn is the local copy.
click double "made"
wait 1000
expect "readme.txt"
# Up: a local folder, sent into the remote folder now shown.
click right "readme.txt"
click "New folder"
type "outbox"
type enter
wait "outbox"
click right "outbox"
click "Upload to Desk files"
wait 1500
# Into the (empty) local folder: the outbox still drawn is the remote one.
click double (56, 193)
wait 1000
expect "outbox"
