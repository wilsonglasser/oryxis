<p align="center">
  <img src="resources/logo_128.png" width="120" alt="Oryxis logo">
</p>

<h1 align="center">Oryxis</h1>

<p align="center">
  完全以 Rust 打造的現代 SSH 與遠端桌面用戶端。快速、加密、原生。
</p>

<p align="center">
  <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | 繁體中文 | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.fa.md">فارسی</a> | <a href="README.pt-BR.md">Português (BR)</a>
</p>

<p align="center">
  <a href="https://github.com/wilsonglasser/oryxis/releases/latest"><img src="https://img.shields.io/github/v/release/wilsonglasser/oryxis?color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platforms-linux%20%7C%20macos%20%7C%20windows-blue" alt="Platforms">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License"></a>
  <a href="https://oryxis.app"><img src="https://img.shields.io/badge/website-oryxis.app-3CBBB1" alt="Website"></a>
</p>

<p align="center">
  <img src="resources/screen_1.gif" width="720" alt="Oryxis 實際操作：連線主機、執行程式碼片段、瀏覽 SFTP">
</p>

> 本文件譯自 v0.24.1 之後的英文 README（2026-12-14 同步），採用台灣慣用詞彙。
> 詳細文件（[功能總覽](docs/FEATURES.md)、[架構說明](docs/ARCHITECTURE.md)）為英文。

## Oryxis 是什麼？

