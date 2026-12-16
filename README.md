<p align="center">
  <img src="resources/logo_128.png" width="120" alt="Oryxis logo">
</p>

<h1 align="center">Oryxis</h1>

<p align="center">
  A modern SSH and remote desktop client, built entirely in Rust. Fast, encrypted, native.
</p>

<p align="center">
  English | <a href="README.zh-CN.md">简体中文</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.fa.md">فارسی</a> | <a href="README.pt-BR.md">Português (BR)</a>
</p>

<p align="center">
  <a href="https://github.com/wilsonglasser/oryxis/actions/workflows/ci.yml"><img src="https://github.com/wilsonglasser/oryxis/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/wilsonglasser/oryxis/releases/latest"><img src="https://img.shields.io/github/v/release/wilsonglasser/oryxis?color=green" alt="Release"></a>
  <a href="https://github.com/wilsonglasser/oryxis/releases"><img src="https://img.shields.io/github/downloads/wilsonglasser/oryxis/total?color=blue" alt="Downloads"></a>
  <img src="https://img.shields.io/badge/platforms-linux%20%7C%20macos%20%7C%20windows-blue" alt="Platforms">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License"></a>
  <a href="https://oryxis.app"><img src="https://img.shields.io/badge/website-oryxis.app-3CBBB1" alt="Website"></a>
  <a href="https://ko-fi.com/wilsonglasser"><img src="https://img.shields.io/badge/Ko--fi-Support%20me-ff5e5b?logo=ko-fi&logoColor=white" alt="Ko-fi"></a>
  <a href="https://buymeacoffee.com/wilsonglasser"><img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-donate-yellow?logo=buymeacoffee&logoColor=black" alt="Buy Me a Coffee"></a>
</p>

<p align="center">
  <img src="resources/screen_1.gif" width="720" alt="Oryxis in action: connecting, running snippets, browsing SFTP">
</p>

## What is Oryxis?

