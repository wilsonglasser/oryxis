viewport: 1200x800
mode: Zen
-----
# "+ Key" in the host editor opens the key form OVER the editor. It used
# to leave for the Keychain, whose side panel then closed into the
# Keychain: the host being edited was gone from the screen.
#
# The key is dropped from the OS as a file, made by the app itself: the
# keygen panel's key is pasted nowhere, so a local shell writes one.
click "Skip"
click "Continue without password"
settle
timeout 400
type ctrl+shift+l
wait "bash (default)"
type "ssh-keygen -q -t ed25519 -N '' -C made-here -f ~/Zebra.pem; cp ~/Zebra.pem ~/apple.pem; rm ~/Zebra.pem.pub; echo no > ~/notes.txt"
type enter
wait 2500
click "Personal"
settle
click "Continue"
settle
click "IP or Hostname"
type "10.9.8.7"
click (990, 210)
type "KeyHost"
scroll (0, -40) (990, 500)
settle
click "Authentication"
settle
click (1066, 418)
settle
click "Key"
settle
click "+ Key"
settle
expect "Add Key"
expect "New Host"
expect "Private Key"
expect "Certificate"
# Enter in the form is not the host editor's Save, and a click outside
# does not throw the form away.
type "typed-name"
type enter
settle
click (100, 600)
settle
expect "Add Key"
expect "New Host"
# Not a key: said in the form.
drop "~/notes.txt"
wait 600
expect "notes.txt is not an SSH key."
# Esc closes the form alone.
type escape
settle
absent "Add Key"
expect "New Host"
# Dropped on the host itself: the form opens with the key in it, named
# after the file.
drop "~/Zebra.pem"
wait 600
expect "Add Key"
click "Save Key"
settle
absent "Add Key"
expect "New Host"
drop "~/apple.pem"
wait 600
click "Save Key"
settle
# The list, in name order whatever the case.
click (960, 471)
settle
order "(none)" "apple.pem" "Zebra.pem"
click "Zebra.pem"
settle
click "Save"
settle
expect "KeyHost"
absent "New Host"
