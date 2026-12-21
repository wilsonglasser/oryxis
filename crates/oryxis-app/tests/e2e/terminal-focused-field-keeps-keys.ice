viewport: 1200x750
mode: Zen
-----
# A key a focused text field takes is that field's, wherever the pointer
# rests (issue #284: with the sidebar's chat focused and the pointer over
# the terminal, every key landed in the field AND in the shell). The
# sidebar's host search stands in for the chat (the chat tab needs an AI
# provider). Text selectors cannot read the grid, so the shell says what
# it got through "Copy Last Command + Output": the harness bash is given
# the OSC 133 marks a shell integration emits (as terminal-copy-last-
# command.ice does), and a leaked "zqx" would sit in front of the command
# typed after it.
settle 250
click "Skip"
settle 250
click "Continue without password"
settle 250
timeout 500
type ctrl+shift+l
# The sandbox's first shell scans PATH on a thread before it opens,
# silent to `settle`: wait for its tab.
wait "bash (default)"
settle 250
expect "bash (default)"
type "PS1='\\[\\e]133;D;0\\a\\e]133;A\\a\\]$ \\[\\e]133;B\\a\\]'"
type enter
settle 400
type "trap '[[ -n $__oc ]] || { __oc=1; printf \"\\e]133;C\\a\"; }' DEBUG; PROMPT_COMMAND+=('__oc=')"
type enter
settle 400
# Sidebar on, its Hosts tab, focus the search field.
type ctrl+shift+b
settle 400
click (877, 65)
settle 300
click (1025, 114)
settle 200
# The pointer goes back over the terminal; the field keeps the focus.
move (400, 300)
settle 200
type "zqx"
settle 400
# So does a paste: the chord is also the terminal's, and it used to land
# in both.
clipboard "vbn"
type ctrl+shift+v
settle 600
# And select-all with copy: they mean the field's text, not the grid's.
type ctrl+shift+a
settle 200
type ctrl+shift+c
settle 600
clipboard is "zqxvbn"
# A click on the terminal takes the keyboard back for the shell.
click (400, 300)
settle 200
type "echo k284"
type enter
settle 600
type ctrl+shift+p
settle 400
type "last command"
settle 400
type enter
# The clipboard says it after a settle: the "Copied" toast lands only
# once the write does, and under `timeout 500` (kept short for the live
# shell) an `expect` on it missed in a full run.
settle 800
clipboard is "echo k284\nk284"
