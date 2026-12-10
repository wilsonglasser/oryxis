viewport: 1200x750
mode: Zen
-----
# A saved VNC host opens the embedded client in a tab, from its card, the
# same pane an RDP host gets. `pane vnc host` starts TigerVNC's Xvnc
# (ORYXIS_VNC_TEST_XVNC, the password file made with
# ORYXIS_VNC_TEST_PASSWD), paints its desktop #00a0ff and saves a host at
# it. A host with the password stored goes straight in; one without asks
# for it (the server wants one) and goes in with what was typed.
# Run by the `rdp` CI job, not the E2E shards: it needs Xvnc.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
pane vnc host "Vnc desktop"
pane vnc host "Vnc asks" no password
settle 300
expect "Vnc desktop"
# The session keeps sending updates, so the emulator never settles.
timeout 800
click "Vnc desktop"
wait "● Vnc desktop, connected"
pane pixel (20, 20) is #00a0ff
screenshot vnc-host-connected
# The app's Close Tab chord closes the tab and lands on the cards.
type ctrl+shift+w
wait "No active connection"
click "Vnc asks"
wait "Remote desktop login"
type "oryxis"
type enter
wait "● Vnc asks, connected"
pane pixel (500, 300) is #00a0ff
