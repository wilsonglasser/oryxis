viewport: 1400x1000
mode: Zen
-----
# The transports are cards in three groups; the cloud ones (Dropbox,
# OneDrive, GitHub) come first and each opens its own card. A build without
# Oryxis's app registrations (forks, local builds, this harness build)
# says so on the card instead of offering a sign-in it cannot finish,
# and "Sync now" stays off until an account is connected. The sign-in
# itself needs the real services: the crate tests play their APIs, the
# owner's QA runs them.
expect "Welcome to Oryxis"
click "Skip"
click "Continue without password"
settle
# Sync is a feature toggle: enable it on the Plugins screen first (same
# coordinates as sync-passphrase-reopen.ice).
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
click (60, 487)
settle
# A vault's first visit to Sync opens the setup assistant: skipped here.
click "Skip setup"
settle
expect "Transport"
# Sync is said to be this vault's, by name.
expect "These settings belong to the vault “Personal”: each vault syncs on its own, with its own method, folder and passphrase."
expect "Your cloud account"
expect "Your own server"
expect "No server"
click "OneDrive"
settle
expect "Keeps the encrypted snapshot in your OneDrive, in Apps › Oryxis. Oryxis reaches only that folder, and Microsoft only ever stores ciphertext."
expect "This build has no OneDrive app registration, so it cannot sign in."
expect "Sync Now"
absent "Connect OneDrive"
click "Dropbox"
settle
expect "This build has no Dropbox app registration, so it cannot sign in."
click "GitHub"
settle
expect "Commits the encrypted snapshot to a repository you choose. Oryxis reaches only the repositories you install its GitHub app on, and GitHub only ever stores ciphertext."
expect "This build has no GitHub app registration, so it cannot sign in."
# No account, no repository row and no folder row.
absent "Repository"
absent "Other vault folders here:"
screenshot sync-cloud-github
