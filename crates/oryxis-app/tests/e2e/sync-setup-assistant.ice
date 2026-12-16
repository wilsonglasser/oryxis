viewport: 1400x1000
mode: Zen
-----
# A vault's first visit to Settings > Sync opens the setup assistant in
# place of the page: what sync is, first device or joining, where the
# copy lives, that method's settings with the first round, and how it
# runs from then on. Next on the Connect step waits for a round that
# went through; Finish lands on the page, whose "Set up again" opens
# the assistant from its first step. Joining a place that holds nothing
# says so instead of a bare "Synced".
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
settle
# Sync is a feature toggle on the Plugins screen (same coordinates as
# sync-passphrase-reopen.ice).
click (19, 20)
settle
click "Settings"
settle
click "Features & Plugins"
settle
click (1338, 207)
# The engine keeps running from here on: each instruction waits out the
# per-instruction timeout instead of reporting done.
timeout 1500
settle
click (60, 463)
settle
expect "Set up sync for “Personal”"
expect "Step 1 of 5"
expect "How sync works"
absent "Transport"
click "Start"
settle
expect "Step 2 of 5"
expect "Does another device already sync this vault?"
click "This is the first device"
settle
expect "Where the encrypted copy lives"
expect "Easiest: sign in once per device, nothing to install."
click "Folder"
settle
click "Next"
settle
expect "Step 4 of 5"
expect "Next unlocks once Sync Now goes through."
click #sync-folder-path
type "~/.oryxis"
settle
click #sync-folder-pass
type "hunter2"
settle
click "Sync Now"
settle 800
expect "It works. Next shows how it keeps running."
click "Next"
settle
expect "You're set"
expect "Sync passwords across devices"
click "Finish"
settle
expect "Transport"
expect "Set up again"
absent "Step 5 of 5"
# Again, as a device joining a group, pointed at a folder that holds
# no snapshot (the sandbox home): the round goes through and brings
# nothing, which the assistant says rather than a bare success.
click "Set up again"
settle
expect "Step 1 of 5"
click "Start"
settle
click "Another device already syncs"
settle
expect "Pick the same method your other device uses."
click "Next"
settle
click #sync-folder-path
type ctrl+a
type "~"
settle
click "Sync Now"
settle 800
expect "That worked, but nothing came from there. Check that the account, folder or remote and the passphrase are the ones your other device uses."
click "Skip setup"
settle
expect "Transport"
screenshot sync-setup-page
