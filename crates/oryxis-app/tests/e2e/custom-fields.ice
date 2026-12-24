viewport: 1400x1600
mode: Zen
-----
# Issue #321: the person's own host fields. Made in the Settings dialog
# (reached here from the host editor), filled in on a host, found by the
# host search, and gone from the host when the definition is deleted.
#
# What an input or a list holds is invisible to text selectors, so the
# evidence is the closed section's summary, a revealed secret, and the
# card's second line, which names the field a search matched.
click "Skip"
click "Continue without password"
settle
click "Continue"
settle
type "10.20.4.11"
click #editor-label
type "db-prod-01"
click "Note and fields"
settle
# No field yet: the picker's only entry leads to the dialog, which opens
# on a new field with its name focused.
click #editor-add-field
settle
click "Manage fields in Settings…"
settle
expect "Custom fields"
expect "New field"
type "Datacenter"
click #set-custom-field-kind
settle
click "List"
settle
click #set-custom-field-option
# Enter adds and stays in the box; the last one is taken by Create.
type "GRU2"
type enter
type "SP4"
click "Create field"
settle
expect "GRU2"
expect "SP4"
expect "Hosts using this field: 0"
# A name in use is refused, whatever its case.
click "New field"
settle
type "datacenter"
type enter
settle
expect "There is already a field with this name"
type ctrl+a
type "Panel password"
settle
absent "There is already a field with this name"
click #set-custom-field-kind
settle
click "Secret"
click "Create field"
settle
expect "Secret. Its values are stored encrypted, so the type can't change."
# Done takes a named new field with it.
click "New field"
settle
type "Rack"
click "Done"
settle
absent "Create field"
expect "Datacenter · Panel password · Rack"
# Back to the host, still being written.
click (75, 21)
settle
expect "New Host"
click #editor-add-field
settle
click "Datacenter"
settle
# The new field has the focus: Enter opens the list.
type enter
settle
click "GRU2"
settle
click #editor-add-field
settle
click "Panel password"
settle
type "s3cret-1234"
# A field left blank is not saved.
click #editor-add-field
settle
click "Rack"
settle
click "Note and fields"
settle
expect "Datacenter · Panel password · Rack"
click "Save"
settle
click "Search hosts or quick connect (user@host)..."
type "gru2"
settle
expect "db-prod-01"
expect "Datacenter: GRU2"
# A secret is never searched.
type ctrl+a
type "s3cret"
settle
absent "db-prod-01"
type ctrl+a
type backspace
settle
click right "db-prod-01"
settle
click "Edit"
settle
expect "Datacenter · Panel password"
absent "Rack"
# Deleting the definition takes the value off the host, the one open in
# the editor included.
click "Settings"
settle
click "Edit fields…"
settle
expect "Hosts using this field: 1"
click "Delete field"
settle
expect "The field and its value are removed from every host that has it: 1."
click "Delete field"
settle
absent "Datacenter"
type escape
settle
expect "Panel password · Rack"
click (75, 21)
settle
absent "Datacenter"
click "Search hosts or quick connect (user@host)..."
type "gru2"
settle
absent "db-prod-01"
