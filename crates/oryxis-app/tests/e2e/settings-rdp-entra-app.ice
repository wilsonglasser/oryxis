viewport: 1200x750
mode: Zen
-----
# Settings > Advanced, the Microsoft Entra ID app remote desktops sign
# in as: a client id that is not a GUID is refused with the inline line,
# a GUID and a tenant domain are taken (the line goes; the save toast is
# gone before `expect` looks in a batch run). Empty fields mean Oryxis's
# own app (the field values are not visible to `expect`; the shape check
# is `entra_app_is_valid`'s unit test). The fields are
# clicked by position, read off a screenshot of this viewport: the card
# sits under the network and H.264 cards (Linux, as CI runs it).
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
expect "Create host"
click (1175, 64)
expect "Advanced"
click "Advanced"
expect "Microsoft Entra ID app for remote desktops"
click (410, 528)
settle 200
type "not-a-guid"
click "Save"
settle 200
expect "The application ID is a GUID; the tenant is a GUID or a domain."
click (410, 528)
settle 200
type ctrl+a
type "b5cc3899-961b-4874-aec2-5cfb1e138f42"
click (410, 577)
settle 200
type "contoso.onmicrosoft.com"
click "Save"
settle 200
absent "The application ID is a GUID"
