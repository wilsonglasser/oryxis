viewport: 1200x750
mode: Zen
-----
# The remote desktop follows the pane's area through Display Control:
# the test server starts every connection at 640x480 and redraws its
# quadrants at whatever size the client asks. The pane asks once its area
# has held still for a moment; F11 (immersive fullscreen) gives it the
# whole window, and leaving it gives the chrome back. The emulator sends
# no timed redraws, so a pointer move after the wait is what lets the
# widget look again (a real window redraws on its own).
# Run by the `rdp` CI job, not the E2E shards: it needs the server built.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
pane rdp host "Test desktop"
settle 300
expect "Test desktop"
timeout 800
click "Test desktop"
wait "Unknown remote desktop certificate"
click "Trust and connect"
wait "● Test desktop, connected"
move (600.00, 400.00)
wait 400
move (601.00, 401.00)
# Past 640x480: the desktop took the pane's size, its bottom-right
# quadrant white where the first picture had nothing.
pane pixel (1100, 600) is #ffffff
screenshot rdp-resize-pane
# Immersive fullscreen: the whole 1200x750 window, and the blinking
# square at the new centre.
type f11
move (600.00, 400.00)
wait 400
move (601.00, 401.00)
pane pixel (1190, 740) is #ffffff
pane pixel any is #ffff00
screenshot rdp-resize-fullscreen
# Back with the chrome: smaller again, still connected.
type f11
move (600.00, 400.00)
wait 400
move (601.00, 401.00)
wait "● Test desktop, connected"
pane pixel (1100, 600) is #ffffff
