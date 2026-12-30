# Feature tour

The complete inventory of what Oryxis does today. For the short version,
see the [Highlights](../README.md#highlights) in the README; for what's
coming next, see the [Roadmap](../README.md#roadmap).

## SSH & connectivity

- **Auto-authentication.** Sends the `none` request first, as OpenSSH
  does, then tries key, agent, password, and keyboard-interactive in order. A "Password prompt" method asks at every
  connection and never writes anything to the vault.
- **Multi-factor servers.** RFC 4252 partial success is a first-class
  step: sshd `AuthenticationMethods` chains and Bitvise-style compound
  auth (password + TOTP, key + password, chained one-time codes)
  continue through every remaining factor instead of dying on the
  first. A stored TOTP secret answers the verification-code round
  silently; without one, the prompt surfaces the way OpenSSH would.
- **Security keys, natively.** A YubiKey or any FIDO2 token signs in
  with no `ssh-agent` in between: import the `id_ed25519_sk` or
  `id_ecdsa_sk` file `ssh-keygen` produced (or point the host at it in
  `~/.ssh`) and Oryxis asks the token itself: a touch prompt in a
  terminal tab, the PIN when the token asks for one (SFTP tabs and the
  SFTP backup take the touch only). The **Security Key** auth method
  offers that token and nothing else. Windows signs through Windows
  Hello, so no administrator rights are needed (and NFC or Bluetooth
  tokens work through the same dialog); Linux talks to USB tokens over
  `hidraw`, which needs the FIDO udev rules for a non-root user (systemd
  244 and later tag tokens for the seated user, older systems need
  libfido2's `70-u2f.rules`); macOS through IOKit.
  Background
  connections (the MCP server, boot-time forwards, the monitor) never
  raise a touch prompt nobody asked for.
- **Full SSH pipeline.** Direct, SOCKS4/5, HTTP CONNECT, ProxyCommand,
  multi-hop jump host chaining, and port forwarding via
  [russh](https://github.com/warp-tech/russh).
- **Connection reuse.** A second tab to a connected host opens a channel
  on the live connection instead of dialing, authenticating and second-
  factoring again (per hop, on a jump chain). The connection closes with
  its last tab, and a pooled link that turns out to be dead just dials
  fresh. On by default, Settings > Connection has the switch.
- **Wake-on-LAN.** Store a MAC address on a host and wake the machine
  from its card menu with a magic-packet broadcast, before SSH can
  reach it.
- **Standalone port forwarding.** Local (`-L`), Remote (`-R`) and Dynamic
  SOCKS (`-D`, serving SOCKS5, 4 and 4A clients) forwards live as their
  own entities with per-row on/off
  toggles, auto-start at boot, and no terminal required. Every forward
  to the same host shares one SSH connection (one transport, one auth),
  a dropped forward climbs back with the same backoff a host does, and
  the host's card says which forwards target it.
- **Authenticated proxies.** SOCKS5 and HTTP CONNECT Basic auth, with proxy
  passwords in their own encrypted column.
- **Proxy + jump host stacking.** A jump host behind a proxy dials through
  it on the first hop.
- **Reusable Proxy Identities.** Save SOCKS5 / HTTP / SOCKS4 configs once
  and link them from any host.
- **SSH agent forwarding.** Per-host opt-in; bridges the local ssh-agent
  socket through the channel.
- **X11 forwarding.** Per-host opt-in (and imported from `ForwardX11` in
  `~/.ssh/config`) so remote GUI apps draw on your local display. The
  remote never learns your real cookie: a fake `MIT-MAGIC-COOKIE-1` is
  minted per session, verified in constant time on every X11 channel and
  swapped for the real one before any byte reaches the X server.
  Resolves `$DISPLAY` across Linux/BSD unix sockets, XQuartz launchd
  paths on macOS, and the TCP endpoint VcXsrv / Xming serve on Windows,
  including displays that run with access control off.
- **Bastion login scripts.** Some jump boxes authenticate INSIDE the
  terminal after SSH is already up: JumpServer / KoKo and friends drop
  you in a menu that asks for an asset, a user and a password. A login
  script is a reusable expect/send sequence (wait for a prompt, send an
  answer) attached to a host, with the answers that are secrets read
  from the vault at send time rather than stored in the script. Ships
  with a JumpServer preset and a generic interactive-bastion one, both
  editable; `{placeholders}` let one script serve many hosts, each with
  its own asset and target user. The run is bounded on every side: steps
  fire strictly in order, each has its own deadline, the whole run
  expires, any keystroke of yours aborts it, and the host's startup
  command is held back until the script actually lands you on the asset.
  Managed in Settings > Connection, created inline from the host editor.
- **Import from the client you already use.** One "Import" entry reads
  `~/.ssh/config` (with `ProxyCommand` and `ProxyJump` resolved
  automatically), PuTTY and KiTTY registry exports, WinSCP sites,
  mRemoteNG's `confCons.xml`, MobaXterm bookmarks, Xshell / SecureCRT /
  FinalShell session folders, and any CSV of hosts (a Termius export
  included). The format is detected from the file's content, not its
  name, and a registry export holding two clients' sessions imports as
  one batch. Every host lands in a tick-per-host preview,
  deduplicated against what you already have. Passwords come along
  where the source's own scheme allows it (WinSCP, mRemoteNG, a CSV
  password column) and go straight into the encrypted vault; clients
  that encrypt with a per-install key import the host and say so in
  its notes rather than guessing.
- **Maintain the host list from a spreadsheet.** "Export hosts" writes
  a CSV with each host's id, folder path, identity and key (never a
  password). Edit it and import it back (Settings > Security & Privacy,
  or Import on the Hosts screen): a row with an id updates
  that host, a row without one adds a host, and a row whose `action`
  column says `remove` removes the host it names. Folders that don't
  exist yet are created, and the preview says, row by row, what will
  be added, changed (and which columns) or removed before anything is
  saved; removals ask once more.
- **PuTTY-grade details.** TCP_NODELAY on every socket, per-host IPv4/IPv6
  preference honored on direct dials, proxy dials and jump chains, and the
  SSH pre-authentication banner shown instead of silently dropped.
- **RSA SHA-2 support** (`rsa-sha2-512/256` with SHA-1 fallback),
  step-by-step connection progress, TOFU host key verification, and
  integration tests against real OpenSSH containers.
- **Wake-on-LAN.** Store a MAC address on any host (any common notation)
  and wake the machine from the host card's menu with a magic-packet
  broadcast, before SSH, RDP or anything else can reach it.

## mosh

- **A session that survives the network.** Switch mosh on for a host and
  the shell rides out sleep, a change of Wi-Fi and a change of address.
  Native Rust client speaking the stock `mosh-server`'s protocol, so
  nothing extra is installed on your machine; the host needs `mosh` and
  a reachable UDP port.
- **An option on the SSH host, not a separate protocol.** `mosh-server`
  does not exist until an SSH session starts it, and the port and key it
  answers with come back over that same channel, so a mosh host reuses
  the username, key, jump chain, proxy and host-key policy the SSH side
  already resolves. Four fields under Credentials: the toggle, the
  server path, a UDP port range for hosts behind a restrictive firewall,
  and a command that replaces the login shell. They are kept when the
  toggle goes off.
- **The link says how long it has been out of touch.** "Connected"
  cannot express a session that is alive while its network is not, so
  two clocks report it: no contact when nothing is arriving, no reply
  when things arrive but nothing sent is acknowledged, which is what a
  one-way path looks like. Amber on the tab strip and in the connection
  segment, with the direction and duration in the latency slot.
- **Files open in a tab of their own.** A roaming session holds no SSH
  connection to multiplex SFTP on, so the request becomes a standalone
  SFTP tab against the same host, with its own visible lifetime.
- Not supported through a jump chain: SSH reaches the final host from
  the last hop, so the server binds an address facing the bastion, and
  UDP does not travel down an SSH tunnel. Upstream mosh has the same
  limitation.
- **The login banner (MOTD) usually does not appear, and that is the
  server's rule rather than ours.** Ubuntu prints it twice over, from
  two places with different rules. `pam_motd` runs in sshd's own PAM
  stack and fires on EVERY SSH login, which is why the banner is always
  there on an SSH tab. mosh's shell is started by `mosh-server`, not by
  sshd, so that path never runs for it; the only one left is
  `/etc/profile.d/update-motd.sh`, which a login shell runs and which
  stamps `~/.motd_shown` and then stays quiet for the REST OF THE DAY.
  So the first mosh session of the day shows a banner and the rest show
  none. Deleting that stamp brings it back once. Upstream mosh behaves
  identically, for the same reason.

## Telnet, serial & ZMODEM

- **Per-host protocol selector.** One picker per host: SSH, Telnet, raw
  TCP, serial, a local shell or a remote desktop. The editor swaps to a
  reduced form per protocol, hiding the rows that protocol cannot use
  rather than showing them and ignoring them.
- **Raw TCP lines.** A bare socket for console servers and appliances
  that speak no protocol at all. It opens in silence, with no client
  greeting: a console server forwards what it receives down the serial
  line, and an unasked-for option burst lands on the attached device as
  garbage.
- **Telnet over TLS.** A toggle on the Telnet form rather than a
  protocol of its own, since there is no in-band upgrade to negotiate.
  Certificate verification is on by default against the webpki roots,
  with a per-host escape for appliances carrying self-signed
  certificates.
- **Native Telnet engine.** RFC 854/855 option negotiation with the
  loop-proof RFC 1143 state machine, NAWS window sizing, terminal-type,
  charset transcoding, and prompt-driven credential autofill. The editor
  carries an honest note that the protocol is cleartext by design.
- **Serial consoles.** Local COM / `/dev/tty*` lines with configurable
  baud, framing, flow control, line endings and local echo.
- **ZMODEM transfers.** Run `sz` / `rz` on the remote and Oryxis
  auto-detects the transfer, takes over the byte stream and moves the file
  with a progress strip beside the terminal (the foot of the sidebar or the
  status bar), never over it. Works over SSH, Telnet and serial alike; a
  disconnect mid-transfer resumes the terminal cleanly.

## Quick connect

- **`user@host`, no ceremony.** Type it into the new-tab picker (Ctrl+K),
  the toolbar search or the tab jump and connect without saving a host.
- **Auth switch on failure.** If the first attempt fails, the prompt offers
  every saved identity and key and reconnects in place.
- **Edit mid-connect.** "Edit host" is available in every connection state,
  editing the temporary host without writing to the vault.
- Quick connections behave like real tabs (splits, SFTP, port forwards);
  typed credentials are swept on vault lock.
- **From your shell.** `oryxis user@host[:port]` connects, landing a tab
  in the window you already have open when one is running. `--title
  "root@db"` (or `-t`) names that tab, for a bastion that opens Oryxis
  and would otherwise leave every tab with its own address. The name
  stays whatever title the shell sets, and is never saved on a host.
- **From a link.** Oryxis registers as the `ssh://` handler, and a
  clicked link opens the ad-hoc host editor with the target filled in.
  It deliberately stops there rather than dialing: a web page chooses
  that payload, so the connection stays your click. (macOS is the
  exception for now, along with `oryxis://`: LaunchServices delivers
  URLs as Apple Events rather than arguments.)

## Remote desktop (RDP / VNC)

- **The desktop in a tab.** An RDP or VNC host opens in a tab of its own,
  through embedded clients: it splits, moves between windows and follows
  the pane's size like any other tab. Settings > Connection picks this
  computer's default client (built in, or the system client — mstsc on
  Windows); each host follows that default or overrides it, and an open
  desktop keeps the system client one menu item away.
- **RDP.** TLS with NLA (NTLM or Kerberos) or a Microsoft Entra ID
  sign-in, a Remote Desktop Gateway, the clipboard, sound, a shared folder,
  H.264, and a session that reconnects by itself.
- **VNC.** VeNCrypt with a checked certificate, VNC Authentication, Apple
  Remote Desktop's login, TightVNC's security type; Tight (with JPEG),
  ZRLE, Hextile and the other common encodings; keys as your layout types
  them; the clipboard in UTF-8.
- **Through an SSH tunnel.** The card can reach the machine directly or
  through an SSH host you pick as a gateway, with no local port opened.
- Opt-in and hidden until enabled in Settings.

## Terminal

- **Embedded emulator.**
  [alacritty_terminal](https://github.com/alacritty/alacritty) with
  256-color, truecolor, mouse selection, scrollback.
- **The mouse in full-screen apps.** An app that asks for the mouse
  (vim with `mouse=a`, tmux `mouse on`, htop, mc) gets clicks and the
  wheel, tilt included; one that does not (less, man) gets the wheel as
  arrow keys, xterm's alternate scroll, in the cursor-key form the app
  selected and off when it sends `?1007l`. Shift keeps a gesture local.
  The per-host "Report mouse to remote" switch keeps all of it local:
  clicks select and paste here, and the wheel scrolls the scrollback
  and sends nothing to a full-screen app, arrow keys included. A change
  reaches the host's open sessions at once.
- **Split panes.** Split a tab into a tmux/iTerm-style grid; each pane is
  its own session (saved host or local shell), with keyboard / paste /
  snippets / AI targeting the focused pane. Drag a pane by its header to
  rearrange the grid, drop it on another tab's chip to move it there, or
  break it out into a tab of its own (pane menu, tab menu, header button
  or Ctrl+Alt+P); the session travels with it, scrollback and recording
  included. Optional per-pane title bars (Settings > Terminal > Split
  panes) name each pane, show its state and carry restart / close.
- **A pane ends on its own terms.** When one pane's session ends (a
  remote disconnect, a local shell that exited), the pane keeps what it
  was showing and offers to restart in place or close, without touching
  its siblings; Settings > Terminal picks whether that happens by hand
  or automatically.
- **Closing asks first (opt-in).** A tab, the window or the tray's Quit
  with a live session behind it asks before ending it; off by default,
  like most SSH clients. A downloaded update waits the same way before
  it restarts, and the download is kept if you say later.
- **Session groups.** Save a split arrangement (panes + split tree +
  per-pane startup scripts) as a reusable, credential-free entity.
- **Smart tabs.** A command that ran past a threshold and finished while
  you were looking elsewhere earns an attention dot (green success, red
  nonzero exit) plus a notification with the command and duration. Hosts
  without shell integration get a quiet-period heuristic.
- **Per-host command history.** Captured via shell-integration marks
  (OSC 133) with a raw-input fallback, encrypted at rest, redacted before
  storage, surfaced in a sidebar History tab: most-frequent shortlist,
  recent list, search, re-run, paste-without-execute, delete. While you
  type at the prompt, the commands run before on that host that start
  with (or contain) the text appear under the line; Enter completes it,
  Shift+Enter runs it. Local-only by design (never synced, never
  exported); optional plain-text export and per-host live-append log. Inside tmux the screen belongs to tmux, so
  capture needs the shell's own report: see the
  [tmux guide](TMUX.md).
- **Session recording.** The encrypted session logs capture timing and
  terminal resizes; any session exports as an asciicast v3 `.cast` file
  with your terminal theme embedded, or as a plain-text transcript.
  Output-only by design, so keystrokes never leak into a recording.
- **A recording can mirror itself into a plain text file** while the
  session runs (Settings > Security), for tailing from another window or
  handing to someone without the vault. Same bytes the vault stores,
  redaction included; the file itself is not encrypted, and Privacy Mode
  masking is render-only, so it carries what the host printed.
- **Search inside recordings.** The History screen searches the session
  content itself, not just titles, decrypting on demand with a bounded
  scan, and can filter to the hosts a given command ever ran on.
- **Pinned & reorderable tabs.** Pin tabs (restored on next launch, lazy
  reconnect), drag to reorder, rename, Ctrl+Tab switching by recent use or
  in the strip's order (Settings > Interface), and an optional bottom tab
  bar.
- **A dropped session tells you, and comes back.** A bar under the
  terminal says the connection was lost, counts down to the next try and
  offers Reconnect (Enter), Stop trying or Close (Ctrl+D); what was on
  screen stays above it. The first try comes after 5 seconds, the next
  every 30, up to the limit in Settings > Connection, and they start over
  when the computer wakes up. Logging out never reconnects by itself.
  With several sessions down, one button brings them all back.
- **Last session's tabs come back (opt-in).** Settings > Interface can
  bring every tab that was open back as a dormant chip at launch, the
  way a pin does; nothing dials until you select it.
- **Recent hosts, one click away.** The `+` popover and the tab strip's
  right-click menu list the hosts you connected to last; the same list
  feeds the tray submenu and the Windows JumpList.
- **Copy Screen.** The terminal's context menu (or the tab menu, under
  the other right-click schemes) copies the screen exactly as drawn.
