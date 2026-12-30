viewport: 1200x750
mode: Zen
-----
# Snippet groups inside groups (issue #348): the group field takes a path
# ("MySQL / TiDB"), the vault drills into it level by level with the path
# in the toolbar, and the terminal sidebar shows it as a tree that folds
# in place, whose groups are renamed and moved from their menu.
settle 250
click "Skip"
settle 250
click "Continue without password"
settle 250
click "Snippets"
settle
# Name, group and command fields by position: a text_input's value is not
# text-selectable.
click "SNIPPET"
settle
click (990.00, 145.00)
type "kill-session"
click (990.00, 214.00)
type "MySQL / TiDB"
click (990.00, 612.00)
type "echo kill"
click "Save"
settle 300
click "SNIPPET"
settle
click (990.00, 145.00)
type "tenants"
click (990.00, 214.00)
type "MySQL / OceanBase /"
click (990.00, 612.00)
type "echo tenants"
click "Save"
settle 300
# A slash without spaces is part of the name.
click "SNIPPET"
settle
click (990.00, 145.00)
type "open-ports"
click (990.00, 214.00)
type "TCP/IP"
click (990.00, 612.00)
type "echo ports"
click "Save"
settle 300
# The root shows the outer groups, each counting all it holds.
expect "MySQL"
expect "2 snippets"
expect "TCP/IP"
absent "TiDB"
click "MySQL"
settle 300
expect "OceanBase"
click "TiDB"
settle 300
expect "kill-session"
absent "tenants"
# The path above: one level up, then the root.
click "MySQL"
settle 300
expect "OceanBase"
absent "TCP/IP"
click "Snippets"
settle 300
expect "TCP/IP"
# The tree. Saving opened the way to each snippet.
timeout 500
type ctrl+shift+l
wait "bash (default)"
settle 400
click (1035.00, 20.00)
settle 300
click (912.00, 65.00)
settle 300
expect "kill-session"
order "MySQL" "OceanBase" "tenants" "TiDB" "kill-session" "TCP/IP" "open-ports"
click "MySQL"
settle 300
absent "OceanBase"
absent "kill-session"
expect "open-ports"
# The keyboard: the pointer rests on the list, Down rings its first row
# (MySQL), Right unfolds it, Left folds it again.
move (1035.00, 500.00)
settle 200
type down
settle 200
type right
settle 300
expect "OceanBase"
type left
settle 300
absent "OceanBase"
# A search finds what is folded, and leaves the folds as they were.
click (1172.00, 114.00)
settle 300
type "kill"
settle 300
expect "TiDB"
expect "kill-session"
absent "tenants"
click (1172.00, 114.00)
settle 300
absent "TiDB"
# Rename keeps what is inside, and what was open below it.
click right "MySQL"
settle 300
click "Rename"
settle 300
type ctrl+a
type "Databases"
type enter
settle 300
absent "MySQL"
click "Databases"
settle 300
expect "OceanBase"
expect "kill-session"
# Move a group with what it holds. The picker offers neither the group
# itself nor its own insides.
click right "TiDB"
settle 300
click "Move to group…"
settle 300
expect "Top level (no group)"
absent "Databases / TiDB"
type "TCP"
settle 300
type down
type enter
settle 300
order "Databases" "OceanBase" "tenants" "TCP/IP" "TiDB" "kill-session" "open-ports"
# Move one snippet out of every group.
click right "tenants"
settle 300
click "Move to group…"
settle 300
click "Top level (no group)"
settle 300
expect "tenants"
absent "OceanBase"
absent "Databases"
# New snippet from the group's menu opens the editor filed in it.
click right "TiDB"
settle 300
click "New Snippet"
settle 300
screenshot snippet-in-group
