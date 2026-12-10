viewport: 1200x1500
mode: Zen
-----
# A Remote Desktop host's login rows: the Remote Desktop Gateway field,
# whose login picker shows only while a gateway is set, and the
# authentication picker, whose KDC field shows only for Kerberos. Both
# come back from the saved host when the editor is opened again.
# Run by the `rdp` CI job, not the E2E shards: `pane rdp host` needs the
# test server built.
click "Skip"
click "Continue without password"
expect "Create host"
pane rdp host "Test desktop"
settle 300
click right "Test desktop"
click "Edit"
settle 300
expect "Remote Desktop Gateway"
expect "Authentication"
absent "Gateway login"
absent "Kerberos KDC"
# The gateway field (read off a screenshot of this viewport).
click (1080.00, 1213.00)
type "gw.example.com"
settle 300
expect "Gateway login"
expect "The host's login"
click "NTLM"
settle 200
click "Kerberos"
settle 300
expect "Kerberos KDC"
# The editor writes on close; reopened, both rows come back from the
# saved host: the gateway's login row (a gateway is set) and the KDC row
# (the login is Kerberos).
click (1168.00, 72.00)
settle 300
absent "Edit Host"
click right "Test desktop"
click "Edit"
settle 300
expect "Gateway login"
expect "Kerberos KDC"
# Microsoft Entra ID: the KDC field goes, the line about the browser
# sign-in takes its place.
click "Kerberos"
settle 200
click "Microsoft Entra ID"
settle 300
absent "Kerberos KDC"
expect "Signs in with Microsoft in the browser; no password is sent. The desktop must be joined to Entra ID and named here as it knows itself, not by IP address."
