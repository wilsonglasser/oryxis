viewport: 1200x750
mode: Zen
-----
# The sz picker has its own switch (PR #286): "Ask where to save
# ZMODEM downloads" sits on Settings > SFTP's download card, between
# the SFTP one and the default download folder it receives into (issue
# #143 put every download setting on that card), and never on Settings
# > Terminal. The search index finds it under SFTP by "zmodem".
click "Skip"
click "Continue without password"
settle
click (19, 20)
settle
click "Settings"
settle
click "SFTP"
settle
expect "Ask where to save SFTP downloads"
expect "Ask where to save ZMODEM downloads"
expect "Ask for the destination on every ZMODEM download"
expect "Default download folder"
order "Ask where to save SFTP downloads" "Ask where to save ZMODEM downloads" "Default download folder"
click "Terminal Settings"
settle
absent "Ask where to save ZMODEM downloads"
absent "Default download folder"
type ctrl+f
type "zmodem"
wait 400
settle 250
expect "Ask where to save ZMODEM downloads"
