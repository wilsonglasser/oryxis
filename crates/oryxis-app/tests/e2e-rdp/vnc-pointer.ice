viewport: 1200x750
mode: Zen
-----
# A machine that takes the mouse's movement, not its position (QEMU with
# no tablet: its PS/2 mouse is relative; `pane vnc host "Label" machine`
# starts one from ORYXIS_VNC_TEST_QEMU, no guest, the BIOS on its
# screen). The pane says so; a click holds the cursor for it (the
# emulator grants the hold), Ctrl+Alt+G gives it back, and a tab switch
# lets it go too. The motion itself is proved against QEMU in the crate
# (`a_machine_with_a_relative_mouse_gets_the_motion`).
# Run by the `rdp` CI job, not the E2E shards.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
pane vnc host "VM" machine
settle 300
# The session keeps sending updates, so the emulator never settles.
timeout 800
click "VM"
wait "● VM, connected"
wait "This machine takes the mouse's movement: click to give it the mouse."
click (600, 400)
wait "The mouse is the remote machine's. Ctrl+Alt+G gives it back."
# The chord is answered by the key subscription, which rebuilds no view:
# a move draws the pane again.
type ctrl+alt+g
move (610, 410)
wait "This machine takes the mouse's movement: click to give it the mouse."
# Held again, then the Home tab: let go, so it waits for a click again.
click (600, 400)
wait "The mouse is the remote machine's. Ctrl+Alt+G gives it back."
click "Personal"
click "VM"
wait "This machine takes the mouse's movement: click to give it the mouse."
