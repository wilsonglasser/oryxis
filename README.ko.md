<p align="center">
  <img src="resources/logo_128.png" width="120" alt="Oryxis logo">
</p>

<h1 align="center">Oryxis</h1>

<p align="center">
  전부 Rust로 만든 모던 SSH 및 원격 데스크톱 클라이언트. 빠르고, 암호화되고, 네이티브.
</p>

<p align="center">
  <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | 한국어 | <a href="README.fa.md">فارسی</a> | <a href="README.pt-BR.md">Português (BR)</a>
</p>

<p align="center">
  <a href="https://github.com/wilsonglasser/oryxis/releases/latest"><img src="https://img.shields.io/github/v/release/wilsonglasser/oryxis?color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platforms-linux%20%7C%20macos%20%7C%20windows-blue" alt="Platforms">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License"></a>
  <a href="https://oryxis.app"><img src="https://img.shields.io/badge/website-oryxis.app-3CBBB1" alt="Website"></a>
</p>

<p align="center">
  <img src="resources/screen_1.gif" width="720" alt="Oryxis 시연: 호스트 접속, 스니펫 실행, SFTP 탐색">
</p>

> 이 문서는 v0.24.1 이후의 영어 README를 번역한 것입니다(2026-12-14 동기화).
> 상세 문서([기능 소개](docs/FEATURES.md), [아키텍처](docs/ARCHITECTURE.md))는 영어로 제공됩니다.

## Oryxis란?