- **Copy Last Command + Output.** On a shell that marks its commands
  (OSC 133), the last command line and everything it printed, whole and
  without the next prompt, from the command palette or a key of your
  choice in Settings > Shortcuts.
- **Save Output As.** The same menus take the pane's whole buffer,
  scrollback included, to the clipboard or to a text file, the way
  Terminal.app's Export Text and Konsole's Save Output do; the text is
  read at the click, so a session that keeps printing doesn't change
  what you saved.
- **Syntax highlighting.** IPs, URLs, and file paths auto-detected and
  colored.
- **Clickable links, including the ones that log in.** Ctrl+click follows
  a URL, whether the program marked it up (OSC 8) or just printed it, and
  a link long enough to soft-wrap is followed across the rows it wraps
  onto instead of stopping at the margin. A link from a REMOTE pane asks
  first, showing the target itself and the host that printed it, because
  an OSC 8 label can say anything about where it points.
- **Loopback callbacks are tunnelled.** A CLI login on the remote host
  (`aws sso login`, `gcloud auth login`, anything doing OAuth) listens on
  its OWN `127.0.0.1:<port>` and prints an authorize URL that redirects
  back there. Opening that link locally would send the browser to this
  machine's port instead, and the login would die at its last step. Oryxis
  binds the same port here and forwards it down the pane's existing SSH
  connection first, so the redirect completes; the tunnel closes itself
  once the callback lands (or if none ever does). Both behaviours are
  toggles in Settings > Terminal, on by default, and a link that would
  open a port on your machine is confirmed either way, since the forward
  is described nowhere else.
