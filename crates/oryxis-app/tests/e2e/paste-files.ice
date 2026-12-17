viewport: 1200x750
mode: Zen
-----
# Files on the clipboard (a file manager's Copy: a file list and no
# text) are pasted where a drop would land. On Windows this is how files
# reach an elevated window, where the system refuses every drag from
# Explorer.
#
# The dual pane: Ctrl+V uploads into the REMOTE pane only. With the
# Local pane holding the keyboard nothing happens; with the remote pane
# holding it (Tab), the unmounted pane says it has no host, the answer a
# drop there gets. A clipboard of TEXT pastes no files there either.
#
# A local shell: the paste types the quoted path, as a drop does, so
# `touch` + paste + Enter makes the file, seen in the Local pane after.
# A key answered by the global key subscription rebuilds no view in the
# emulator, so a pointer move draws the frame each assert reads.
click "Skip"
click "Continue without password"
settle
type ctrl+shift+e
settle
# Dismiss the host picker: the remote pane stays unmounted.
click (785, 166)
settle
clipboard files "~/pasted-one.txt" "~/pasted-two.txt"
click (300, 400)
type ctrl+v
move (300, 410)
settle
absent "Not connected to a host"
type tab
clipboard "not a file"
type ctrl+v
move (1000, 610)
settle
absent "Not connected to a host"
clipboard files "~/pasted-one.txt" "~/pasted-two.txt"
type ctrl+v
move (1000, 600)
settle
expect "Not connected to a host"
# The terminal half. The sandbox's first local shell: the PATH scan runs
# on a thread that sends no event, so `wait` holds until the tab is drawn.
timeout 800
type ctrl+shift+l
wait "bash (default)"
clipboard files "~/pasted-marker"
type "touch "
type ctrl+shift+v
type enter
wait 1500
# The Local pane listed its folder before the shell made the file:
# Refresh from its background menu reads it again.
click "SFTP"
settle
click right (300, 500)
settle
click "Refresh"
wait "pasted-marker"
