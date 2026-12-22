viewport: 1200x750
mode: Zen
-----
click "Skip"
click "Continue without password"
settle 250
click (1175.00, 64.00)
settle 250
type ctrl+f
type "font"
wait 400
settle 250
# The first hit is Interface > Interface Font; Enter cycles to the
# Terminal Settings hits.
expect "Interface Font"
type enter
wait 400
settle 250
expect "Terminal Font Size"
expect "Terminal Font"
type enter
wait 400
settle 250
expect "Terminal Font"