- **31 terminal palettes plus custom schemes.** Picker with inline swatch
  previews, global or per-host; build your own, clone a built-in as a
  starting point, or import iTerm / Windows Terminal / base16 from a
  pasted blob or a file. Terminal and UI themes both export back out, so
  a scheme moves between machines without the vault.
- **Bundled Nerd Fonts.** SauceCodePro plus a Symbols Nerd Font fallback so
  Powerline and icon glyphs always render.
- **East Asian ambiguous width.** Box drawing, arrows, circled digits and
  Greek letters are one cell wide in Western environments and two in
  legacy CJK ones, which is why vim borders step and htop bars break on a
  zh / ja / ko remote. `Host editor → Terminal → Ambiguous width` picks
  per host: Auto (a legacy CJK encoding on the host means wide),
  Narrow or Wide. The same pick sits in the terminal sidebar's Host
  config tab, where it applies to new output without reconnecting. Width
  is a two-party contract: this only lets Oryxis match what the remote's
  `wcwidth` already does, so pair it with a CJK locale on the server or
  `set ambiwidth=double` in vim.
- **Right-to-left text.** Arabic, Hebrew and Persian are shown in their
  reading order and Arabic letters join, following the terminal-wg BiDi
  recommendation's implicit mode: the Unicode Bidirectional Algorithm
  runs over each paragraph (rows joined by soft wraps) with a
  left-to-right base direction, and each right-to-left run is shaped as
  one string and fitted to its cells, so the columns around it stay put.
  It is display only: copy, search, selection and what the program
  receives stay in the order the text arrived, and a click goes to the
  cell drawn under the pointer (inside a run of Arabic the letters are
  fitted to the run as a whole, so one can sit a fraction of a cell off
  its own). `Settings → Terminal → Right-to-left
  text` (on by default) turns it off for a program that reorders the
  text itself, such as Emacs. Under it, `Detect paragraph direction`
  (off by default) gives each paragraph the direction of its first
  letter, so a line that starts in Persian is drawn right to left from
  the right edge; full-screen programs always stay left to right. The
  BiDi escape sequences (BDSM, SCP) are not interpreted yet.
- **Paste done right.** X11-style middle-click paste, configurable
  right-click (paste / context menu / xterm-style extend selection), CRLF
  normalization, and a paste guard (see Security below).
- **International keyboards done right.** AltGr-composed characters (the
  bepo `_`, the German `@`, `{`, `[`) reach the shell as text on every
  platform instead of being eaten as control chords, and Ctrl+Space sends
  NUL. Ctrl+Shift with a cursor, editing or function key sends the xterm
  modified sequence (`ESC[1;6D` for Ctrl+Shift+Left) like a real terminal,
  so modifier-aware TUIs see the combo. On macOS the Option key composes
  characters like every native terminal, with a per-host "Option as Meta"
  override (off / left / right / both) for readline and emacs users.
  Alt+Backspace (Option+Delete on macOS) sends `ESC DEL`, the shell's
  delete-previous-word, and Alt+Enter, Alt+Tab, Alt+Escape and Alt+Space
  send ESC before the key as xterm does (on macOS, when Option is Meta).
  On macOS Option+Left / Option+Right move the shell's cursor by word
  (`ESC b` / `ESC f`, as Terminal.app does); a Settings > Terminal switch
  gives them back the xterm form for programs that read it.
- **System mono font enumeration**, configurable font size (10-24px,
  `Ctrl + = / - / 0`), bold-to-bright colors, scrollback reset on keypress
  (on by default: typing jumps back to the live edge, so a scrolled-up
  viewport never hides what you type) and/or on output, and an opt-in
  performance HUD (frame time vs budget, RTT and jitter on the SSH
  connection).
- **Downloadable font pack.** A curated catalog of popular Nerd Font
  builds sits in the font picker next to the system fonts: JetBrains
  Mono, CaskaydiaCove (Cascadia Code), Fira Code, Hack, MesloLGS (the
  powerlevel10k standard), Roboto Mono, Ubuntu Mono and Iosevka. Each
  downloads individually on first selection (2-3 MB, Iosevka 13 MB),
  SHA-256 pinned, cached locally, applied without a restart, and
  mirror-aware like the CJK fonts; nothing is bundled into the
  installers and the default SauceCodePro Nerd Font stays built in.

## Host monitoring

