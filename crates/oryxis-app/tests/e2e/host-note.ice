viewport: 1400x1600
mode: Zen
-----
# Issue #321: a host's note is written in the editor's "Note and fields"
# section, survives the save, and the host search finds the host by it.
#
# What the text box holds is invisible to text selectors, so the
# evidence is the closed section's summary (the note's first line) and
# the card, whose second line quotes the note when nothing else on the
# card answers the search.
click "Skip"
click "Continue without password"
settle
click "Continue"
settle
# The hostname field opens focused.
type "10.20.9.5"
click "My Server"
type "backup-sp"
# The section starts closed, with nothing to summarise.
click "Note and fields"
settle
click #editor-note
type "Nightly copy of GRU2"
# Enter writes a line here; it does not save the host.
type enter
type "Call Ana first"
expect "New Host"
click "Note and fields"
settle
expect "Nightly copy of GRU2"
absent "Call Ana first"
click "Save"
settle
absent "New Host"
# Another host, so the search has something to leave out; its Note
# section must not carry the previous host's text.
click "HOST"
settle
expect "New Host"
absent "Nightly copy of GRU2"
type "10.20.9.6"
click "My Server"
type "web-prod"
click "Save"
settle
expect "web-prod"
click "Search hosts or quick connect (user@host)..."
type "ana first"
settle
expect "Note: Call Ana first"
absent "web-prod"
# A search the label answers shows the card's usual line.
type ctrl+a
type "backup"
settle
expect "backup-sp"
absent "Note:"
type ctrl+a
type backspace
settle
# Reopening the host brings the note back.
click right "backup-sp"
settle
click "Edit"
settle
expect "Nightly copy of GRU2"
