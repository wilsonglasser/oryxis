<p align="center">
  <img src="resources/logo_128.png" width="120" alt="Oryxis logo">
</p>

<h1 align="center">Oryxis</h1>

<p align="center">
  完全使用 Rust 构建的现代 SSH 与远程桌面客户端。快速、加密、原生。
</p>

<p align="center">
  <a href="README.md">English</a> | 简体中文 | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.fa.md">فارسی</a> | <a href="README.pt-BR.md">Português (BR)</a>
</p>

<p align="center">
  <a href="https://github.com/wilsonglasser/oryxis/releases/latest"><img src="https://img.shields.io/github/v/release/wilsonglasser/oryxis?color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platforms-linux%20%7C%20macos%20%7C%20windows-blue" alt="Platforms">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License"></a>
  <a href="https://oryxis.app"><img src="https://img.shields.io/badge/website-oryxis.app-3CBBB1" alt="Website"></a>
</p>

<p align="center">
  <img src="resources/screen_1.gif" width="720" alt="Oryxis 演示：连接主机、运行代码片段、浏览 SFTP">
</p>

> 本文档基于 v0.24.1 之后的英文 README 翻译（2026-12-14 同步）。
> 详细文档（[功能一览](docs/FEATURES.md)、[架构说明](docs/ARCHITECTURE.md)）为英文。

## Oryxis 是什么？