- **Agentless vitals.** A sidebar Monitor tab reads CPU, memory, swap,
  disk and network off the SSH connection you already have, on an exec
  channel multiplexed onto the live session. Nothing is installed on the
  server; Linux `/proc` is the primary source with BSD and macOS probe
  fallbacks.
- **Multi-host dashboard.** A Monitoring pill next to Hosts (visible
  once the feature toggle is on) shows live vitals cards for every
  opted-in host at once, FinalShell-style: hosts with an open tab are
  read over that session, the rest get a headless probe-only
  connection dialed with the stored credentials (strict host key,
  TOTP autofill) and pooled with an idle TTL. Cards carry CPU /
  memory gauges plus net, disk and GPU at a glance; clicking one
  opens a detail panel with the exact presentation of the per-session
  Monitor sidebar (sparkline, swap, load, GPUs, collapsible disk and
  listening-port sections) plus explicit open-terminal and retry
  actions. Search and the host-tag filter narrow the fleet, a toggle
  switches between the card grid and a table sortable by any column,
  and polling only runs while the view is visible.
- **GPU gauges.** Utilization, VRAM and temperature per device, from
  `nvidia-smi` where it exists and the amdgpu sysfs counters otherwise.
  The section renders only when the host answers, so machines without a
  GPU show nothing rather than an empty panel.
- **Opt-in, twice over.** The whole feature hides behind a Features &
  Plugins toggle, and then per host, so no connection starts probing
  behind your back. "Enable for all hosts" flips it wholesale, and the
  probe interval is configurable.
- **Listening ports with click-to-forward.** The panel lists what the
  host is listening on and turns any row into a local port forward in
  one click, honoring the listener's own bind address.
- **Kill the process on a port.** Right-click a port row for a graceful
  stop or a forced kill, behind a confirmation naming the port, process,
  PID and signal. The signal goes out on an exec channel, never into
  your shell, and Oryxis re-asks the host who owns the port first, so a
  service that restarted while the dialog was open is reported instead
  of signalled by mistake. Sockets whose PID the login user cannot see
  (the usual case for root-owned services) escalate through sudo, using
  the host's stored password only if sudo actually asks for one.
- **Threshold alerts** when a gauge crosses a line you set, a collapsible
  disk list for hosts with many mounts, and an optional status-bar
  segment that keeps the headline numbers visible with the panel closed.
- **Untrusted by construction.** Every number crossing the wire comes
  from a machine you may not control, so all probe arithmetic saturates
  rather than wrapping, and truncated or forged payloads degrade to
  "unknown" instead of nonsense.

## Network tools

Off by default, and while it is off the whole thing is invisible: no
menu entry, no tab, no way in (Settings > Features > Network tools
panel turns it on, next to the other optional ones). Switching it back off closes the tab with it.

- **Its own tab, not a sidebar.** The panel opens from the burger menu
  as a full surface next to Settings, so a lookup you are waiting on
  does not cost you the terminal you were reading.
- **DNS.** A, AAAA, CNAME, MX, NS, TXT, SOA and SPF from this machine's
  own resolvers, each record with its TTL. An address target is looked
  up in reverse (PTR) instead, and a domain publishing two SPF records
  is called out as the error receivers treat it as.
- **Ping and traceroute.** Four echo requests and a hop-by-hop path,
  spoken natively where the OS allows it without privileges (a datagram
  ICMP socket on Linux, `IcmpSendEcho2` on Windows), so neither needs
  `ping` or `traceroute` to be installed: a stock WSL image has no
  traceroute at all. Where there is no unprivileged path (macOS, the
  BSDs, or a kernel with `ping_group_range` closed) it falls back to the
  system binary and shows its raw output next to the summary, and a
  missing binary says which package carries it rather than failing
  silently.
- **Port test.** Up to 64 ports per run (`22, 80, 443` or `8000-8010`),
  connected in parallel, reporting open, refused or filtered as three
  different answers: a service that is down and a firewall that swallows
  the packet are not the same finding.
- **HTTP and TLS.** The redirect chain hop by hop (the `http -> https ->
  www` step that is usually what broke), the response with its headers,
  and for https the certificate: subject, issuer, validity, days to
  expiry, the names it covers, and whether the chain your own machine
  trusts it. A certificate that is expired or self-signed is SHOWN
  rather than refused, which is the point of looking.
- **WHOIS.** Follows the referral chain (IANA to the registry to the
  registrar), so a `.com` answers with the registrar record instead of
  the near-empty thin one, and keeps the registry's own text behind the
  copy action.
- **Blocklists.** Eight public DNSBL zones asked at once for an
  address, with the listing reason where the zone publishes one.
  Verdicts are best-effort by construction: the public mirrors
  rate-limit, so a zone that does not answer is reported as silent
  rather than counted as clean.

## tmux session manager

- **The host's tmux sessions in the sidebar.** A tmux tab lists what is
  running on the focused pane's host, with the window count and which
  sessions already have a client attached. The listing runs `tmux` itself
  on an exec channel multiplexed onto the live session, so nothing is
  installed on the server, no rc file is written and nothing is injected
  into your shell.
- **Create, attach, kill.** New sessions are created detached, so they
  never fight the pane you are in; attaching types the command you would
  have typed into that pane, on your click; killing asks first and names
  the session, because it stops everything running inside it.
- **Reads what the host says.** A host without tmux says so rather than
  offering buttons that could only fail, a tmux with no server running is
  the empty state that invites a first session, and a failed command
  surfaces the host's own wording instead of a generic error.
- **Session names are untrusted text.** Every name comes off the remote
  host, so it is quoted at each boundary, whether it is heading for an
  exec channel or for your shell, and a name carrying a line break is
  refused rather than quoted.
- **Off by default,** behind a Features & Plugins toggle like host
  monitoring, and it never polls: the list is read when the tab opens,
  after your own actions, and when you ask.

## SFTP & files

- **Dual-pane layout.** Local and remote side by side, with sortable
  columns.
- **Interactive console.** A surface that speaks `sftp(1)`: `get`, `put`,
  `mget`, `mput`, `reget`, `reput`, `ls` (`-l` with owner names,
  `-n` for the numbers), `cd`, `lcd`, `lls`, `lpwd`, `mkdir`, `lmkdir`,
  `rm`, `rmdir`, `rename`, `copy`, `ln`, `symlink`, `chmod`, `chown`,
  `chgrp`, `df`, `lumask`, `progress`, `version` and `help`, with the
  `-a` / `-f` / `-p` / `-r` flags, globs, Tab completion on remote and
  local paths (a Tab that cannot extend the word lists what is there), a
  command history and byte-level progress inline. Opened from the host
  card, the tab menu or Ctrl+Shift+S (Cmd+Shift+S on macOS), and offered
  only on SSH hosts that are not carrying mosh, since it dials the same
  way a shell does and mosh closes the session it is handed. Asked for on
  a live session it lands as a PANE of that tab, stacked under the shell,
  beside it or zoomed over it (Settings > SFTP), and the tab's mode chip,
  the status bar and Ctrl+Shift+S all switch between terminal, console
  and files. Asked for from a host card, where there is no tab to place
  it in, it still opens one of its own. It emits
  OSC 133 marks around its own prompt, which it can place exactly rather
  than guess, so the tab's activity indicator knows when a transfer is
  running and whether it failed. Its commands stay out of the per-host
  command history, which exists to be re-inserted into a shell.
- **Open / Edit, in the background.** Hands a remote file to your OS
  default application, the editor you configured, or the OS "open with"
  picker, chosen right where you open it, then watches the local copy
  while you keep browsing: nothing blocks, and each save you make asks
  whether to send the file back (yes, yes to all, autosave, skip, or
  stop editing). Reopening a file that is still being edited offers the
  local copy instead of silently re-downloading over it. A path-history
  dropdown jumps back to directories you have already visited.
