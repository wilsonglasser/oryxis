viewport: 1200x800
mode: Zen
-----
# A key file dropped from the OS on the Keychain. The drop used to go to
# the SFTP and terminal routes only, which ignored it there.
click "Skip"
click "Continue without password"
settle
timeout 400
type ctrl+shift+l
wait "bash (default)"
type "ssh-keygen -q -t ed25519 -N '' -C made-here -f ~/dropped.pem; ssh-keygen -q -t ed25519 -N '' -C other -f ~/second.pem"
type enter
wait 2500
click "Personal"
settle
click "Keychain"
settle
drop hover
expect "Drop to add this key"
drop leave
absent "Drop to add this key"
drop "~/dropped.pem"
wait 600
expect "Add Key"
click "Save Key"
settle
expect "dropped.pem"
# With a saved key open, a drop is a new key, never that key's Update.
click "dropped.pem"
settle
expect "Edit Key"
drop "~/second.pem"
wait 600
absent "Edit Key"
expect "Add Key"
click "Save Key"
settle
expect "dropped.pem"
expect "second.pem"
# Two keys in one gesture: the first is loaded, and the form says so.
drop "~/dropped.pem"
drop "~/second.pem"
wait 600
expect "One key at a time: only dropped.pem was loaded."