Oryxis 是 [Termius](https://termius.com/) 的开源替代品：一款桌面 SSH
客户端，拥有现代化界面和本地加密保险库来保存凭据，全程没有任何云账号。
没有 Electron、没有 webview、没有厂商服务器，只有一个原生二进制文件。

|  | Oryxis | Termius | PuTTY | Tabby |
|--|--------|---------|-------|-------|
| 界面技术栈 | 原生 Rust（iced + wgpu） | Electron | 原生 | Electron |
| 许可证 | AGPL-3.0，开源 | 专有 | MIT | MIT |
| 凭据存储 | 本地加密保险库 | 厂商云账号 | 无 | 本地配置文件 |
| 多设备同步 | P2P 端到端加密，可自建中继 | 厂商云（订阅） | 无 | 通过 Tabby Web |
| SFTP | 双栏图形界面**和**交互式控制台 | 付费版 | 仅命令行 | 基础面板 |
| 价格 | 免费 | 免费版 + 订阅 | 免费 | 免费 |

## 安装

**Windows**

[![从 Microsoft Store 获取](https://get.microsoft.com/images/zh-cn%20dark.svg)](https://apps.microsoft.com/detail/9NTKPPSHBTG2)

或使用终端：

```powershell
winget install WilsonGlasser.Oryxis
# or
scoop install extras/oryxis
```

**macOS**：[Apple Silicon](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) 或 [Intel](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) 版 `.dmg`。

**Debian / Ubuntu**：通过 apt 软件源安装，之后 `apt upgrade` 会保持更新。从发布页安装 `.deb` 也会添加同一个软件源。

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-archive-keyring.gpg | sudo tee /usr/share/keyrings/oryxis-archive-keyring.gpg >/dev/null
curl -fsSL https://dl.oryxis.app/apt/oryxis.sources | sudo tee /etc/apt/sources.list.d/oryxis.sources >/dev/null
sudo apt update && sudo apt install oryxis
```

**Arch Linux**

```bash
yay -S oryxis-bin
```

**其他 Linux**：使用 `.AppImage`（可自行更新）或下表中的 `.tar.gz`。

**直接下载**，来自[最新版本页](https://github.com/wilsonglasser/oryxis/releases/latest)：

| 平台 | 架构 | 下载 |
|----------|-------------|----------|
| Linux | x86_64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.AppImage) |
| Linux | ARM64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.AppImage) |
| macOS | Apple Silicon | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.tar.gz) |
| macOS | Intel | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.tar.gz) |
| Windows | x86_64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-x86_64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-x86_64.exe) · [`.zip` 便携版](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-x86_64.zip) |
| Windows | ARM64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-aarch64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-aarch64.exe) · [`.zip` 便携版](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-aarch64.zip) |

<details>
<summary><b>选择哪个 Windows 安装器？</b>（系统级、用户级或便携版）</summary>

- **系统级**（`oryxis-setup-*.exe`）：安装到 `Program Files`，注册在 `HKLM` 下，需要 UAC。适用于共享机器，或希望所有 Windows 用户共用同一份安装的情况。`winget install` 安装的就是这个版本。
- **用户级**（`oryxis-user-setup-*.exe`）：安装到 `%LOCALAPPDATA%\Programs\Oryxis`，注册在 `HKCU` 下，无需管理员权限，更新时也不会弹出 UAC 提示。适用于权限受限的机器。
- **便携版**（`oryxis-windows-*.zip`）：解压到任意位置并运行 `oryxis.exe`（见下方的便携模式）。

两种安装器都会把 `oryxis` 和 `oryxis-mcp` 加入 `PATH`，自动更新程序会下载与你所选安装范围相匹配的安装器。Windows 二进制已进行 Authenticode 签名（见[代码签名政策](README.md#code-signing-policy)）。

</details>

<details>
<summary><b>便携模式</b>（Windows、Linux、macOS）</summary>

Windows 的 zip 版会把全部内容（设备设置、保险库列表、各个保险库、插件、日志）保存在它于 `oryxis.exe` 旁创建的 `data` 文件夹中，因此这个文件夹可以随程序一起带走，比如放在 U 盘上，自动更新程序也会原地替换 exe。在 Linux 与 macOS 上，在二进制文件、`.AppImage` 文件或 `Oryxis.app` 旁创建 `oryxis-data` 文件夹，效果相同。

如果这台电脑上的 Oryxis 已经把数据保存在 `%USERPROFILE%\.oryxis`，zip 版会继续使用那里，直到你自己创建 `data` 文件夹。无论哪种情况，要带上已有的配置，就把 `.oryxis` 的内容复制到该文件夹中（不会替你移动任何东西）。从其他驱动器打开的保险库（例如 VeraCrypt 卷）保持原位；U 盘本身上的保险库和文件夹会以相对于该文件夹的路径记住，因此换了盘符也不会失效。生物识别解锁、MCP 客户端配置和 `oryxis://` 链接注册属于每台电脑各自所有。

</details>

<details>
<summary><b>Nightly 构建</b></summary>

在设置中把更新通道切换为每夜版（Nightly），Oryxis 就会更新到 `main` 的最新构建。通过 apt 安装时，它会改为显示需要运行的命令；要手动添加 nightly 套件：

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-nightly.sources | sudo tee /etc/apt/sources.list.d/oryxis-nightly.sources >/dev/null
```

</details>

### 中国大陆网络说明

在无法顺畅访问 GitHub 的网络环境下，Oryxis 内置了下载镜像支持：

- **自动模式（默认）**：中日韩字体、插件和应用更新会先尝试 GitHub，
  无法访问时自动回退到项目镜像 `dl-cn.oryxis.app`（腾讯 EdgeOne
  加速，与三大运营商直连）。无需任何配置。
- **自定义镜像**：在 设置 > 高级 > 下载镜像 中选择"自定义镜像"，
  可以填入任何 ghproxy 前缀代理，例如 `https://gh-proxy.com` 或
  `https://ghfast.top`，并用"测试"按钮验证连通性。
- 所有下载内容均经过 SHA-256 或 Ed25519 签名校验，镜像本身无需被信任。

首次把界面语言切换为简体中文时会自动下载 Noto Sans SC 字体（走同样的
镜像逻辑）。连接旧设备时可在主机编辑器中按主机选择 GBK / GB18030 /
Big5 编码。

## 亮点

原生 Rust，配合 GPU 渲染的 [iced](https://iced.rs) 界面，单一二进制：没有 Electron、没有 webview、没有账号、没有遥测。下面列出的内容在英文**[功能一览](docs/FEATURES.md)**中都有完整介绍。

**[连接](docs/FEATURES.md#ssh--connectivity)**

- SSH，支持多级跳板机、SOCKS / HTTP / 命令代理、Agent 转发以及 `-L` / `-R` / `-D` 端口转发。
- RDP 与 VNC 远程桌面，内嵌在标签页或分屏窗格中，可直连或经 SSH 跳板机（在 设置 > 功能与插件 中开启）。
- mosh 会话能挺过休眠、切换 Wi-Fi 与更换地址，本机无需额外安装任何东西。
- Telnet（支持 TLS）、串口控制台、裸 TCP、本地 Shell 与 ZMODEM 传输。
- 原生支持 YubiKey 及其他 FIDO2 密钥，无需外部 Agent。
- 面向菜单式堡垒机（JumpServer 等）的登录脚本。

**[终端](docs/FEATURES.md#terminal)**

- 基于 alacritty 的仿真器，支持分屏、多窗口，标签页可拖出分离。
- 31 套终端配色、按主机主题、半透明或图片背景、Nerd 字体与字体包。
- 输入时即可提示的命令历史，按主机区分。
- 能按顺序运行命令与等待的代码片段，可选片段栏。
- 会话录制，可导出为 asciinema `.cast` 或文本。
- 按主机设置的东亚宽度，让 CJK 程序对齐。
- 阿拉伯文、希伯来文和波斯文按阅读顺序显示，字母连写。

**[文件](docs/FEATURES.md#sftp--files)**

- 双栏 SFTP：拖放、原位编辑、符号链接、服务器到服务器复制。
- 每个 SSH 标签页都有跟随 Shell 目录的文件侧栏，另有 `sftp(1)` 控制台。

**[保险库与隐私](docs/FEATURES.md#vault--security)**

- 加密保险库（Argon2id + ChaCha20-Poly1305 字段级加密）、生物识别解锁与自动锁定。
- 可同时打开多个保险库，让工作与个人互不混杂。
- 为两步验证主机提供 TOTP 验证码，并在 `sudo` 提示处提供已保存的密码。
- 隐私模式、粘贴保护，以及让应用不再自行发起任何请求的离线模式。
- 基于 QUIC 的 [P2P 同步](docs/FEATURES.md#sync)，端到端加密，可选[自建](SELF_HOSTING.md)中继。

**[云与 AI](docs/FEATURES.md#cloud-accounts-aws-gcp-azure-alibaba-cloud-tencent-cloud-kubernetes)**

- AWS、Google Cloud、Azure、阿里云、腾讯云与 Kubernetes 的资源发现和连接，以签名插件按需下载。
- 每个标签页的 AI 助手，自带密钥（Anthropic、OpenAI、Gemini 或兼容服务）。
- 面向 Claude Code 及另外六款客户端的 [MCP 服务器](docs/FEATURES.md#mcp-server)；以 root 身份运行的命令只有在你于屏幕上批准之后才会执行。

**日常**

- 从 `~/.ssh/config`、PuTTY、KiTTY、WinSCP、mRemoteNG、MobaXterm、SecureCRT、Xshell、FinalShell、Termius 或 CSV 导入。
- 键盘优先：快速连接（Ctrl+K）、处处可用的键盘导航、可重绑定的快捷键，并提供 Windows Terminal、Tabby 与 iTerm2 预设。
- 可选的[网络工具](docs/FEATURES.md#network-tools)面板：DNS、ping、traceroute、端口测试、HTTP 与证书检查、WHOIS、黑名单查询。
- [23 种语言](docs/FEATURES.md#themes--internationalization)，完整支持从右到左书写。

更多指南（英文）：[tmux](docs/TMUX.md)（tmux 下的日志与命令历史）、[跟随 shell 的目录](docs/CWD.md)、[备份与存放位置](docs/BACKUP.md)。

## 快速上手

1. **首次启动**：设置主密码，或先跳过（之后可在设置中开启，并启用
   生物识别解锁）。
2. **添加主机**：点击 `+ HOST`，或直接输入 `user@host`（Ctrl+K）
   免保存连接。从别的 SSH 客户端过来？一次导入就能把它保存的会话
   搬过来。
3. **连接**：点击主机卡片。分屏、文件侧栏、SFTP 和代码片段都只有
   一个按键的距离。
4. **可选扩展**：RDP 与 VNC 远程桌面（设置 > 功能与插件）、AI 聊天（设置 > AI）、MCP 服务器（设置 > MCP 服务器，[配置指南](docs/FEATURES.md#mcp-server)）、设备间 P2P 同步（设置 > 同步，[自建指南](SELF_HOSTING.md)）。

有问题？看看 [FAQ](https://github.com/wilsonglasser/oryxis/discussions/66)
（含中文板块），或发起
[讨论](https://github.com/wilsonglasser/oryxis/discussions)。

## 安全

所有敏感数据均以字段级加密存储（Argon2id + ChaCha20-Poly1305），主机
密钥采用 TOFU 固定，同步载荷端到端加密，插件在执行前经过 Ed25519 签名
校验，并且没有任何遥测。

完整的安全模型与漏洞披露政策见 [SECURITY.md](SECURITY.md)。请通过私密
渠道报告安全漏洞。

## 路线图

Oryxis 以大约每周一次的节奏持续发布，功能就绪即上线。最新稳定版为
**v0.24.1**；完整历史见 [CHANGELOG.md](CHANGELOG.md)，交互式路线图见
[路线图讨论](https://github.com/wilsonglasser/oryxis/discussions/67)。
自 0.15.0 以来已发布：分屏与 SFTP 控制台、离线模式及其离线包、阿里云
与腾讯云、网络工具面板、一键部署中继、原生安全密钥、同一进程内的
多个窗口、能运行一系列动作的代码片段、来自其他终端的快捷键预设、
损坏保险库的重建、多保险库、按标签栏自身顺序切换的 Ctrl+Tab、输入时
即可提示的命令历史、片段栏、光标形状与闪烁，以及经由 MCP 插件、在屏幕
上批准后才执行的 sudo、带 `data` 文件夹的便携模式、能维护保险库的
主机 CSV、SFTP 中的符号链接、内嵌的 RDP 与 VNC 远程桌面，以及 apt 软件源。正在推进的方向是 AI 运维工具包。

## 参与贡献

欢迎贡献。**可以直接用中文提 issue 或参与讨论**，维护者会阅读并尽力
回复；代码、提交信息与代码注释保持英文。开发环境、质量门槛与项目约定
见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 许可证

Copyright (C) 2026 Wilson Glasser。基于
[AGPL-3.0-or-later](LICENSE) 许可发布：任何人都可以使用、修改和分发
Oryxis，但通过网络提供的修改版本必须以相同许可证公开其源代码。详见
[NOTICE](NOTICE)。

---

<p align="center">
  用 Rust 构建，献给以终端为家的人。
</p>