- **Downloads that ask first.** A download about to overwrite says so
  before a byte moves, and you pick where it lands instead of hunting
  for a default folder afterwards.
- **Per-host start folder.** A host can remember where its SFTP mounts
  open, set from the host editor or from any remote folder's context
  menu. A path that stops resolving falls back to the login directory
  instead of failing the mount.
- **Files in every SSH tab.** A sidebar Files tab browses over the tab's
  existing connection and follows your shell's working directory as you
  `cd` (shell-integration cwd reporting with a window-title fallback;
  manual navigation unpins, one click follows again). The title fallback
  is a heuristic, so exact following on any prompt takes a one-time
  snippet in your rc: see the [cwd guide](CWD.md). Rows click-select
  and double-click to enter, matching the SFTP panes, with Ctrl/Cmd-click
  and Shift-range multi-select and Copy N paths / Download N items /
  Delete N items on the selection; the recent-folder
  history is remembered per host across sessions (encrypted like the
  rest of the trail), and the mouse thumb buttons walk it back and
  forward on any visible file surface.
- **Hybrid Files mode.** "Open SFTP session" flips the whole tab into the
  dual-pane manager at the directory you were in, while the PTY keeps
  running underneath; a chip on the tab (or Ctrl+Shift+F) flips back, and
  the surface can detach into its own tab.
- **Drag-and-drop uploads.** Drop files from any OS file manager onto the
  remote pane; drag rows between panes to upload or download.
- **Drops into a container.** A host whose shell runs inside a container
  can carry dropped files over ZMODEM (`rz`) instead of SFTP, per host,
  so the upload lands in the container's own working directory rather
  than on the host filesystem SFTP reaches.
- **Multi-select.** Ctrl/Cmd-click and Shift-range; batch Delete /
  Download / Duplicate / Upload.
- **Properties dialog.** Per-row chmod grid, size, mtime, owner.
- **Server-to-server copy.** Transfer files directly between two remote
  hosts, streamed host-to-host with no local round-trip and a live
  byte-level progress bar.
- **Overwrite handling**, configurable parallelism (1-8 channels),
  recursive delete over exec, and tunable timeouts.

## AI chat assistant

- **Integrated AI sidebar.** Collapsible chat panel per terminal session;
  replies route to the tab that asked.
- **Streaming responses.** Tokens land as the model emits them; markdown
  re-renders progressively.
- **Runs commands for you.** The assistant drives the focused pane through
  an `execute_command` tool and reads the output back, instead of printing
  commands to copy.
- **Plan / Ask / Auto modes** with a floating Stop control.
- **Three-layer auto-exec safety.** A deterministic floor force-prompts
  catastrophic commands, an independent fail-safe LLM judge vets the rest,
  and "Always" on a command allows that exact command, nothing that merely
  starts like it.
- **Multiple providers.** Anthropic, OpenAI, Google Gemini, or any
  OpenAI-compatible endpoint; bring your own key, stored encrypted.
- **Privacy-aware.** Passwords, tokens and private keys are masked before
  terminal context reaches the model; Privacy Mode masks host names,
  addresses and users too. Terminal context, smart output capture, and a
  custom system prompt option.
- **Saving is a choice.** Conversations persist (encrypted, in the
  vault) only when you opt in; a retried answer replaces the one it
  corrects instead of stacking a duplicate.

## MCP server

- **AI integration.** Expose your SSH hosts to AI assistants via the
  [Model Context Protocol](https://modelcontextprotocol.io/).
- **11 tools.** `list_vaults`, `list_hosts`, `get_host`, `ssh_execute`,
  `sftp_upload`, `sftp_download`, `list_groups`, `list_keys`,
  `accept_host_key`, `create_host`, `update_host`.
- **Writes are opt-in.** With "Allow the MCP server to add and edit hosts"
  on (Settings > MCP Server, off by default), an assistant can create SSH
  hosts and change their fields. Folders are resolved, never created;
  keys, identities and bastions are named by label or id; the password is
  the one secret accepted and it only goes in; proxies stay the app's.
  A stored password never follows a host to a new address, and an
  identity with a password is attached only where an MCP host already
  uses it. The running app picks the change up at once.
- **File transfers are opt-in.** With "Allow the MCP server to send files
  to hosts" on (Settings > MCP Server, off by default), `sftp_upload` sends
  a file of any size from the computer the server runs on to a host. It
  lands under a scratch name renamed into place at the end, so a cancel or
  a dropped link leaves the destination untouched; a file already there is
  replaced only when the call asks and keeps its permissions. A client in
  WSL can name its own Linux paths. Long uploads report their progress.
- **Downloads have their own switch.** With "Allow the MCP server to save
  files from hosts" on (Settings > MCP Server, off by default, separate from
  uploads because it writes this computer's disk), `sftp_download` saves
  one file from a host here. It arrives under a scratch name renamed into
  place at the end; a file already here is replaced only when the call
  asks, and nothing is created but the file itself.
- **Host keys stay pinned, and the agent is told.** A dial to a host whose
  key the vault has not pinned fails with the key type and fingerprint;
  `accept_host_key` pins exactly that key once the user has checked it. A
  key that changed against the pin, or a key of another type than the
  pinned one, is never accepted over MCP.
- **Per-host control.** Toggle MCP exposure per connection.
- **One login per host.** Calls to the same host share one authenticated
  connection, closed after five idle minutes; requests run concurrently, a
  cancelled call stops where it stands, and every request and dial is
  logged to stderr for the client's own log.
- **Disabled by default.** Enable in Settings > Security.
- **Several vaults.** The server serves every vault it can open: one
  without a master password, or one whose password comes in
  `ORYXIS_VAULT_PASSWORD_<SLUG>` (and its token in
  `ORYXIS_MCP_TOKEN_<SLUG>`, the slug upper-cased with `-` as `_`). The
  first vault keeps the plain `ORYXIS_VAULT_PASSWORD` and
  `ORYXIS_MCP_TOKEN`. `oryxis-mcp --vault <slug>` serves just one. Each
  vault's own MCP switch is read per call, every answer names its
  `vault`, every tool takes an optional `vault` parameter, and
  `list_vaults` lists them. The setup panel writes each vault's variables
  into the same `oryxis` entry, keeping the other vaults' variables.
- **Distributed as a plugin.** Downloaded on demand, with a stable launcher
  path for external clients.
- **One-click setup for your AI client.** Settings > MCP Server detects
  which clients are installed (Claude Code, Claude Desktop, Codex, Cursor,
  Gemini CLI, GitHub Copilot, Windsurf) and writes the `oryxis` entry into
  the client's own config, in its own shape (JSON `mcpServers`, or Codex's
  TOML), merged into whatever is already there. On Windows the same panel
  targets a client running inside WSL.

Setup by hand, for Claude Code (`~/.claude.json`):

```json
{
  "mcpServers": {
    "oryxis": {
      "command": "oryxis-mcp",
      "env": {
        "ORYXIS_VAULT_PASSWORD": "your-vault-password"
      }
    }
  }
}
```

If your vault has no password, omit the `env` field.

## Cloud accounts (AWS, GCP, Azure, Alibaba Cloud, Tencent Cloud, Kubernetes)

- **AWS.** Encrypted profiles (named profile, static keys, or IAM Identity
  Center / SSO) with a "Test credentials" button; EC2 and ECS discovery
  grouped by region and cluster; EC2 Instance Connect one-shot key push
  with AMI-aware OS user inference; SSM Session for private instances with
  no open ports; ECS Exec into live containers.
