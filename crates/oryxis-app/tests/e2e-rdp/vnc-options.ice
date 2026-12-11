viewport: 1200x1500
mode: Zen
-----
# A VNC host's own rows in the editor: the picture asked of the server,
# the sound (QEMU streams it), view only, a shared session, a Mac's own
# mode and the machine behind an xvp proxy, in place of RDP's (no drive or Windows
# login rows). A choice comes
# back from the saved host when the editor is opened again.
# Run by the `rdp` CI job, not the E2E shards: `pane vnc host` needs Xvnc.
click "Skip"
click "Continue without password"
expect "Create host"
pane vnc host "Vnc options"
settle 300
click right "Vnc options"
click "Edit"
settle 300
expect "Picture"
expect "Automatic"
expect "View only"
expect "Let other viewers stay"
expect "Mac's own mode"
expect "Screen Sharing's own login and encrypted session, with a user and password. Off: the older Apple Remote Desktop login."
expect "xvp target"
expect "The machine an xvp proxy connects you to. Empty unless the server is one."
expect "Sound"
absent "Share a folder"
absent "Authentication"
click "Automatic"
settle 200
click "Lossless"
settle 300
# The editor writes on close; reopened, the choice comes back.
click (1168.00, 72.00)
settle 300
absent "Edit Host"
click right "Vnc options"
click "Edit"
settle 300
expect "Lossless"
absent "Automatic"
