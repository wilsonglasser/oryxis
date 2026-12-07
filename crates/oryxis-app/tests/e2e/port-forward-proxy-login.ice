viewport: 1240x1500
mode: Zen
-----
# Issue #291: a port forward the user toggles on through a command proxy
# that logs in first (a browser login, `ossh`) waits for the login, the
# way the terminal's connect card does (#223), instead of failing at the
# 15 s network budget. What the proxy prints shows over the cards with
# an "Open <host>" button for a link on its stderr, and Cancel stops the
# dial (and the proxy with it).
#
# The proxy here prints a login line and then sits silent, like one
# waiting on a browser. It was typed in the host editor, which is what
# pre-approves a command line.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
click "Continue"
settle 400
find "Label"
type "127.0.0.1"
settle 200
# The proxy row lives in the editor's Network section; the tall viewport
# keeps it above the fold (the emulator's wheel does not reach panels).
click "Network"
settle 400
click (1137, 1132)
settle 300
find "Command"
click (1137, 1092)
settle 400
click (1028, 1195)
type "sh -c 'echo Open https://sso.example/device in a browser >&2; exec sleep 120'"
click (1028, 219)
type "pxhost"
settle 200
click "Save"
settle 700

# One local forward through that host, filled by coordinate (text
# selectors cannot see text_input values).
click "Port Forwarding"
settle 400
click "New Port Forward"
settle 400
find "Name"
click (1028, 145)
type "px tunnel"
click (1028, 442)
type "18080"
click (1028, 517)
type "127.0.0.1"
click (1028, 591)
type "22"
click (862, 293)
settle 300
find "pxhost"
click (892, 335)
settle 300
click "Save"
settle 700
expect "px tunnel"

# The dial stays pending from here on: keep the idle wait short.
timeout 500
click "OFF"
settle 1200
expect "pxhost: The proxy says"
expect "Open https://sso.example/device in a browser"
expect "Open sso.example"
expect "Cancel"
# Past the 15 s network budget the dial is still waiting on the login.
wait 16000
settle 300
expect "pxhost: The proxy says"
absent "OFF"

# Cancel ends the dial: the banner goes and the rule is off again.
click "Cancel"
settle 600
absent "pxhost: The proxy says"
expect "OFF"
