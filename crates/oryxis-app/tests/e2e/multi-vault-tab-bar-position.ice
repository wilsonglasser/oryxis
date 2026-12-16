viewport: 1200x750
mode: Zen
-----
# Two vaults with two tab bar positions: the dock and the vault switcher
# follow the vault the window shows, also when it switches BACK to a
# vault already open. The strip's renderers read a process-wide gate
# that used to be written only when a vault first loaded, so coming back
# to Personal (Left) after Work (Top) drew Left's slim top bar while the
# Home tab read Top and left the vault switcher out of it.
#
# Settings > Interface > Tab bar position = Left (the pick sits at y 437
# once scrolled, its menu opens upward with Left at y 356).
click "Skip"
click "Continue without password"
settle 250
expect "Create host"
click (1175, 64)
settle 300
click "Interface"
settle 300
scroll (0, 60) (600, 400)
settle 200
scroll pixels (0, -950) (600, 400)
settle 300
click (1068, 437)
settle 300
click (1068, 356)
settle 500
# Left: the strip is a column, the switcher rides the slim top bar.
click (133, 21)
settle 250
expect "New vault…"
click "New vault…"
settle 250
type "Work"
click "Create"
settle 300
expect "Set up Work"
click "Continue without password"
settle 500
wait 1500
settle 300
# Work keeps the factory dock (Top).
expect "Settings · Work"
# Back to Personal, already open: its Left dock and its switcher.
click (113, 21)
settle 250
click "Personal"
settle 500
expect "Settings · Personal"
click (133, 21)
settle 250
expect "New vault…"
screenshot personal-left-switcher