- **Google Cloud.** Compute Engine discovery and GKE clusters via the
  `gcloud` CLI you already authenticate with; adding a GKE cluster wires it
  up as a Kubernetes account (runs `get-credentials` for you).
- **Azure.** VM discovery and AKS clusters via the `az` CLI; AKS clusters
  become Kubernetes accounts the same way.
- **Alibaba Cloud.** ECS discovery and ACK clusters via the `aliyun` CLI
  you already configured (optional profile + region). ACK hands the
  kubeconfig back instead of writing `~/.kube/config`, so Oryxis stores it
  in a file of its own under `~/.oryxis/kubeconfig/` and points the
  Kubernetes account at that file; the same button refreshes the
  credential when it expires.
- **Tencent Cloud.** CVM discovery and TKE clusters via `tccli`, the same
  shape: optional profile + region, TKE kubeconfig stored per cluster.
  Both providers request the cluster's public endpoint; a cluster with
  public access off is reachable only from inside its VPC, and the
  account says so.
- **Kubernetes.** Kubeconfig auth (path + context), discovers Deployments /
  StatefulSets / DaemonSets across namespaces, imports them as dynamic
  groups that resolve to live pods, and opens an interactive shell via
  `kubectl exec -it`. A thin CLI wrapper, no heavy SDK.
- **Dynamic groups.** Imports nest under a folder named after the profile;
  services / workloads become groups that resolve live on expand, with
  multi-container Lens and Copy CLI per row.
- **On-demand plugins.** Every provider ships as an Ed25519-signed
  subprocess plugin downloaded on first use, so the core binary stays
  small. Discovery is best-effort per service: an API you never enabled
  doesn't sink the rest.

## Identity system

- **Reusable credentials.** Identities (username + password + key) linked
  to many hosts.
- **Autocomplete.** Type a username to find and link matching identities.
- **Keychain view.** Keys and Identities side by side with search and
  context menus.
- **Add a key without leaving the host.** "+ Key" in the host editor opens
  the import form over it, and the saved key becomes the host's.
- **Drop a key file.** On the Keychain, on the import form or on a host
  whose key is being chosen, with its `.pub` and certificate found beside
  it or dropped along.
- **Proxy Identities.** Same shape for proxy configs, password stored
  encrypted.
- **Encrypted SSH key import.** Passphrase-protected keys are decrypted on
  import; the vault master password protects them at rest.
- **Group settings inheritance.** A group carries defaults (login user,
  identity, proxy identity, terminal theme, startup snippet,
  environment variables, and the port new hosts start with) and every
  host inside inherits what it does not set itself, resolved up through
  nested subgroups. Per parameter, not all-or-nothing: a group that only
  sets the proxy leaves the rest alone, and a subgroup overrides just
  what it names. The host editor shows where an inherited value comes
  from and typing your own overrides it. Environment variables merge by
  name instead of replacing, so a host adds to its groups' set and
  overrides only the names it repeats. Credentials are an identity
  REFERENCE, never a copy, so no second place holds a password. The port
  is the deliberate exception: it prefills a host created in the group
  and never changes one that already exists.

## Vault & security

- **No password by default.** Opens instantly; enable a master password in
  Settings.
- **Argon2id + ChaCha20-Poly1305** with a per-field salt and nonce;
  re-encryption of all secrets when the password changes; vault reset from
  the lock screen.
- **Biometric unlock.** Windows Hello, Touch ID, or the Linux system
  keyring; opt-in, with the password always one click away.
- **Idle auto-lock.** A timer zeroizes the master key and shows the lock
  screen while live SSH sessions and tabs survive and greet you after
  unlock; secret-bearing UI is swept on lock.
- **Several vaults.** Keep work and personal hosts in separate encrypted
  files, each with its own master password, settings, sync and MCP
  exposure, open at once: every window works on one vault, switched in
  place from the Home tab (or a toolbar chip), by a shortcut you assign
  to each vault, or from the command palette; its tabs keep running
  while you look at another. Settings > Vaults creates, renames, locks,
  removes and deletes vaults, opens a vault file from anywhere (a USB
  key), and can ask which vault to open at start; an `.oryxis` export
  can be imported as a new vault. Each vault can have its own icon and
  color (the badge before its name in Settings > Vaults), shown on the
  Home tab and in the switcher. Hosts move or copy to another vault from
  their menu, a multi-selection or a folder's menu, with the folders,
  keys, identities, port forwards, snippets and pinned host keys they
  use; a locked vault asks for its master password right there. Session
  logs and command history stay where they were. Settings rows that
  apply to the whole device carry a badge; the rest are the vault's
  own.
- **TOTP 2FA autofill.** Store a per-host TOTP secret (bare base32 or an
  `otpauth://` URI), encrypted like every credential;
  keyboard-interactive verification-code prompts are answered
  automatically, once per auth attempt, with a manual fallback.
- **Stored passwords at password prompts.** When a session blocks on
  `[sudo] password for you:` (or `su`, `ssh`, a key passphrase), a popup
  at the cursor lists the passwords the vault holds for that host and
  your identities. Down engages it, Enter sends, Esc hides. Nothing is
  ever sent without picking a row, so typing your own password is never
  interrupted, and prompts that ask you to CHOOSE a password (`passwd`,
  key generation) are recognized and never offered one. The credential
  is decrypted at the moment you pick it, written straight to that one
  pane (never broadcast, never mirrored into command history) and
  scrubbed from memory after the write. Off with one toggle in
  Settings > Terminal.
- **Privacy Mode.** Masks IPv4/IPv6 addresses, `user@host` pairs, home
  directories and vault hostnames on screen, in notifications, and before
  AI context leaves the app; click a mask to pin-reveal it.
- **Paste guard.** Multi-line pastes and single-line pastes with invisible
  or bidirectional characters, raw control sequences, `curl | sh`
  fetch-and-execute patterns, or mixed-alphabet look-alikes hit a
  confirmation with one plain warning line per finding.
- **No telemetry.** No data leaves your machine.

See [SECURITY.md](../SECURITY.md) for the full security model and the
vulnerability disclosure policy.

## Snippets

- **Snippets with variables.** `{name}` and `{name:default}` placeholders
  prompt in a small dialog before the send; shell text like `${VAR}` and
  `{print $1}` is deliberately left alone.
- **Groups inside groups.** A snippet's group is a path, written like
  the host folders (`MySQL / TiDB / Session`), to any depth. The terminal
  sidebar shows the groups as a tree that folds in place and remembers
  what was open; the vault shows them as folder cards with the path above.
  A group's menu adds a snippet in it, renames it or moves it with all it
  holds. A slash without spaces stays part of the name (`TCP/IP`).
- **Tags and shortcuts.** A tag filter on hosts and snippets,
  a sidebar toggle that surfaces only snippets tagged like the focused
  host, and a recordable key combo that runs a snippet straight into the
  focused terminal.
- **Run or paste.** Every snippet can run (with Enter) or paste (without)
  into the focused pane, from the vault or the terminal sidebar.

## Themes & internationalization

- **14 global themes plus custom UI schemes.** Switch the entire UI
  instantly, or build your own (21 colors) with a built-in graphical color
  picker and live preview. Both the UI and the terminal pickers open
  into full gallery modals with live previews instead of cramped grids.
- **Community themes.** A directory in the repo takes contributed
  themes (UI, terminal, or a matching pair) by pull request, and a card
  in both galleries links straight to it; True Black OLED, the first
  contributed pair, ships with the app.
