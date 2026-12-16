viewport: 1200x750
mode: Zen
-----
# Issue #305: right-to-left text (Arabic, Hebrew, Persian) is laid out
# by the Unicode Bidirectional Algorithm and shaped as whole runs, on by
# default, with a switch in Settings > Terminal for a program that lays
# it out itself, and a nested switch that takes each paragraph's
# direction from its first letter (shown only while the first is on).
# The settings search finds both by the script a user would name. The drawing itself is inside the terminal canvas, which
# text selectors cannot see: oryxis-terminal's bidi tests pin the
# layout.
click "Skip"
click "Continue without password"
settle 250
click (1175.00, 64.00)
settle 250
type ctrl+f
type "persian"
wait 400
settle 250
expect "Right-to-left text"
type enter
wait 400
settle 250
expect "Right-to-left text"
expect "Detect paragraph direction"
expect "Smart contrast (rescue blue-on-blue)"
