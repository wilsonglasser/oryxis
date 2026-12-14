viewport: 1200x750
mode: Zen
-----
# With the AI chat open in the sidebar, an Enter typed into the terminal
# is the shell's (issue #284): the chat input's own binding answered
# every Enter in the window, focused or not, so the key counted as
# captured and the command line never ran. A draft sits in the chat so
# the Enter would have had something to send. Text selectors cannot read
# the grid, so the shell says what ran through "Copy Last Command +
# Output", with the OSC 133 marks of terminal-focused-field-keeps-keys.ice.
settle 250
click "Skip"
settle 250
click "Continue without password"
settle 250
# Settings > Features & Plugins: the AI Assistant toggle, by position
# (the `expect` is the loud failure if a row lands above it).
click (19, 20)
settle
click "Settings"
settle
click "Features & Plugins"
settle
expect "AI Assistant"
click (1142, 124)
settle
timeout 500
type ctrl+shift+l
# The sandbox's first shell scans PATH on a thread before it opens,
# silent to `settle`: wait for its tab.
wait "bash (default)"
settle 250
click (400, 300)
settle 200
type "PS1='\\[\\e]133;D;0\\a\\e]133;A\\a\\]$ \\[\\e]133;B\\a\\]'"
type enter
settle 400
type "trap '[[ -n $__oc ]] || { __oc=1; printf \"\\e]133;C\\a\"; }' DEBUG; PROMPT_COMMAND+=('__oc=')"
type enter
settle 400
# The sidebar opens on the chat; a draft goes into its input.
type ctrl+shift+b
settle 400
expect "Ask AI about this session"
click (1025, 693)
settle 200
type "draft"
settle 200
# Back to the terminal: the chat input loses the focus, the Enter is the
# shell's.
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
# once the write does.
settle 800
clipboard is "echo k284\nk284"