- **Per-theme button colors** with WCAG contrast guards enforced in CI.
- **Terminal background image.** `Settings → Terminal → Background
  image` takes any PNG / JPEG / WebP / BMP / GIF / TIFF, with a fit
  (cover, fit, stretch, centre, tile) and a fade that dissolves it into
  the theme's background colour so text stays readable. Drawn per pane;
  colored blocks a TUI paints stay solid. Every host can override the
  picture, its fit, its fade and the opacity independently, or opt out
  of the global picture, in `Host editor → Terminal`. Only the path is
  stored, so the vault stays small and a moved file falls back to the
  plain background.
- **Translucent terminal background.** `Settings → Terminal → Background
  opacity` lets the desktop show through the terminal, down to 30%.
  Panels, tabs and the status bar stay opaque, so nothing you read over
  a busy wallpaper loses contrast. The window's transparency is set up
  at startup, so the first step away from 100% offers a restart; every
  change after that is live. Linux (Wayland, or X11 with a compositor)
  and macOS; on Windows the graphics stack usually reports no
  transparent surface, where the setting simply has no effect.
- **Highlight rules.** `Settings → Terminal → Highlight rules` colours
  the text you care about: a pattern (plain text or a regular
  expression, case-insensitive by default), a colour, and an optional
  action when it shows up. Your rules beat the automatic URL / IP / path
  detection, and the first matching rule wins, so the list is ordered.
  The action can be a desktop notification, a sound, or typing one of
  your snippets into that session, with a per-rule cooldown so a log
  full of the same word is one notification and not a hundred. Sending a
  snippet asks first, once per rule per session, showing the line that
  matched and the snippet's text: the trigger is decided by output the
  HOST printed, and that must not be a way for a server to choose what
  runs on it. Actions do not fire inside full-screen applications
  (tmux, vim, htop), which repaint the screen instead of printing lines;
  the colouring still works there. Every host can carry rules of its own
  in `Host editor → Terminal`, and choose whether they add to the global
  ones or are the only ones that apply; replacing with an empty list is
  how a noisy host turns highlighting off entirely. Per-host rules ride
  sync and the portable export with the rest of the connection.
- **23 languages.** English, Português, Español, Français, Deutsch,
  Italiano, 简体中文, 繁體中文, 日本語, Русский, فارسی, العربية, עברית,
  한국어, Polski, Türkçe, Bahasa Indonesia, Tiếng Việt, Українська, ไทย,
  हिन्दी, Čeština, Ελληνικά.
- **RTL layout support.** Persian, Arabic and Hebrew flip the chrome;
  `Settings → Theme → Layout direction` overrides with Auto / LTR / RTL.
- **Theme + language on the lock screen**, plus floating overlay context
  menus.

## Export / import

- **Single encrypted file.** Export your whole vault as a
  password-protected `.oryxis` file.
- **Selective export.** Include SSH private keys or only host configs.
- **Smart merge.** Import merges by UUID, keeping the newer record (LWW).
- **Round-trips proxy data** so a fresh device gets working proxy auth.

## Sync

Eight transports, one at a time, all carrying the same encrypted payload.

- **Peer-to-peer (default).** Sync vault data between devices over QUIC,
  no cloud dependency and no account.
- **LAN discovery.** Automatic peer discovery via mDNS with one-click pair.
- **Cross-network discovery.** Self-hostable signaling (Cloudflare Worker
  or `oryxis-relay`) plus STUN for NAT traversal. See
  [SELF_HOSTING.md](../SELF_HOSTING.md).
- **Pairing.** 6-digit code, proven with SPAKE2 and never sent;
  `oryxis://pair/...` link and QR code.
- **E2E encrypted.** Payloads sealed with X25519 + XChaCha20-Poly1305
  (192-bit nonces).
- **Tombstone-driven deletes** with a 30-day TTL gated by active-peer
  catch-up.
- **Audit hardening.** Signed register/unregister with TOFU pinning, replay
  rejection, bounded session maps, and `verify_strict` across client and
  server.
- **Optional relay** (every message sealed and numbered) and **opt-in password sync**, off by
  default.
- **SFTP file.** One encrypted snapshot on a host from your vault; each
  device merges what is there and writes back.
- **Folder.** The same snapshot in a directory the machine already
  mounts, which covers every cloud client's folder (OneDrive, Google
  Drive, Dropbox, iCloud), a network share, Syncthing or an external
  disk without Oryxis talking to any provider. Installed with an atomic
  rename, so a reader never sees half of one.
- **Git.** The snapshot committed to any remote `git clone` accepts, and
  the only transport that keeps HISTORY, so a vault wrecked by a bad
  import can be read back from an earlier commit. Drives the `git`
  already installed; a push rejected as non-fast-forward redoes the
  round instead of forcing over it.
- **WebDAV.** Nextcloud, ownCloud, Synology or anything else that speaks
  it: a collection URL, an account and an app password, with no client
  to install and no OAuth app to register. The only file transport that
  DETECTS a conflict rather than healing one afterwards (`If-Match` on
  the ETag), and it warns when a `http://` URL would send the password
  in the clear.
- **OneDrive, Dropbox, GitHub.** The snapshot in your own account, with
  no client installed and no Oryxis server in between: you sign in
  (OneDrive and Dropbox in the browser, GitHub with a code typed on its
  device page), the access stays sealed in the vault on that device, and
  the provider only ever stores ciphertext. OneDrive and Dropbox write
  to the app's own folder (Apps › Oryxis) and nothing else; GitHub
  commits to a repository you install the Oryxis app on, one commit per
  change. Each vault syncs in a folder of its own there, picked on the
  card among the ones the account already holds, so one account carries
  several vaults. Every write is checked against what was read (an eTag, a rev,
  the branch head), so two devices writing at once merge instead of
  overwriting each other.
- **Auto or manual.** Snapshot transports reconcile on a five-minute
  cadence in Auto, and only on demand in Manual. None of them runs while
  the vault is locked.

## Offline mode

- **One switch** (Settings > Advanced, also on the first-run features
  step): the app makes no request of its own. Update checks, the CJK and
  terminal-pack font downloads, the plugin catalog and binaries and the
  mirror test all stay quiet, manual ones included. Hosts, the AI
  endpoint, sync transports, cloud accounts and the network tools panel
  are the user's own and keep working.
- **Says so where it would have acted.** Settings > About reports the
  mode instead of an update result, the Plugins panel carries a banner,
  a font that cannot be fetched toasts once. Nothing is removed; turning
  the switch off restores everything immediately.
- **Offline bundle.** `oryxis-offline-<platform>-<arch>` ships next to
  every release with the plugins and font packs inside and the switch on
  at first run. Plugins seed the ordinary cache through the same
  signature gate a download passes; fonts are read from the bundle.

## Plugin subsystem

- **Out-of-process plugins.** Cloud providers and the MCP server run as
  subprocess binaries over JSON-RPC stdio.
- **Signed binaries.** Every plugin is Ed25519-signed and verified against
  a baked-in key before execution.
- **Manifest + cache.** The right asset for the host arch is downloaded on
  demand and verified (signature + sha256).
- **Install errors translated** across all 23 languages.

## OS integration

- **Windows system tray.** Show / Hide to tray / Quit with dynamic
  submenus, an active-sessions submenu, a recent-hosts submenu, opt-in
  close-to-tray and minimize-to-tray, and a single-instance guard with
  primary/child IPC.
- **Windows JumpList.** Recent hosts on the taskbar icon; right-click,
  pick, connected.
