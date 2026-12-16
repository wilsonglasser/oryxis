# Architecture

Oryxis is a Cargo workspace of 34 crates. The UI layer is an
[iced](https://iced.rs) application on the wgpu backend; everything below it
is a set of focused engines (SSH, Telnet, serial, vault, sync, terminal)
that the app composes.

```
+--------------------------------------------------------------------+
| Iced Application (wgpu, GPU-accelerated)      oryxis-app           |
| Sidebar / Tab bar / Card grid / Terminal / SFTP / AI               |
| Slide-in editors . Split panes . Modals & overlays                 |
+------------------------------+-------------------------------------+
| Connection engines           | Encrypted vault                     |
| oryxis-ssh     russh, auto-  | oryxis-vault                        |
|   auth, jump hosts, proxies, | SQLite, Argon2id,                   |
|   -L/-R/-D, SFTP, TOFU       | ChaCha20-Poly1305 per-field,        |
| oryxis-telnet  RFC 854/1143, | session logs / recordings,          |
|   TLS, raw TCP               | .oryxis export / import             |
| oryxis-serial  COM / tty     |                                     |
| oryxis-mosh    mosh handover |                                     |
|   + UDP session over SSH     |                                     |
| oryxis-rdp     embedded RDP: |                                     |
|   TLS + NLA, tiled surface   |                                     |
| oryxis-vnc     embedded VNC: |                                     |
|   RFB, same tiled surface    |                                     |
| oryxis-desktop what a remote |                                     |
|   desktop shares with a pane |                                     |
| oryxis-zmodem  sz/rz engine  |                                     |
| oryxis-archive tar/zip over  |                                     |
|   SFTP + local codecs        |                                     |
| oryxis-fido2   FIDO2 tokens: |                                     |
|   CTAP2 / HID, Windows Hello |                                     |
+--------------------------------------------------------------------+
| Cloud providers + plugin subsystem                                 |
| oryxis-cloud              provider trait (discovery + transport)   |
| oryxis-cloud-aws/-gcp/-azure/-k8s     providers                    |
| oryxis-cloud-aliyun/-tencent          providers                    |
| *-plugin                  subprocess binaries (JSON-RPC 2.0)       |
| oryxis-plugin-protocol    stdio wire contract                      |
| oryxis-plugin-signer      Ed25519 sign + SHA-256                   |
+------------------------------+-------------------------------------+
| Sync                         | AI / automation                     |
| oryxis-sync                  | oryxis-mcp                          |
| quinn QUIC, mDNS, STUN,      | JSON-RPC 2.0 over stdio,            |
| signaling + relay,           | list / get / exec SSH hosts         |
| Ed25519/X25519, LWW,         | for AI assistants                   |
| snapshot transports: SFTP,   |                                     |
|   folder, Git, WebDAV,       |                                     |
|   OneDrive, Dropbox, GitHub  |                                     |
| oryxis-oauth  OAuth for a    |                                     |
|   desktop app (PKCE, device) |                                     |
| oryxis-relay (self-host)     |                                     |
+------------------------------+-------------------------------------+
| Terminal                     | Core model types                    |
| oryxis-terminal              | oryxis-core                         |
| alacritty_terminal,          | Connection, Key, Identity,          |
| custom widget + PTY,         | ProxyIdentity, Group, Snippet,      |
| themes + custom themes       | KnownHost, PortForwardRule,         |
|                              | SessionGroup, CloudAccount, ...     |
+--------------------------------------------------------------------+
```

## Crates

| Crate | Purpose |
|-------|---------|
| `oryxis-app` | Iced app: views, themes, i18n, AI chat, SFTP browser, cloud UI, split panes, overlays, keyboard navigation |
| `oryxis-core` | Shared model types: Connection, SshKey, Identity, ProxyIdentity, Group, Snippet, KnownHost, PortForwardRule, SessionGroup, CloudAccount, custom themes, LogEntry |
| `oryxis-terminal` | Terminal widget: alacritty_terminal + custom canvas widget + PTY + themes + URL/IP/path detection |
| `oryxis-ssh` | SSH engine: auto-auth, jump hosts, SOCKS/HTTP/Command proxy, Local/Remote/Dynamic forwarding, SFTP, TOFU, RSA-SHA2 |
| `oryxis-fido2` | FIDO2 token transport with nothing SSH in it: CTAPHID framing, CTAP2 `authenticatorGetAssertion` with PIN/UV auth protocols 1 and 2, and the per-platform ways to reach a token (Windows Hello, raw HID on Windows, Linux and macOS), cancellable from another thread. `oryxis-ssh::sk` frames what it returns as an OpenSSH `sk-*` signature |
| `oryxis-mosh` | mosh carried over an SSH host: the `mosh-server` handover (remote command synthesis with shell quoting, announcement parsing) and the UDP session that follows, driving the `mosh-rs` crate and publishing escape bytes so the pane reads it like any other transport |
| `oryxis-rdp` | embedded RDP client on IronRDP: the connection sequence (TLS; NLA over NTLM or Kerberos, or a Microsoft Entra ID sign-in; the server certificate decided by the caller) over any byte stream (a TCP socket, an SSH channel, a Remote Desktop Gateway), and the session (clipboard, sound, a shared folder, the graphics pipeline with H.264, display resize, reconnection) decoded into the shared tiled surface. Each session runs on a thread of its own. Tested against IronRDP's own server (`test-server/`, outside the workspace) |
| `oryxis-vnc` | embedded VNC client (RFB 3.3 / 3.7 / 3.8): the handshake with the security type the client prefers among the server's, the login, and the session painted into the shared tiled surface, over any byte stream (a TCP socket or an SSH channel), on a thread of its own with the same reconnect rule as RDP. Tested against TigerVNC's Xvnc |
| `oryxis-desktop` | what every embedded remote-desktop session shares with the pane that shows it: the tiled framebuffer (`Surface`), the input the pane sends, the events and the end it hears, the stop and input handles, the certificate decision and the password type, and the H.264 decoder both protocols take (Media Foundation on Windows, Cisco's OpenH264 elsewhere). No protocol and no iced |
| `oryxis-telnet` | Native Telnet engine: RFC 854/855 option negotiation (RFC 1143 state machine), NAWS, terminal-type, charset transcoding, TLS (`telnets`), plus the raw-TCP mode console servers expose serial lines on |
| `oryxis-serial` | Serial console sessions: COM / `/dev/tty*`, configurable baud, framing, flow control, line endings, local echo |
| `oryxis-zmodem` | ZMODEM transfer engine: auto-detects `sz` / `rz` on the byte stream over SSH, Telnet and serial |
| `oryxis-archive` | SFTP archive operations: remote `tar` / `unzip` / `zip` command synthesis with safe quoting (POSIX + Windows), local zip / tar.gz codecs, zip central-directory browsing over ranged reads |
| `oryxis-vault` | Encrypted vault: SQLite + Argon2id + ChaCha20-Poly1305 per-field + session logs / recordings + `.oryxis` export/import; the device store (`device.json`: device-level settings and the registry of vaults) |
| `oryxis-biometric` | Biometric / OS-keyring app unlock: Windows Hello, macOS Touch ID (Keychain user presence), Linux Secret Service |
| `oryxis-sync` | P2P sync engine: QUIC (quinn) + mDNS + STUN + signaling + HTTP relay fallback + Ed25519/X25519 + LWW conflict resolution; the encrypted snapshot every file transport writes, and the cloud transports (`cloud`: a OneDrive or Dropbox app folder, a GitHub repository) with one round and a compare-and-swap per provider |
| `oryxis-oauth` | OAuth for a desktop app with no server of its own: the authorization code with PKCE answered at a loopback port (RFC 8252), the device authorization grant (RFC 8628), and the token requests around them. Knows no provider: the RDP Entra login and the cloud sync transports bring their endpoints |
| `oryxis-relay` | Self-hostable signaling + relay HTTP server (axum + in-memory queues) |
| `oryxis-mcp` | MCP server binary: JSON-RPC 2.0 over stdio, exposes SSH hosts to AI assistants. Distributed as a plugin, not bundled in the OS installers |
| `oryxis-cloud` | Cloud provider abstraction: a `CloudProvider` trait split into discovery (list resources) and transport (open a channel: SSH / SSM / ECS Exec / kubectl exec) |
| `oryxis-cloud-aws` | AWS provider: named profiles, static keys, IAM Identity Center (SSO), EC2 + ECS discovery |
| `oryxis-cloud-gcp` | Google Cloud provider: Compute Engine + GKE discovery driven through the `gcloud` CLI |
| `oryxis-cloud-azure` | Azure provider: VMs + AKS discovery driven through the `az` CLI |
| `oryxis-cloud-aliyun` | Alibaba Cloud provider: ECS + ACK discovery driven through the `aliyun` CLI; ACK kubeconfigs are returned by the API and stored per cluster |
| `oryxis-cloud-tencent` | Tencent Cloud provider: CVM + TKE discovery driven through `tccli`; TKE kubeconfigs are returned by the API and stored per cluster |
| `oryxis-cloud-k8s` | Kubernetes provider: kubeconfig auth, workload discovery and pod shells driven through the `kubectl` CLI |
| `oryxis-cloud-aws-plugin` | AWS provider packaged as a standalone subprocess (JSON-RPC 2.0 over stdio) |
| `oryxis-cloud-gcp-plugin` | Google Cloud provider packaged as a standalone subprocess |
| `oryxis-cloud-azure-plugin` | Azure provider packaged as a standalone subprocess |
| `oryxis-cloud-aliyun-plugin` | Alibaba Cloud provider packaged as a standalone subprocess |
| `oryxis-cloud-tencent-plugin` | Tencent Cloud provider packaged as a standalone subprocess |
| `oryxis-cloud-k8s-plugin` | Kubernetes provider packaged as a standalone subprocess |
| `oryxis-plugin-protocol` | Wire protocol for cloud-provider plugins: line-delimited JSON-RPC 2.0 over stdio |
| `oryxis-plugin-signer` | CLI that signs a plugin binary with the Ed25519 key and computes the SHA-256 the manifest needs |

## Tech stack

| Layer | Technology |
|-------|-----------|
| UI | Iced (wilsonglasser fork, branch `oryxis`, wgpu GPU-accelerated, software-renderer fallback) |
| Icons | Lucide + Codicon (iced_fonts) + brand SVG icons |
| Fonts | Noto Sans (UI, CJK / Hebrew / Thai / Devanagari coverage) + SauceCodePro / Symbols Nerd Font (terminal) |
| Terminal | alacritty_terminal |
| SSH | russh (async, pure Rust, RSA-SHA2) |
| Telnet / Serial / ZMODEM | native Rust engines (`oryxis-telnet`, `oryxis-serial`, `oryxis-zmodem`) |
| Cloud | AWS (EC2/ECS, SSM, EC2 Instance Connect), GCP (`gcloud`), Azure (`az`), Alibaba Cloud (`aliyun`), Tencent Cloud (`tccli`), Kubernetes (`kubectl`), as Ed25519-signed subprocess plugins |
| AI | reqwest + Anthropic / OpenAI-compatible / Gemini APIs |
| MCP | JSON-RPC 2.0 over stdio |
| P2P Sync | quinn (QUIC), mDNS, STUN, HTTP relay fallback, Ed25519/X25519, XChaCha20-Poly1305 |
| Encryption at rest | Argon2id + ChaCha20-Poly1305 |
| Storage | SQLite (rusqlite) |
| Async | Tokio |

## Design notes

- **No Electron, no webview.** The whole UI is a single native binary;
  optional capabilities (cloud providers, MCP server) are downloaded on
  demand as signed subprocess plugins so the core stays small.
- **Secrets are per-field encrypted.** Credentials never live in plaintext
  columns; structural tests enforce it.
- **The vault is the source of truth.** Sync, export and the MCP server all
  read through the same store; nothing bypasses it.
- **Plugins are sandboxed by process.** Cloud providers speak line-delimited
  JSON-RPC 2.0 over stdio and are Ed25519-signature-verified before every
  execution.