Oryxis 是 [Termius](https://termius.com/) 的開源替代品：一款桌面 SSH
用戶端，擁有現代化介面與保存憑證的本機加密保險庫，整個流程沒有任何
雲端帳號。沒有 Electron、沒有 webview、沒有廠商伺服器，只有一個原生
二進位檔。

|  | Oryxis | Termius | PuTTY | Tabby |
|--|--------|---------|-------|-------|
| 介面技術 | 原生 Rust（iced + wgpu） | Electron | 原生 | Electron |
| 授權條款 | AGPL-3.0，開源 | 專有 | MIT | MIT |
| 憑證儲存 | 本機加密保險庫 | 廠商雲端帳號 | 無 | 本機設定檔 |
| 多裝置同步 | P2P 端對端加密，可自架中繼 | 廠商雲端（訂閱制） | 無 | 透過 Tabby Web |
| SFTP | 雙欄圖形介面**與**互動式主控台 | 付費方案 | 僅命令列 | 基本面板 |
| 價格 | 免費 | 免費版 + 訂閱 | 免費 | 免費 |

## 安裝

**Windows**

[![從 Microsoft Store 取得](https://get.microsoft.com/images/zh-tw%20dark.svg)](https://apps.microsoft.com/detail/9NTKPPSHBTG2)

或使用終端機：

```powershell
winget install WilsonGlasser.Oryxis
# or
scoop install extras/oryxis
```

**macOS**：[Apple Silicon](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) 或 [Intel](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) 的 `.dmg`。

**Debian / Ubuntu**：從 apt 套件庫安裝，之後 `apt upgrade` 就會保持最新。從發布頁安裝 `.deb` 時也會加入同一個套件庫。

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-archive-keyring.gpg | sudo tee /usr/share/keyrings/oryxis-archive-keyring.gpg >/dev/null
curl -fsSL https://dl.oryxis.app/apt/oryxis.sources | sudo tee /etc/apt/sources.list.d/oryxis.sources >/dev/null
sudo apt update && sudo apt install oryxis
```

**Arch Linux**

```bash
yay -S oryxis-bin
```

**其他 Linux**：下表中的 `.AppImage`（會自行更新）或 `.tar.gz`。

**直接下載**：取自[最新版本](https://github.com/wilsonglasser/oryxis/releases/latest)：

| 平台 | 架構 | 下載 |
|----------|-------------|----------|
| Linux | x86_64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.AppImage) |
| Linux | ARM64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.AppImage) |
| macOS | Apple Silicon | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.tar.gz) |
| macOS | Intel | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.tar.gz) |
| Windows | x86_64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-x86_64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-x86_64.exe) · [`.zip` 可攜版](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-x86_64.zip) |
| Windows | ARM64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-aarch64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-aarch64.exe) · [`.zip` 可攜版](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-aarch64.zip) |

<details>
<summary><b>該選哪個 Windows 安裝程式？</b>（系統層級、使用者層級或可攜版）</summary>

- **系統層級**（`oryxis-setup-*.exe`）：安裝到 `Program Files`，註冊於 `HKLM`，需要 UAC。適合共用的電腦，或所有 Windows 使用者共用同一份安裝的情況。`winget install` 安裝的就是這個版本。
- **使用者層級**（`oryxis-user-setup-*.exe`）：安裝到 `%LOCALAPPDATA%\Programs\Oryxis`，註冊於 `HKCU`，不需要系統管理員權限，更新時也不會跳出 UAC 提示。適合權限受限的電腦。
- **可攜版**（`oryxis-windows-*.zip`）：解壓縮到任何地方，執行 `oryxis.exe` 即可（見下方的可攜模式）。

兩種安裝程式都會把 `oryxis` 與 `oryxis-mcp` 加入 `PATH`，自動更新程式會下載與你所選安裝範圍相符的安裝程式。Windows 二進位檔已完成 Authenticode 簽章（見英文的[程式碼簽章政策](README.md#code-signing-policy)）。

</details>

<details>
<summary><b>可攜模式</b>（Windows、Linux、macOS）</summary>

Windows 的 zip 會把一切（裝置設定、保險庫清單、保險庫、外掛、記錄）放進它在 `oryxis.exe` 旁建立的 `data` 資料夾，因此整個資料夾可以隨身帶著走，例如放在 USB 隨身碟上，自動更新程式也會就地替換 exe。在 Linux 和 macOS 上，於執行檔、`.AppImage` 檔或 `Oryxis.app` 旁建立 `oryxis-data` 資料夾，效果相同。

如果這台電腦上的 Oryxis 已經把資料放在 `%USERPROFILE%\.oryxis`，zip 版會繼續使用那裡，直到你自行建立 `data` 為止。不論哪種情況，把 `.oryxis` 的內容複製到該資料夾，就能帶上現有的設定（程式不會替你搬移任何東西）。從其他磁碟機開啟的保險庫（例如 VeraCrypt 磁碟區）會留在原處；USB 隨身碟本身上的保險庫與資料夾會以相對於該資料夾的路徑記住，因此換了磁碟機代號也不會失效。生物辨識解鎖、MCP 用戶端設定與 `oryxis://` 連結註冊則屬於每台電腦各自所有。

</details>

<details>
<summary><b>Nightly 版本</b></summary>

在設定中把更新頻道切換為 Nightly，Oryxis 就會更新到 `main` 的最新建置。若是透過 apt 安裝，則會改為顯示要執行的指令；若要手動加入 nightly 套件庫：

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-nightly.sources | sudo tee /etc/apt/sources.list.d/oryxis-nightly.sources >/dev/null
```

</details>

### 字型與編碼

首次將介面語言切換為繁體中文時，會自動下載 Noto Sans TC 字型
（按需下載，不會增加安裝程式的體積）。連線舊式裝置（網路設備、
工控主機等）時，可在主機編輯器中為個別主機選擇 Big5 等傳統編碼。

介面的繁體中文翻譯以台灣慣用詞彙撰寫（伺服器、檔案、網路、連接埠），
而不是簡體字的機械轉換。

## 亮點

原生 Rust 搭配 GPU 繪製的 [iced](https://iced.rs) 介面，單一二進位檔：沒有 Electron、沒有 webview、沒有帳號、沒有遙測。以下所有內容的完整清單見英文的 **[功能總覽](docs/FEATURES.md)**。

**[連線](docs/FEATURES.md#ssh--connectivity)**

- SSH，支援多層跳板鏈、SOCKS / HTTP / 命令代理、Agent 轉發與 `-L` / `-R` / `-D` 連接埠轉送。
- RDP 與 VNC 遠端桌面內嵌在分頁或分割窗格中，可直連或透過 SSH 跳板主機（在設定 > 功能與外掛程式中開啟）。
- mosh 工作階段，能撐過睡眠、換了 Wi-Fi 與換了位址，本機不必額外安裝任何東西。
- Telnet（支援 TLS）、序列埠主控台、純 TCP、本機 Shell 與 ZMODEM 傳輸。
- 原生支援 YubiKey 與其他 FIDO2 金鑰，不經任何外部代理程式。
- 給選單式跳板機（JumpServer 等）用的登入指令碼。

**[終端機](docs/FEATURES.md#terminal)**

- 以 alacritty 為基礎的模擬器，支援分割窗格、多個視窗，分頁還能撕離。
- 31 種終端機配色、依主機套用主題、半透明或圖片背景、Nerd 字型與字型包。
- 依主機保存的指令歷史，在你輸入時提供建議。
- 能依序執行一連串指令與等待的程式碼片段，可搭配選用的片段列。
- 工作階段錄製，可匯出為 asciinema `.cast` 或純文字。
- 依主機設定的東亞歧義寬度，讓 CJK 程式對得整齊。
- 阿拉伯文、希伯來文和波斯文依閱讀順序顯示，字母連寫。

**[檔案](docs/FEATURES.md#sftp--files)**

- 雙欄 SFTP：拖放、就地編輯、符號連結、伺服器對伺服器複製。
- 每個 SSH 分頁都有跟隨 Shell 目錄的檔案側欄，另有 `sftp(1)` 主控台。

**[保險庫與隱私](docs/FEATURES.md#vault--security)**

- 加密保險庫（Argon2id + ChaCha20-Poly1305 欄位級加密）、生物辨識解鎖與自動鎖定。
- 可同時開啟多個保險庫，把工作與個人分開。
- 兩步驟驗證主機的 TOTP 驗證碼，以及在 `sudo` 提示時提供保險庫中的密碼。
- 隱私模式、貼上防護，以及讓程式不再自行發出任何請求的離線模式。
- 基於 QUIC 的 [P2P 同步](docs/FEATURES.md#sync)，端對端加密，可選用[自架](SELF_HOSTING.md)中繼。

**[雲端與 AI](docs/FEATURES.md#cloud-accounts-aws-gcp-azure-alibaba-cloud-tencent-cloud-kubernetes)**

- AWS、Google Cloud、Azure、阿里雲、騰訊雲與 Kubernetes 的資源探索與連線，以簽章外掛按需下載。
- 每個分頁的 AI 助手，自備金鑰（Anthropic、OpenAI、Gemini 或相容服務）。
- 給 Claude Code 與另外六種用戶端使用的 [MCP 伺服器](docs/FEATURES.md#mcp-server)；以 root 身分執行的指令一定先在畫面上取得你的核准。

**日常**

- 從 `~/.ssh/config`、PuTTY、KiTTY、WinSCP、mRemoteNG、MobaXterm、SecureCRT、Xshell、FinalShell、Termius 或 CSV 匯入。
- 鍵盤優先：快速連線（Ctrl+K）、處處可用的鍵盤導覽、可重新綁定的按鍵，並提供 Windows Terminal、Tabby 與 iTerm2 的預設組。
- 可選的[網路工具](docs/FEATURES.md#network-tools)面板：DNS、ping、路由追蹤、連接埠測試、HTTP 與憑證檢查、WHOIS、封鎖清單。
- [23 種語言](docs/FEATURES.md#themes--internationalization)，完整支援由右至左的書寫方向。

更多指南（英文）：[tmux](docs/TMUX.md)（tmux 下的日誌與歷史）、[跟隨 shell 的目錄](docs/CWD.md)、[備份與存放位置](docs/BACKUP.md)。

## 快速上手

1. **首次啟動**：設定主密碼，或先跳過（之後可在設定中開啟，並啟用
   生物辨識解鎖）。
2. **新增主機**：點擊 `+ HOST`，或直接輸入 `user@host`（Ctrl+K）
   免儲存連線。從其他 SSH 用戶端過來？一次匯入就能把它儲存的
   工作階段搬過來。
3. **連線**：點擊主機卡片。分割窗格、檔案側欄、SFTP 和程式碼片段
   都只有一個按鍵的距離。
4. **可選擴充**：RDP 與 VNC 遠端桌面（設定 > 功能與外掛程式）、AI 聊天（設定 > AI）、MCP 伺服器（設定 > MCP 伺服器，[設定指南](docs/FEATURES.md#mcp-server)）、裝置間 P2P 同步（設定 > 同步，[自架指南](SELF_HOSTING.md)）。

有問題？看看 [FAQ](https://github.com/wilsonglasser/oryxis/discussions/66)，
或發起[討論](https://github.com/wilsonglasser/oryxis/discussions)。

## 安全性

所有敏感資料均以欄位級加密儲存（Argon2id + ChaCha20-Poly1305），主機
金鑰採 TOFU 釘選，同步資料端對端加密，外掛在執行前經過 Ed25519 簽章
驗證，而且沒有任何遙測。

完整的安全模型與弱點揭露政策見 [SECURITY.md](SECURITY.md)。請透過
私密管道回報安全弱點。

## 開發藍圖

Oryxis 以大約每週一次的節奏持續發布，功能就緒即上線。最新穩定版為
**v0.24.1**；完整歷史見 [CHANGELOG.md](CHANGELOG.md)，互動式藍圖見
[藍圖討論](https://github.com/wilsonglasser/oryxis/discussions/67)。
自 0.15.0 以來已推出：分割窗格與 SFTP 主控台、離線模式及其離線套件、
阿里雲與騰訊雲、網路工具面板、一鍵部署中繼、原生安全金鑰、單一程序
內的多個視窗、能依序執行一連串動作的程式碼片段、取自其他終端機的
快速鍵預設組、損毀保險庫的重建、多個保險庫、可依分頁列本身順序切換的
Ctrl+Tab、在輸入時提供建議的指令歷史、片段列、游標形狀與閃爍，以及
經畫面核准後透過 MCP 外掛執行的 sudo、帶有 `data` 資料夾的可攜模式、
能維護保險庫的主機 CSV、SFTP 中的符號連結、內嵌的 RDP 與 VNC 遠端桌面，以及 apt 套件庫。正在推進的方向是 AI 維運工具組。

## 參與貢獻

歡迎貢獻。**可以直接用中文開 issue 或參與討論**，維護者會閱讀並盡力
回覆；程式碼、commit 訊息與程式註解請使用英文。開發環境、品質門檻與
專案慣例見 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 授權條款

Copyright (C) 2026 Wilson Glasser。依
[AGPL-3.0-or-later](LICENSE) 授權發布：任何人都可以使用、修改與散布
Oryxis，但透過網路提供的修改版本必須以相同授權公開其原始碼。詳見
[NOTICE](NOTICE)。

---

<p align="center">
  以 Rust 打造，獻給以終端機為家的人。
</p>