Oryxis는 [Termius](https://termius.com/)의 오픈 소스 대안입니다.
모던한 UI와 자격 증명을 보관하는 로컬 암호화 볼트를 갖춘 데스크톱
SSH 클라이언트이며, 그 어디에도 클라우드 계정이 끼어들지 않습니다.
Electron 없음, webview 없음, 벤더 서버 없음. 네이티브 바이너리
하나뿐입니다.

|  | Oryxis | Termius | PuTTY | Tabby |
|--|--------|---------|-------|-------|
| UI 스택 | 네이티브 Rust(iced + wgpu) | Electron | 네이티브 | Electron |
| 라이선스 | AGPL-3.0, 오픈 소스 | 독점 | MIT | MIT |
| 자격 증명 저장 | 로컬 암호화 볼트 | 벤더 클라우드 계정 | 없음 | 로컬 설정 파일 |
| 기기 동기화 | P2P 종단간 암호화, 셀프 호스팅 릴레이 지원 | 벤더 클라우드(구독) | 없음 | Tabby Web 경유 |
| SFTP | 듀얼 패널 GUI **및** 대화형 콘솔 | 유료 플랜 | CLI만 | 기본 패널 |
| 가격 | 무료 | 무료 티어 + 구독 | 무료 | 무료 |

## 설치

**Windows**

[![Microsoft Store에서 다운로드](https://get.microsoft.com/images/ko%20dark.svg)](https://apps.microsoft.com/detail/9NTKPPSHBTG2)

또는 터미널에서:

```powershell
winget install WilsonGlasser.Oryxis
# or
scoop install extras/oryxis
```

**macOS**: [Apple Silicon](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) 또는 [Intel](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg)용 `.dmg`.

**Debian / Ubuntu**: apt 저장소에서 설치하므로 `apt upgrade`로 계속 최신 상태를 유지합니다. 릴리스 페이지의 `.deb`를 설치해도 같은 저장소가 추가됩니다.

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-archive-keyring.gpg | sudo tee /usr/share/keyrings/oryxis-archive-keyring.gpg >/dev/null
curl -fsSL https://dl.oryxis.app/apt/oryxis.sources | sudo tee /etc/apt/sources.list.d/oryxis.sources >/dev/null
sudo apt update && sudo apt install oryxis
```

**Arch Linux**

```bash
yay -S oryxis-bin
```

**기타 Linux**: `.AppImage`(스스로 업데이트됩니다) 또는 아래 표의 `.tar.gz`.

**직접 다운로드**: [최신 릴리스](https://github.com/wilsonglasser/oryxis/releases/latest)에서 받을 수 있습니다.

| 플랫폼 | 아키텍처 | 다운로드 |
|----------|-------------|----------|
| Linux | x86_64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.AppImage) |
| Linux | ARM64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.AppImage) |
| macOS | Apple Silicon | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.tar.gz) |
| macOS | Intel | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.tar.gz) |
| Windows | x86_64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-x86_64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-x86_64.exe) · [`.zip` 포터블](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-x86_64.zip) |
| Windows | ARM64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-aarch64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-aarch64.exe) · [`.zip` 포터블](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-aarch64.zip) |

<details>
<summary><b>어떤 Windows 설치 프로그램을 고를까요?</b> (시스템, 사용자 단위 또는 포터블)</summary>

- **시스템** (`oryxis-setup-*.exe`): `Program Files`에 설치되고 `HKLM`에 등록되며 UAC가 필요합니다. 공용 컴퓨터이거나 모든 Windows 사용자가 설치를 공유해야 할 때 씁니다. `winget install`이 설치하는 빌드가 이것입니다.
- **사용자 단위** (`oryxis-user-setup-*.exe`): `%LOCALAPPDATA%\Programs\Oryxis`에 설치되고 `HKCU`에 등록되며, 관리자 권한이 필요 없고 업데이트 때 UAC 프롬프트도 뜨지 않습니다. 권한이 제한된 컴퓨터에 알맞습니다.
- **포터블** (`oryxis-windows-*.zip`): 아무 곳에나 압축을 풀고 `oryxis.exe`를 실행합니다(아래 포터블 모드 참고).

두 설치 프로그램 모두 `oryxis`와 `oryxis-mcp`를 `PATH`에 등록하며, 자동 업데이터는 선택한 설치 범위에 맞는 설치 프로그램을 받아 옵니다. Windows 바이너리는 Authenticode 서명이 되어 있습니다([코드 서명 정책](README.md#code-signing-policy) 참고).

</details>

<details>
<summary><b>포터블 모드</b> (Windows, Linux, macOS)</summary>

Windows zip은 모든 것(기기 설정, 볼트 목록, 볼트, 플러그인, 로그)을 `oryxis.exe` 옆에 만드는 `data` 폴더에 보관하므로, 이를테면 USB 키에 담아 폴더째 들고 다닐 수 있고, 자동 업데이터는 exe를 그 자리에서 교체합니다. Linux와 macOS에서는 바이너리, `.AppImage` 파일 또는 `Oryxis.app` 옆에 `oryxis-data` 폴더를 만들면 똑같이 동작합니다.

Oryxis가 이미 `%USERPROFILE%\.oryxis`에 데이터를 보관하고 있는 컴퓨터에서는, `data`를 직접 만들기 전까지 zip도 그곳을 계속 씁니다. 어느 쪽이든 기존 설정을 가져오려면 `.oryxis`의 내용을 그 폴더에 복사하세요(자동으로 옮겨 주지는 않습니다). 다른 드라이브(VeraCrypt 볼륨 등)에서 연 볼트는 원래 자리에 그대로 있고, USB 키 자체에 있는 볼트와 폴더는 그 폴더 기준의 상대 경로로 기억되므로 드라이브 문자가 바뀌어도 깨지지 않습니다. 생체 인식 잠금 해제, MCP 클라이언트 설정, `oryxis://` 링크 등록은 컴퓨터마다 따로입니다.

</details>

<details>
<summary><b>나이틀리 빌드</b></summary>

설정에서 업데이트 채널을 Nightly로 바꾸면 Oryxis가 `main`의 최신 빌드로 업데이트됩니다. apt로 설치했다면 그 대신 실행할 명령을 보여 줍니다. 나이틀리 스위트를 직접 추가하려면:

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-nightly.sources | sudo tee /etc/apt/sources.list.d/oryxis-nightly.sources >/dev/null
```

</details>

### 글꼴과 인코딩

UI 언어를 한국어로 바꾸면 Noto Sans KR 글꼴이 자동으로 다운로드
됩니다(온디맨드 방식이라 설치 파일 크기에는 영향이 없습니다).
네트워크 장비 같은 레거시 기기에 접속할 때는 호스트별로 EUC-KR
같은 인코딩을 선택할 수 있습니다.

## 하이라이트

GPU로 렌더링하는 [iced](https://iced.rs) UI를 갖춘 네이티브 Rust, 단일 바이너리: Electron도, webview도, 계정도, 텔레메트리도 없습니다. 아래 항목은 모두 **[기능 소개](docs/FEATURES.md)**(영어)에 빠짐없이 정리되어 있습니다.

**[연결](docs/FEATURES.md#ssh--connectivity)**

- 다단계 점프 호스트, SOCKS / HTTP / 명령 프록시, 에이전트 포워딩, `-L` / `-R` / `-D` 포트 포워딩을 갖춘 SSH.
- 탭이나 분할 창 안에 내장되는 RDP와 VNC 데스크톱. 직접 또는 SSH 배스천을 거쳐 연결합니다(설정 > 기능 및 플러그인에서 켭니다).
- 절전, 새 Wi-Fi, 새 주소를 견디는 mosh 세션. 내 컴퓨터에 따로 설치할 것은 없습니다.
- Telnet(TLS 지원), 시리얼 콘솔, 순수 TCP, 로컬 셸, ZMODEM 전송.
- YubiKey를 비롯한 FIDO2 키를 외부 에이전트 없이 네이티브로 지원.
- 메뉴형 배스천(JumpServer 등)을 위한 로그인 스크립트.

**[터미널](docs/FEATURES.md#terminal)**

- 분할 창, 여러 창, 떼어 낼 수 있는 탭을 갖춘 alacritty 기반 에뮬레이터.
- 31가지 터미널 팔레트, 호스트별 테마, 반투명 또는 이미지 배경, Nerd Fonts와 폰트 팩.
- 입력하는 동안 제안되는 호스트별 명령 히스토리.
- 명령과 대기를 순서대로 실행하는 스니펫, 선택형 스니펫 바.
- asciinema `.cast` 또는 텍스트로 내보내는 세션 녹화.
- CJK 프로그램의 줄이 맞도록 하는 호스트별 동아시아 너비 설정.
- 아랍어, 히브리어, 페르시아어를 읽는 순서대로, 글자를 이어서 표시.

**[파일](docs/FEATURES.md#sftp--files)**

- 듀얼 패널 SFTP: 드래그 앤 드롭, 즉석 편집, 심볼릭 링크, 서버 간 복사.
- 모든 SSH 탭에서 셸의 디렉터리를 따라가는 파일 사이드바, 그리고 `sftp(1)` 콘솔.

**[볼트와 프라이버시](docs/FEATURES.md#vault--security)**

- 암호화 볼트(Argon2id + ChaCha20-Poly1305 필드 단위 암호화), 생체 인식 잠금 해제, 자동 잠금.
- 여러 볼트를 동시에 열어 업무용과 개인용을 분리.
- 2FA 호스트용 TOTP 코드, `sudo` 프롬프트에서 제안되는 저장된 비밀번호.
- 프라이버시 모드, 붙여넣기 가드, 그리고 앱이 스스로 보내는 모든 요청을 멈추는 오프라인 모드.
- QUIC 위에서 종단간 암호화되는 [P2P 동기화](docs/FEATURES.md#sync), 선택형 [셀프 호스팅](SELF_HOSTING.md) 릴레이.

**[클라우드와 AI](docs/FEATURES.md#cloud-accounts-aws-gcp-azure-alibaba-cloud-tencent-cloud-kubernetes)**

- AWS, Google Cloud, Azure, Alibaba Cloud, Tencent Cloud, Kubernetes 리소스 검색과 연결. 서명된 플러그인으로 필요할 때만 다운로드됩니다.
- 자체 API 키로 쓰는 탭별 AI 어시스턴트(Anthropic, OpenAI, Gemini 또는 호환 API).
- Claude Code를 비롯한 일곱 개 클라이언트를 위한 [MCP 서버](docs/FEATURES.md#mcp-server). root 권한 명령은 화면에서 승인한 뒤에만 실행됩니다.

**일상 작업**

- `~/.ssh/config`, PuTTY, KiTTY, WinSCP, mRemoteNG, MobaXterm, SecureCRT, Xshell, FinalShell, Termius 또는 CSV에서 가져오기.
- 키보드 우선: 빠른 연결(Ctrl+K), 어디서나 키보드 내비게이션, Windows Terminal, Tabby, iTerm2 프리셋을 갖춘 재지정 가능한 단축키.
- 선택형 [네트워크 도구](docs/FEATURES.md#network-tools) 패널: DNS, ping, traceroute, 포트 테스트, HTTP와 인증서 점검, WHOIS, 차단 목록.
- 완전한 RTL(오른쪽에서 왼쪽) 지원을 포함한 [23개 언어](docs/FEATURES.md#themes--internationalization).

추가 가이드(영어): [tmux](docs/TMUX.md)(tmux에서의 로그와 히스토리), [셸 디렉터리 따라가기](docs/CWD.md), [백업과 보관 위치](docs/BACKUP.md).

## 빠른 시작

1. **첫 실행:** 마스터 비밀번호를 설정하거나 일단 건너뜁니다
   (나중에 설정에서 생체 인식 잠금 해제와 함께 켤 수 있습니다).
2. **호스트 추가:** `+ HOST`를 클릭하거나 `user@host`를 입력
   (Ctrl+K)해 저장 없이 바로 접속합니다. 다른 SSH 클라이언트를 쓰고
   있었나요? 가져오기 한 번이면 저장된 세션을 그대로 옮겨 옵니다.
3. **접속:** 호스트 카드를 클릭합니다. 분할 창, 파일 사이드바,
   SFTP, 스니펫이 키 하나 거리에 있습니다.
4. **선택 사항:** RDP와 VNC 데스크톱(설정 > 기능 및 플러그인), AI 채팅(설정 > AI), MCP 서버(설정 > MCP 서버), 기기 간 P2P 동기화(설정 > 동기화).

궁금한 점은 [FAQ](https://github.com/wilsonglasser/oryxis/discussions/66)를
보거나 [Discussion](https://github.com/wilsonglasser/oryxis/discussions)을
열어 주세요.

## 보안

모든 민감한 데이터는 필드 단위로 암호화되어 저장되고(Argon2id +
ChaCha20-Poly1305), 호스트 키는 TOFU로 고정되며, 동기화 페이로드는
종단간 암호화되고, 플러그인은 실행 전에 Ed25519 서명을 검증합니다.
텔레메트리는 일절 없습니다.

전체 보안 모델과 취약점 공개 정책은 [SECURITY.md](SECURITY.md)에
있습니다. 취약점은 비공개 경로로 제보해 주세요.

## 로드맵

Oryxis는 대략 매주 작은 단위로 릴리스하며, 기능은 준비되는 대로
출시됩니다. 최신 안정 버전은 **v0.24.1**입니다. 전체 이력은
[CHANGELOG.md](CHANGELOG.md), 인터랙티브 로드맵은
[로드맵 Discussion](https://github.com/wilsonglasser/oryxis/discussions/67)에서
볼 수 있습니다. 0.15.0 이후 출시된 것: 분할 창과 SFTP 콘솔, 번들을
갖춘 오프라인 모드, Alibaba Cloud와 Tencent Cloud, 네트워크 도구
패널, 원클릭 릴레이 배포, 네이티브 보안 키, 한 프로세스 안의 여러
창, 일련의 동작을 실행하는 스니펫, 다른 터미널의 단축키 프리셋,
손상된 볼트의 재구성, 여러 볼트, 탭 바 자체 순서를 따르는
Ctrl+Tab, 입력하는 동안 제안되는 명령 히스토리, 스니펫 바, 커서
모양과 깜박임, 그리고 화면에서 승인한 뒤 MCP 플러그인으로 실행하는
sudo, `data` 폴더를 쓰는 포터블 모드, 볼트를 관리하는 호스트 CSV,
SFTP의 심볼릭 링크, 앱에 내장된 RDP / VNC 원격 데스크톱, 그리고 apt 저장소. 진행 중인 방향: AI 운영 툴킷.

## 기여하기

기여를 환영합니다. 한국어로 issue나 Discussion을 열어도 됩니다
(메인테이너는 번역기를 활용해 읽습니다). 코드, 커밋 메시지, 주석은
영어를 사용해 주세요. 개발 환경, 품질 게이트, 프로젝트 규약은
[CONTRIBUTING.md](CONTRIBUTING.md)를 참고하세요.

## 라이선스

Copyright (C) 2026 Wilson Glasser.
[AGPL-3.0-or-later](LICENSE) 라이선스로 배포됩니다. 누구나
Oryxis를 사용, 수정, 배포할 수 있지만, 수정한 버전을 네트워크로
제공하는 경우 동일한 라이선스로 소스 코드를 공개해야 합니다.
자세한 내용은 [NOTICE](NOTICE)를 참고하세요.

---

<p align="center">
  터미널에서 사는 사람들을 위해, Rust로 만들었습니다.
</p>