Oryxis is an open-source alternative to [Termius](https://termius.com/): a
desktop SSH client with a modern UI, an encrypted local vault for
credentials, and no cloud account anywhere in the loop. No Electron, no
webview, no vendor servers. Just a single native binary.

Most SSH clients make you pick two out of three: powerful but dated
(PuTTY), pretty but Electron-heavy (Termius, Tabby), or minimal and
terminal-only (OpenSSH). Oryxis aims at all three: **beautiful, fast, and
native**.

|  | Oryxis | Termius | PuTTY | Tabby |
|--|--------|---------|-------|-------|
| UI stack | Native Rust (iced + wgpu) | Electron | Native | Electron |
| License | AGPL-3.0, open source | Proprietary | MIT | MIT |
| Credential storage | Local encrypted vault | Vendor cloud account | None | Local config files |
| Device sync | P2P, E2E encrypted, optionally self-hosted relay | Vendor cloud (subscription) | None | Via Tabby Web |
| SFTP | Dual-pane GUI **and** an interactive console | Paid plan | CLI only | Basic panel |
| Price | Free | Free tier + subscription | Free | Free |

## Install

**Windows**

[![Get it from Microsoft](https://get.microsoft.com/images/en-us%20dark.svg)](https://apps.microsoft.com/detail/9NTKPPSHBTG2)

or, from a terminal:

```powershell
winget install WilsonGlasser.Oryxis
# or
scoop install extras/oryxis
```

**macOS**: the `.dmg` for [Apple Silicon](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) or [Intel](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg).

**Debian / Ubuntu**: from the apt repository, so `apt upgrade` keeps it current. The `.deb` from the release page adds the same repository when installed.

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-archive-keyring.gpg | sudo tee /usr/share/keyrings/oryxis-archive-keyring.gpg >/dev/null
curl -fsSL https://dl.oryxis.app/apt/oryxis.sources | sudo tee /etc/apt/sources.list.d/oryxis.sources >/dev/null
sudo apt update && sudo apt install oryxis
```

**Arch Linux**

```bash
yay -S oryxis-bin
```

**Other Linux**: the `.AppImage` (it updates itself) or the `.tar.gz` from the table below.

**Direct downloads** from the [latest release](https://github.com/wilsonglasser/oryxis/releases/latest):

| Platform | Architecture | Download |
|----------|-------------|----------|
| Linux | x86_64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.AppImage) |
| Linux | ARM64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.AppImage) |
| macOS | Apple Silicon | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.tar.gz) |
| macOS | Intel | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.tar.gz) |
| Windows | x86_64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-x86_64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-x86_64.exe) · [`.zip` portable](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-x86_64.zip) |
| Windows | ARM64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-aarch64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-aarch64.exe) · [`.zip` portable](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-aarch64.zip) |

<details>
<summary><b>Which Windows installer?</b> (system, per-user or portable)</summary>

- **System** (`oryxis-setup-*.exe`): installs to `Program Files`, registers under `HKLM`, requires UAC. For shared machines, or when every Windows user should share the install. This is the build `winget install` targets.
- **Per-user** (`oryxis-user-setup-*.exe`): installs to `%LOCALAPPDATA%\Programs\Oryxis`, registers under `HKCU`, no admin rights, no UAC prompt on updates. For locked-down machines.
- **Portable** (`oryxis-windows-*.zip`): unzip anywhere and run `oryxis.exe` (see Portable mode below).

Both installers put `oryxis` and `oryxis-mcp` on `PATH`, and the auto-updater fetches the installer matching the scope you picked. Windows binaries are Authenticode-signed (see [Code signing policy](#code-signing-policy)).

</details>

<details>
<summary><b>Portable mode</b> (Windows, Linux, macOS)</summary>

The Windows zip keeps everything (device settings, the vault list, the vaults, plugins, logs) in a `data` folder it creates next to `oryxis.exe`, so the folder travels with it, on a USB key for instance, and the auto-updater replaces the exe in place. On Linux and macOS, create an `oryxis-data` folder next to the binary, the `.AppImage` file or `Oryxis.app` and the same happens.

On a computer where Oryxis already keeps its data in `%USERPROFILE%\.oryxis`, the zip keeps using that until you create `data` yourself. Either way, copy the contents of `.oryxis` into the folder to bring an existing setup along (nothing is moved for you). A vault opened from another drive (a VeraCrypt volume) stays where it is; vaults and folders on the USB key itself are remembered relative to the folder, so another drive letter does not break them. Biometric unlock, the MCP client configs and the `oryxis://` link registration belong to each computer.

</details>

<details>
<summary><b>Nightly builds</b></summary>

Switch the update channel to Nightly in Settings and Oryxis updates to the latest build of `main`. On an apt install it shows the command to run instead; to add the nightly suite by hand:

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-nightly.sources | sudo tee /etc/apt/sources.list.d/oryxis-nightly.sources >/dev/null
```

</details>

## Highlights

Native Rust with a GPU-rendered [iced](https://iced.rs) UI, in a single binary: no Electron, no webview, no account, no telemetry. Everything below is listed in full in the **[feature tour](docs/FEATURES.md)**.

**[Connect](docs/FEATURES.md#ssh--connectivity)**

- SSH with multi-hop jump chains, SOCKS / HTTP / command proxies, agent forwarding and `-L` / `-R` / `-D` port forwarding.
- RDP and VNC desktops embedded in a tab or a split pane, direct or through an SSH bastion (turned on in Settings > Features & Plugins).
- mosh sessions that ride out sleep, a new Wi-Fi and a new address, with nothing extra to install here.
- Telnet (with TLS), serial consoles, raw TCP, local shells and ZMODEM transfers.
- YubiKey and other FIDO2 keys, natively, with no external agent.
- Login scripts for menu-driven bastions (JumpServer and similar).

**[Terminal](docs/FEATURES.md#terminal)**

- An alacritty-based emulator with split panes, many windows and tabs you can tear off.
- 31 terminal palettes, per-host themes, a translucent or picture background, Nerd Fonts and a font pack.
- Your command history offered as you type, per host.
- Snippets that run a sequence of commands and waits, with an optional snippet bar.
- Session recording, exported to asciinema `.cast` or text.
- A per-host East Asian width setting, so CJK programs line up.
- Arabic, Hebrew and Persian text in its reading order, letters joined.

**[Files](docs/FEATURES.md#sftp--files)**

- Dual-pane SFTP: drag and drop, edit in place, symbolic links, server-to-server copy.
- A Files sidebar on every SSH tab that follows your shell's directory, and an `sftp(1)` console.

**[Vault and privacy](docs/FEATURES.md#vault--security)**

- An encrypted vault (Argon2id + ChaCha20-Poly1305 per field), biometric unlock and auto-lock.
- Several vaults open at once, to keep Work and Personal apart.
- TOTP codes for 2FA hosts, and stored passwords offered at `sudo` prompts.
- Privacy Mode, a paste guard, and an offline mode that stops every request of the app's own.
- [P2P sync](docs/FEATURES.md#sync) over QUIC, end-to-end encrypted, with an optional [self-hosted](SELF_HOSTING.md) relay.

**[Cloud and AI](docs/FEATURES.md#cloud-accounts-aws-gcp-azure-alibaba-cloud-tencent-cloud-kubernetes)**

- AWS, Google Cloud, Azure, Alibaba Cloud, Tencent Cloud and Kubernetes discovery and connect, as signed on-demand plugins.
- A per-tab AI assistant with your own key (Anthropic, OpenAI, Gemini or compatible).
- An [MCP server](docs/FEATURES.md#mcp-server) for Claude Code and six other clients; root commands run only after you approve them on screen.

**Everyday**

- Import from `~/.ssh/config`, PuTTY, KiTTY, WinSCP, mRemoteNG, MobaXterm, SecureCRT, Xshell, FinalShell, Termius or a CSV.
- Keyboard-first: quick connect (Ctrl+K), keyboard navigation everywhere, rebindable keys with Windows Terminal, Tabby and iTerm2 presets.
- An optional [network tools](docs/FEATURES.md#network-tools) panel: DNS, ping, traceroute, port test, HTTP and certificate checks, WHOIS, blocklists.
- [23 languages](docs/FEATURES.md#themes--internationalization) with full right-to-left support.

More guides: [tmux](docs/TMUX.md) (logs and history under tmux), [following the shell's directory](docs/CWD.md), [backups and where to keep them](docs/BACKUP.md).

## Screenshots

Click any thumbnail for the full-size image.

<table>
  <tr>
    <td align="center" width="50%">
      <a href="resources/screen_1.png"><img src="resources/screen_1.png" width="390" alt="Hosts dashboard with cards, groups, and quick search"></a>
      <br><em>Hosts dashboard: card grid, groups, distro auto-detection</em>
    </td>
    <td align="center" width="50%">
      <a href="resources/screen_2.png"><img src="resources/screen_2.png" width="390" alt="SFTP dual-pane browser, local on the left, remote on the right"></a>
      <br><em>Dual-pane SFTP: drag-and-drop, multi-select, edit-in-place</em>
    </td>
  </tr>
  <tr>
    <td align="center">
      <a href="resources/screen_3.png"><img src="resources/screen_3.png" width="390" alt="Terminal session with streaming AI Chat sidebar"></a>
      <br><em>Streaming AI sidebar with per-block Copy / Play</em>
    </td>
    <td align="center">
      <a href="resources/screen_4.png"><img src="resources/screen_4.png" width="390" alt="Cloud Accounts editor with AWS provider and regions"></a>
      <br><em>Cloud Accounts: AWS / Kubernetes providers, multi-region fan-out</em>
    </td>
  </tr>
  <tr>
    <td align="center">
      <a href="resources/screen_5.png"><img src="resources/screen_5.png" width="390" alt="Keychain with keys and reusable identities"></a>
      <br><em>Keychain: keys and reusable Identities side by side</em>
    </td>
    <td align="center">
      <a href="resources/screen_7.png"><img src="resources/screen_7.png" width="390" alt="Terminal theme picker with palette previews"></a>
      <br><em>Terminal palettes with inline previews, plus custom schemes</em>
    </td>
  </tr>
  <tr>
    <td align="center" colspan="2">
      <a href="resources/screen_6.png"><img src="resources/screen_6.png" width="390" alt="Settings Interface section with tab styling and the app theme grid"></a>
      <br><em>Settings → Interface: tab styling with live preview, app theme grid</em>
    </td>
  </tr>
</table>

## Quick start

1. **First launch:** choose a master password or continue without one
   (you can enable it, plus biometric unlock, later in Settings).
2. **Add hosts:** click `+ HOST`, or just type `user@host` (Ctrl+K) to
   connect without saving. Coming from another SSH client? Import
   brings its saved sessions over in one step.
3. **Connect:** click a host card. Split panes, the Files sidebar, SFTP
   and snippets are one keystroke away.
4. **Optional extras:** RDP and VNC desktops (Settings > Features &
   Plugins), AI chat (Settings > AI), MCP server (Settings > MCP Server,
   [setup guide](docs/FEATURES.md#mcp-server)), P2P sync between your
   devices (Settings > Sync, [self-hosting guide](SELF_HOSTING.md)).

Questions? Check the
[FAQ](https://github.com/wilsonglasser/oryxis/discussions/66) or open a
[Discussion](https://github.com/wilsonglasser/oryxis/discussions).

## Security

Everything sensitive is encrypted per-field at rest (Argon2id +
ChaCha20-Poly1305), host keys are TOFU-pinned, sync payloads are
end-to-end encrypted, plugins are Ed25519-signature-verified before
execution, and there is no telemetry of any kind.

The full security model and the vulnerability disclosure policy live in
[SECURITY.md](SECURITY.md). Please report vulnerabilities privately.

### Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io),
certificate by [SignPath Foundation](https://signpath.org).

The Windows binaries and installers of each release (`oryxis.exe`,
`oryxis-setup-*.exe`, `oryxis-user-setup-*.exe`) are built from this
repository by the release workflow and Authenticode-signed in CI by
SignPath; the private key never leaves SignPath's hardware security
module. Every signing request is approved by hand.

Team roles:

- Committers and reviewers: [Wilson Glasser](https://github.com/wilsonglasser).
  A change proposed by anyone else (a pull request) is reviewed before it
  is merged.
- Approvers: [Wilson Glasser](https://github.com/wilsonglasser).

Privacy: Oryxis sends no telemetry and collects no usage data. It connects
to the hosts, AI providers, sync backends and cloud accounts you configure,
under those services' own privacy policies. On its own it only checks for
updates and fetches what it needs to run (fonts for some languages, the
plugin catalog), from GitHub or the project's download mirror; **offline
mode**, offered on first launch and in Settings > Advanced, turns all of
that off.

## Roadmap

Oryxis ships small and often (roughly weekly). This section is
forward-looking: items land incrementally as they are ready rather than
being tied to a specific version. Latest stable is **v0.24.1**;
[CHANGELOG.md](CHANGELOG.md) has the full history, and the
[roadmap discussion](https://github.com/wilsonglasser/oryxis/discussions/67)
tracks it interactively.

**Planned**

- **AI ops toolkit:** the assistant graduates from generating shell
  strings to typed, structured operations synthesized for the host's
  actual OS, with dry-run previews on every state change, an audit
  journal, and secrets structurally excluded from model context.
  Local-first, bring-your-own-key, no hosted backend.

**Exploring**

- **Team vaults over P2P sync:** share a vault with teammates with no
  hosted server; per-member key wrapping, re-key on member removal,
  optional self-hosted relay mailbox for teams never online together.
- **Multi-host AI agent:** the typed-operation agent detached from a
  single tab, investigating across vault hosts over ad-hoc SSH channels,
  gated by explicit per-host opt-in.
- **Storage browser plugins:** S3-compatible, SMB, and Chinese-cloud
  object storage (Huawei OBS / Tencent COS / Alibaba OSS) browsing as
  optional plugins on the existing signed-plugin pipeline.


## Building from source

Rust stable (via [rustup](https://rustup.rs/)), plus:

- **Linux:** `sudo apt install -y build-essential pkg-config libssl-dev libgtk-3-dev libwayland-dev libxkbcommon-dev libasound2-dev`
- **macOS:** Xcode Command Line Tools (`xcode-select --install`)
- **Windows:** Visual Studio Build Tools with the C++ workload

```bash
git clone https://github.com/wilsonglasser/oryxis.git
cd oryxis
cargo run             # debug
cargo build --release # release
cargo test --workspace
```

The workspace layout is documented in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Contributing

Contributions are welcome. Open an issue to discuss before starting large
PRs, and see [CONTRIBUTING.md](CONTRIBUTING.md) for the dev setup, quality
gates and project conventions (i18n, keyboard navigation, secret
handling).

## License

Copyright (C) 2026 Wilson Glasser. Licensed under
[AGPL-3.0-or-later](LICENSE). Free and open-source forever: anyone can
use, modify, and distribute Oryxis, but any modified version made
available over a network must also share its source code under the same
license. See [NOTICE](NOTICE) for details.

---

<p align="center">
  Built with Rust, for people who live in the terminal.
</p>