- **Portable mode.** The Windows zip keeps its whole data tree (device settings, the vault list, vaults, plugins, logs) in a `data` folder next to `oryxis.exe`, made on the first start unless the computer already holds an Oryxis profile or Scoop installed it, so the app and its configuration travel together on a USB key; a vault on another volume (a VeraCrypt drive) is opened from where it lives, and vaults, folders and cluster credentials on the key itself are remembered relative to it, so another drive letter does not break them. On Linux (`.tar.gz`, AppImage) and macOS, an `oryxis-data` folder created next to the binary, the `.AppImage` file or `Oryxis.app` does the same (a plain `data` folder there counts only once it holds an Oryxis tree, since that folder is usually shared); on every platform, a program kept straight in the home folder never uses one (`~/data` is the user's own); on macOS, move the app with Finder first, since a quarantined app runs from a temporary location that cannot see the folder. With a portable tree the SSH agent socket goes to the user's runtime folder (`$XDG_RUNTIME_DIR`, `$TMPDIR`), because a FAT or exFAT key cannot hold one. Nothing is migrated in silence, a settings file that cannot be read is reported at start and never written over, a portable copy runs as its own instance beside an installed one, and the MCP client entries it writes point the server at the same folder.
- **Window memory.** Size, position, monitor, maximized and fullscreen
  state restored across launches.
- **Truthful rendering.** A boot probe detects software rasterizers
  masquerading as GPU backends (the WSL / llvmpipe class) and drops to the
  built-in software renderer, with honest backend labels and an in-app
  restart.
- **Command line.** `oryxis --help` lists it; [CLI.md](CLI.md) explains it,
  with the setup for a computer that has no graphics card or no network.

## UI / UX

- **Native GPU-accelerated UI.** [Iced](https://iced.rs) on the wgpu
  backend.
- **Keyboard everything.** Focus zones across the vault, keyboard walks
  through modals, menus, Settings and the terminal sidebar, Ctrl+Shift+1..8
  section jumps, MRU tab switching, and creation chords. Every binding is
  rebindable with a live capture mode.
- **Workspace layout mode.** Sidebar hides when a tab is open so the
  terminal fills the canvas; Classic mode stays a one-click opt-out.
- **Nested host folders.** Groups hold groups, to any depth. Pickers
  show the full breadcrumb path so two folders named `prod` under
  different parents stay distinguishable, typing a path creates the whole
  chain at once, and deleting a folder promotes its children to the
  grandparent instead of orphaning them.
- **Customizable host icons.** Circular / Square / Outline / Initials,
  global or per-host, with dynamic accent on the chrome from the host's
  color.
- **Responsive card grid.** Column count reflows to the available width;
  long labels truncate cleanly.
- **Multi-tab sessions** with tab overflow, a scrollable strip, and a
  jump-to modal. Duplicating a tab lands it right next to the original,
  tabs can show the host's address under the label, and uniform tab
  width takes a small / medium / large ceiling.
- **Tab strip on any edge.** Dock the tabs top, bottom, left or right;
  the side docks turn the strip vertical, can absorb the window chrome
  (burger, Home, window buttons) to reclaim the top bar entirely, and run
  full height. Inactive tabs take a separation style of your choice
  (none, border or underline).
- **Terminal sidebar in two dockable regions.** Every sidebar tab
  (Chat, Snippets, History, Files, Monitor, Tmux, Note, Host config,
  Hosts tree) picks its side, left or right, or hides entirely; both regions
  can be open at once, each with its own strip and width. Pick which
  tab a region opens on, have it open itself on connect (globally or
  per host), and toggle either region from the keyboard: the main
  binding follows the tabs, and Ctrl+Alt+B reaches the other region.
- **Host notes.** Every saved host has a free-form note in its editor
  (server role, maintenance window, commands to remember). The Note
  sidebar tab renders it as Markdown beside the session, and the host
  search looks inside it.
- **Custom host fields.** Make your own fields in Settings > Connection
  (text, long text, link, list, date, secret) and fill them in on each
  host: datacenter, management link, renewal date. They show under the
  note, in the editor and beside the session, with copy and open. A
  secret is encrypted like a password, and stays out of the search and
  of what MCP clients read.
- **Hosts tree.** An mRemoteNG-style tree of the vault as a sidebar tab
  beside your session (folders fold in place, hosts connect on click,
  saved arrangements and dynamic cloud groups included), and the same
  tree as a third dashboard view mode next to grid and list, with
  search force-expanding matches to their whole subtree.
- **Configurable status bar.** Every segment is individually
  toggleable, including latency, transfer size, the working directory
  and the host vitals.
- **Settings as a tab.** Settings opens in the tab strip like any other
  tab: it keeps its place, survives switching away, and closes like a
  tab does.
- **Settings search.** Type in the Settings sidebar and matching rows
  highlight in place with a hit-count badge per section; Enter and
  Shift+Enter step through matches. English terms work in any UI
  language.
- **Debug affordances.** Settings > Advanced has an opt-in debug log and a
  "Copy environment info" button for bug reports.

## Default keyboard shortcuts

Every binding is rebindable in Settings; this is the out-of-the-box set
for the most common actions. The in-app burger menu shows the full,
current list.

Chords that a terminal application could legitimately want (a bare
`Ctrl+K`, `Ctrl+L` or `Ctrl+J`) are deliberately left to the shell, so
the app's own actions sit on `Ctrl+Shift`.

| Shortcut | Action |
|----------|--------|
| `Ctrl+Shift+T` | New-tab picker |
| `Ctrl+Shift+G` | Quick connect |
| `Ctrl+Shift+J` | Jump to tab |
| `Alt+Left` / `Alt+Right` | Cycle tabs |
| `Ctrl+1...9` | Switch to tab 1-9 |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste in the terminal |
| `Menu` (the context-menu key) | Open the terminal's context menu at the text cursor, whatever the right-click setting |
| `Ctrl+Shift+W` | Close tab |
| `Ctrl+Shift+Y` | Reopen the last closed tab |
| `Ctrl+Shift+R` | Reconnect the active tab |
| `Ctrl+Shift+D` | Duplicate the active tab |
| `Ctrl+Shift+F` | Toggle Files mode on an SSH tab |
| `Ctrl+Shift+S` | Open the active tab's SFTP console, or switch between it and the shell |
| `Ctrl+Shift+Z` | Maximize / restore the focused pane |
| `Alt+Shift+=` (the `+` key) / `Alt+Shift+-` | Split the tab side by side / stacked (`Cmd+D` / `Cmd+Shift+O` on macOS) |
| `Ctrl+Alt+P` | Move the focused pane into a tab of its own |
| `Ctrl+Shift+H` | Focus the terminal sidebar |
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+Shift+L` | Open local terminal |
| `Ctrl+N` | New host |
| `Ctrl+Enter` | Connect the focused host card (or the selection) in a new window |
| `Ctrl+F` | Search the current view / terminal scrollback |
| `Ctrl+,` | Settings |
| `Ctrl+= / Ctrl+- / Ctrl+0` | Zoom the terminal font for the session (also `Ctrl+Wheel` and the touchpad pinch, one chord of its own with a switch beside the font size) |

Settings > Shortcuts also starts from another terminal's keys (Windows
Terminal on Windows, Tabby on every platform, iTerm2 on macOS), taken
from each app's shipped defaults:
only the actions that terminal has a key for change, mouse and wheel
gestures stay, and the confirm names any action left without a shortcut.
Export… and Import… carry your shortcuts to another machine as a small
JSON file.

Some verbs ship with no chord at all and wait in Settings > Shortcuts
for one: move the tab to a new window, duplicate it in a new window,
rename or pin it, copy its host address, reconnect all dropped sessions
or stop reconnecting one, close the other tabs or all of them, save the
pane's output, copy its screen or its last command with its output,
clear its scrollback, and lock the vault. No terminal or browser agrees on a key for any of
these, so the choice is yours; the command palette lists them either
way.
