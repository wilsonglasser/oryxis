<p align="center">
  <img src="resources/logo_128.png" width="120" alt="Oryxis logo">
</p>

<h1 align="center">Oryxis</h1>

<p align="center">
  Rust だけで作られたモダンな SSH・リモートデスクトップクライアント。高速、暗号化、ネイティブ。
</p>

<p align="center">
  <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.zh-TW.md">繁體中文</a> | 日本語 | <a href="README.ko.md">한국어</a> | <a href="README.fa.md">فارسی</a> | <a href="README.pt-BR.md">Português (BR)</a>
</p>

<p align="center">
  <a href="https://github.com/wilsonglasser/oryxis/releases/latest"><img src="https://img.shields.io/github/v/release/wilsonglasser/oryxis?color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platforms-linux%20%7C%20macos%20%7C%20windows-blue" alt="Platforms">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License"></a>
  <a href="https://oryxis.app"><img src="https://img.shields.io/badge/website-oryxis.app-3CBBB1" alt="Website"></a>
</p>

<p align="center">
  <img src="resources/screen_1.gif" width="720" alt="Oryxis の動作例：ホストへの接続、スニペットの実行、SFTP ブラウズ">
</p>

> このドキュメントは v0.24.1 以降の英語版 README の翻訳です（2026-12-14 同期）。
> 詳細ドキュメント（[機能ツアー](docs/FEATURES.md)、[アーキテクチャ](docs/ARCHITECTURE.md)）は英語です。

## Oryxis とは？

