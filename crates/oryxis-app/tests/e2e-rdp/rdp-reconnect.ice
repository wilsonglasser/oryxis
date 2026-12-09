viewport: 1200x750
mode: Zen
-----
# A desktop whose connection the network takes away comes back by
# itself, in the same pane: the test server drops the connection with no
# word to the client (`pane rdp drop`) and serves the next one only after
# a pause, so the pane's reconnecting plate is drawn over the last
# picture; the session dials again with the login that worked and the
# desktop is connected and drawing again, with nothing asked.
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
pane pixel (600, 400) is #ffffff
# The graphics pipeline's paint is out before the connection is dropped
# (the test server's event queue outlives a connection).
pane pixel (220, 20) is #00a0ff
pane rdp drop
wait "Connection lost. Reconnecting (1 of 20)…"
screenshot rdp-reconnecting
wait "● Test desktop, connected"
absent "Connection lost. Reconnecting (1 of 20)…"
move (600.00, 400.00)
pane pixel any is #ffff00
screenshot rdp-reconnected
