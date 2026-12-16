viewport: 1200x750
mode: Zen
-----
# Issue #304: a vault's icon and colour. The badge before the vault's
# name in Settings > Vaults opens the icon picker with the vault as its
# target, which says so (a vault has no OS to detect). The glyph itself
# is drawn, not text: the screenshot check covers the Home tab and the
# switcher; the registry write is pinned by oryxis-vault's tests.
click "Skip"
click "Continue without password"
settle
click (19, 20)
settle
click "Settings"
settle
click "Vaults"
settle
absent "Custom icon"
click (257, 156)
settle 250
expect "Custom icon"
expect "The icon and color this vault shows in the tab bar and the vault switcher. “Reset to auto” brings back the house."
click "Cancel"
settle 250
absent "Custom icon"
expect "Open existing vault…"
