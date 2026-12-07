viewport: 1200x750
mode: Zen
-----
# Issue #282: "Copy host address" on a tab's menu does not need the tab
# to be connected. A pin restored by a restart is DORMANT (nothing has
# dialled yet), and its host is the one the pin reopens, so the address
# is there to copy.
#
# The host points at a port nothing answers on; the tab is pinned while
# it dials, and `reset` (keeping the vault) brings the pin back dormant.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
click "Continue"
settle 400
find "Label"
type "127.0.0.1"
click (988, 219)
type "copyhost"
click (1105, 608)
type ctrl+a
type "1"
settle 200
click "Save"
settle 700
timeout 800
click "copyhost"
settle 300
click right (300, 20)
settle 400
click "Pin tab"
settle 500
reset
settle
# Back on Hosts: nothing dialled.
expect "Hosts"
expect "copyhost"
# The dormant pin is the compact chip after Home.
click right (164, 20)
settle 400
expect "Unpin tab"
click "Copy host address"
settle 500
clipboard is "127.0.0.1"