Oryxis は [Termius](https://termius.com/) のオープンソース代替です。
モダンな UI、認証情報を保存するローカル暗号化ボールトを備えたデスク
トップ SSH クライアントで、クラウドアカウントは一切登場しません。
Electron なし、webview なし、ベンダーサーバーなし。単一のネイティブ
バイナリだけです。

|  | Oryxis | Termius | PuTTY | Tabby |
|--|--------|---------|-------|-------|
| UI スタック | ネイティブ Rust（iced + wgpu） | Electron | ネイティブ | Electron |
| ライセンス | AGPL-3.0、オープンソース | プロプライエタリ | MIT | MIT |
| 認証情報の保存 | ローカル暗号化ボールト | ベンダーのクラウドアカウント | なし | ローカル設定ファイル |
| デバイス同期 | P2P・E2E 暗号化、セルフホスト中継も可 | ベンダークラウド（サブスク） | なし | Tabby Web 経由 |
| SFTP | デュアルペイン GUI **と**対話型コンソール | 有料プラン | CLI のみ | 簡易パネル |
| 価格 | 無料 | 無料枠 + サブスク | 無料 | 無料 |

## インストール

**Windows**

[![Microsoft Store から入手](https://get.microsoft.com/images/ja%20dark.svg)](https://apps.microsoft.com/detail/9NTKPPSHBTG2)

またはターミナルから:

```powershell
winget install WilsonGlasser.Oryxis
# or
scoop install extras/oryxis
```

**macOS**：[Apple Silicon](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) 用または [Intel](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) 用の `.dmg`。

**Debian / Ubuntu**：apt リポジトリからインストールすれば、以後は `apt upgrade` で最新に保たれます。リリースページの `.deb` をインストールしても同じリポジトリが追加されます。

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-archive-keyring.gpg | sudo tee /usr/share/keyrings/oryxis-archive-keyring.gpg >/dev/null
curl -fsSL https://dl.oryxis.app/apt/oryxis.sources | sudo tee /etc/apt/sources.list.d/oryxis.sources >/dev/null
sudo apt update && sudo apt install oryxis
```

**Arch Linux**

```bash
yay -S oryxis-bin
```

**その他の Linux**：下の表にある `.AppImage`（自動で更新されます）または `.tar.gz`。

**直接ダウンロード**：[最新リリース](https://github.com/wilsonglasser/oryxis/releases/latest)から:

| プラットフォーム | アーキテクチャ | ダウンロード |
|----------|-------------|----------|
| Linux | x86_64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.AppImage) |
| Linux | ARM64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.AppImage) |
| macOS | Apple Silicon | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.tar.gz) |
| macOS | Intel | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.tar.gz) |
| Windows | x86_64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-x86_64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-x86_64.exe) · [ポータブル `.zip`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-x86_64.zip) |
| Windows | ARM64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-aarch64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-aarch64.exe) · [ポータブル `.zip`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-aarch64.zip) |

<details>
<summary><b>どの Windows インストーラーを選ぶ？</b>（システム、ユーザー単位、ポータブル）</summary>

- **システム**（`oryxis-setup-*.exe`）：`Program Files` にインストールし、`HKLM` に登録し、UAC が必要です。共有マシン向け、またはすべての Windows ユーザーで一つのインストールを共有する場合に。`winget install` が対象とするのはこのビルドです。
- **ユーザー単位**（`oryxis-user-setup-*.exe`）：`%LOCALAPPDATA%\Programs\Oryxis` にインストールし、`HKCU` に登録します。管理者権限は不要で、更新時に UAC の確認も出ません。制限の厳しいマシン向けです。
- **ポータブル**（`oryxis-windows-*.zip`）：好きな場所に展開して `oryxis.exe` を実行します（下のポータブルモードを参照）。

どちらのインストーラーも `oryxis` と `oryxis-mcp` を `PATH` に追加し、自動アップデーターは選んだ範囲に合ったインストーラーを取得します。Windows バイナリは Authenticode 署名済みです（[コード署名ポリシー](README.md#code-signing-policy)を参照）。

</details>

<details>
<summary><b>ポータブルモード</b>（Windows、Linux、macOS）</summary>

Windows の zip は、すべて（デバイス設定、ボールトの一覧、ボールト、プラグイン、ログ）を `oryxis.exe` の隣に作成する `data` フォルダーに保存するので、フォルダーごと（たとえば USB メモリで）持ち運べ、自動アップデーターは exe をその場で置き換えます。Linux と macOS では、バイナリ、`.AppImage` ファイル、または `Oryxis.app` の隣に `oryxis-data` フォルダーを作成すると同じように動作します。

Oryxis がすでに `%USERPROFILE%\.oryxis` にデータを保存しているコンピューターでは、`data` を自分で作成するまで zip はそちらを使い続けます。いずれの場合も、既存の環境を持ち込むには `.oryxis` の中身をそのフォルダーにコピーしてください（自動では何も移動されません）。別のドライブ（VeraCrypt ボリュームなど）から開いたボールトはその場所に残ります。USB メモリ上のボールトとフォルダーはそのフォルダーからの相対パスで記憶されるので、ドライブ文字が変わっても壊れません。生体認証アンロック、MCP クライアントの設定、`oryxis://` リンクの登録はコンピューターごとのものです。

</details>

<details>
<summary><b>ナイトリービルド</b></summary>

設定で更新チャネルを Nightly に切り替えると、Oryxis は `main` の最新ビルドに更新されます。apt でインストールした場合は、代わりに実行するコマンドを表示します。ナイトリースイートを手動で追加するには:

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-nightly.sources | sudo tee /etc/apt/sources.list.d/oryxis-nightly.sources >/dev/null
```

</details>

### フォントとエンコーディング

UI 言語を日本語に切り替えると、Noto Sans JP フォントが自動でダウン
ロードされます（オンデマンド方式なのでインストーラーのサイズには
影響しません）。ネットワーク機器などのレガシーな装置に接続する場合
は、ホストごとに Shift_JIS や EUC-JP といったエンコーディングを選択
できます。

## ハイライト

GPU で描画する [iced](https://iced.rs) UI を備えたネイティブ Rust の単一バイナリ：Electron なし、webview なし、アカウントなし、テレメトリなし。以下の機能はすべて **[機能ツアー](docs/FEATURES.md)**（英語）に詳しく載っています。

**[接続](docs/FEATURES.md#ssh--connectivity)**

- 多段ジャンプホスト、SOCKS / HTTP / コマンドプロキシ、エージェント転送、`-L` / `-R` / `-D` ポートフォワードに対応した SSH。
- タブまたは分割ペインに埋め込まれる RDP と VNC のデスクトップ。直接でも SSH 踏み台経由でも接続できます（設定 > 機能とプラグイン で有効化）。
- スリープ、Wi-Fi の切り替え、アドレスの変更を乗り越える mosh セッション。手元に追加でインストールするものはありません。
- Telnet（TLS 対応）、シリアルコンソール、生 TCP、ローカルシェル、ZMODEM 転送。
- YubiKey などの FIDO2 キーにネイティブ対応、外部エージェント不要。
- メニュー型踏み台（JumpServer など）向けのログインスクリプト。

**[ターミナル](docs/FEATURES.md#terminal)**

- 分割ペイン、複数ウィンドウ、切り離せるタブを備えた alacritty ベースのエミュレーター。
- 31 種類のターミナルパレット、ホストごとのテーマ、半透明または画像の背景、Nerd Fonts とフォントパック。
- 入力中に候補として出る、ホストごとのコマンド履歴。
- コマンドと待機を順に実行するスニペット、任意のスニペットバー。
- セッション録画、asciinema `.cast` またはテキストにエクスポート。
- CJK のプログラムの表示を揃える、ホストごとの東アジアの文字幅設定。
- アラビア語、ヘブライ語、ペルシア語を読む順に、文字をつなげて表示。

**[ファイル](docs/FEATURES.md#sftp--files)**

- デュアルペイン SFTP：ドラッグ&ドロップ、その場編集、シンボリックリンク、サーバー間コピー。
- シェルのディレクトリに追従する、各 SSH タブの Files サイドバーと `sftp(1)` コンソール。

**[ボールトとプライバシー](docs/FEATURES.md#vault--security)**

- 暗号化ボールト（Argon2id + ChaCha20-Poly1305 によるフィールド単位の暗号化）、生体認証アンロック、自動ロック。
- 複数のボールトを同時に開いて、仕事用と個人用を分けられます。
- 2FA ホスト向けの TOTP コード、`sudo` のパスワード要求で提示される保存済みパスワード。
- プライバシーモード、貼り付けガード、アプリ自身のリクエストをすべて止めるオフラインモード。
- QUIC 上のエンドツーエンド暗号化による [P2P 同期](docs/FEATURES.md#sync)、[セルフホスト](SELF_HOSTING.md)のリレーも任意で利用可能。

**[クラウドと AI](docs/FEATURES.md#cloud-accounts-aws-gcp-azure-alibaba-cloud-tencent-cloud-kubernetes)**

- AWS、Google Cloud、Azure、Alibaba Cloud、Tencent Cloud、Kubernetes のリソース検出と接続。署名付きのオンデマンドプラグインとして提供。
- 自分の API キーで使うタブごとの AI アシスタント（Anthropic、OpenAI、Gemini、または互換 API）。
- Claude Code とほか 6 つのクライアントに対応した [MCP サーバー](docs/FEATURES.md#mcp-server)。root でのコマンドは画面上であなたが承認してから実行されます。

**日常の作業**

- `~/.ssh/config`、PuTTY、KiTTY、WinSCP、mRemoteNG、MobaXterm、SecureCRT、Xshell、FinalShell、Termius、または CSV からのインポート。
- キーボードファースト：クイック接続（Ctrl+K）、どこでも使えるキーボードナビゲーション、Windows Terminal、Tabby、iTerm2 のプリセットを備えた再割り当て可能なキー。
- 任意の[ネットワークツール](docs/FEATURES.md#network-tools)パネル：DNS、ping、traceroute、ポートテスト、HTTP と証明書のチェック、WHOIS、ブロックリスト。
- 右から左に書く言語にも完全対応した [23 言語](docs/FEATURES.md#themes--internationalization)。

その他のガイド（英語）：[tmux](docs/TMUX.md)（tmux でのログと履歴）、[シェルのディレクトリに追従する](docs/CWD.md)、[バックアップと保管場所](docs/BACKUP.md)。

## クイックスタート

1. **初回起動：** マスターパスワードを設定するか、後回しにできます
   （生体認証アンロックとあわせて、あとから設定で有効化できます）。
2. **ホスト追加：** `+ HOST` をクリック、または `user@host` を入力
   （Ctrl+K）して保存せずに接続。別の SSH クライアントからの乗り換え
   なら、インポート一回で保存済みセッションをそのまま持ち込めます。
3. **接続：** ホストカードをクリック。分割ペイン、Files サイドバー、
   SFTP、スニペットはキー一つの距離にあります。
4. **オプション：** RDP と VNC のデスクトップ（設定 > 機能とプラグイン）、AI チャット（設定 > AI）、MCP サーバー（設定 > MCPサーバー、[セットアップガイド](docs/FEATURES.md#mcp-server)）、デバイス間 P2P 同期（設定 > 同期、[セルフホストガイド](SELF_HOSTING.md)）。

質問があれば [FAQ](https://github.com/wilsonglasser/oryxis/discussions/66)
を見るか、[Discussion](https://github.com/wilsonglasser/oryxis/discussions)
を立ててください。

## セキュリティ

すべての機密データはフィールド単位で暗号化して保存され
（Argon2id + ChaCha20-Poly1305）、ホスト鍵は TOFU でピン留め、同期
ペイロードはエンドツーエンド暗号化、プラグインは実行前に Ed25519
署名を検証します。テレメトリは一切ありません。

セキュリティモデルの全体像と脆弱性報告ポリシーは
[SECURITY.md](SECURITY.md) にあります。脆弱性は非公開の経路で報告
してください。

## ロードマップ

Oryxis はおよそ週次で小さくリリースし、機能は準備ができ次第出荷
されます。最新の安定版は **v0.24.1**。履歴は
[CHANGELOG.md](CHANGELOG.md)、インタラクティブなロードマップは
[ロードマップ Discussion](https://github.com/wilsonglasser/oryxis/discussions/67)
にあります。0.15.0 以降に出荷されたもの：分割ペインと SFTP コンソー
ル、オフラインモードとそのバンドル、Alibaba Cloud と Tencent Cloud、
ネットワークツールパネル、ワンクリックのリレーデプロイ、ネイティブ
のセキュリティキー、一つのプロセスでの複数ウィンドウ、一連の
アクションを実行するスニペット、ほかのターミナルのショートカット
プリセット、破損したボールトの再構築、複数のボールト、タブバー
自身の順序で切り替える Ctrl+Tab、入力中に提案されるコマンド履歴、
スニペットバー、カーソルの形状と点滅、そして画面上で承認する MCP
プラグイン経由の sudo、`data` フォルダーを使うポータブルモード、
ボールトを保守するホスト CSV、SFTP のシンボリックリンク、アプリ内の RDP / VNC リモート デスクトップ、apt リポジトリ。進行中の方向性：AI 運用ツールキット。

## コントリビュート

コントリビューション歓迎です。日本語での issue や Discussion も
構いません（メンテナーは翻訳を使って読みます）。コード、コミット
メッセージ、コメントは英語でお願いします。開発環境、品質ゲート、
プロジェクトの規約は [CONTRIBUTING.md](CONTRIBUTING.md) を参照して
ください。

## ライセンス

Copyright (C) 2026 Wilson Glasser。
[AGPL-3.0-or-later](LICENSE) でライセンスされています。誰でも
Oryxis を使用、改変、再配布できますが、改変版をネットワーク越しに
提供する場合は、同じライセンスでソースコードを公開する必要があり
ます。詳細は [NOTICE](NOTICE) を参照してください。

---

<p align="center">
  ターミナルに住む人のために、Rust で作られています。
</p>
