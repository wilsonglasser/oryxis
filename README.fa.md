<p align="center">
  <img src="resources/logo_128.png" width="120" alt="Oryxis logo">
</p>

<h1 align="center">Oryxis</h1>

<p align="center" dir="rtl">
  کلاینت SSH و دسکتاپ راه دور مدرن، ساخته‌شده به‌طور کامل با Rust. سریع، رمزنگاری‌شده، بومی.
</p>

<p align="center">
  <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | فارسی | <a href="README.pt-BR.md">Português (BR)</a>
</p>

<p align="center">
  <a href="https://github.com/wilsonglasser/oryxis/releases/latest"><img src="https://img.shields.io/github/v/release/wilsonglasser/oryxis?color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platforms-linux%20%7C%20macos%20%7C%20windows-blue" alt="Platforms">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License"></a>
  <a href="https://oryxis.app"><img src="https://img.shields.io/badge/website-oryxis.app-3CBBB1" alt="Website"></a>
</p>

<p align="center">
  <img src="resources/screen_1.gif" width="720" alt="Oryxis در عمل: اتصال به میزبان، اجرای قطعه‌کد، مرور SFTP">
</p>

<div dir="rtl">

> این سند ترجمهٔ README انگلیسی پس از نسخهٔ v0.24.1 است (همگام‌سازی: 2026-12-14).
> مستندات تفصیلی ([معرفی امکانات](docs/FEATURES.md)، [معماری](docs/ARCHITECTURE.md)) به زبان انگلیسی است.

## Oryxis چیست؟

Oryxis جایگزین متن‌باز [Termius](https://termius.com/) است: یک کلاینت
SSH دسکتاپ با رابط کاربری مدرن و یک صندوقچهٔ رمزنگاری‌شدهٔ محلی برای
نگهداری اطلاعات ورود، بدون هیچ حساب ابری در هیچ کجای مسیر. بدون
Electron، بدون webview، بدون سرور شرکتی. فقط یک فایل اجرایی بومی.

|  | Oryxis | Termius | PuTTY | Tabby |
|--|--------|---------|-------|-------|
| فناوری رابط | Rust بومی (iced + wgpu) | Electron | بومی | Electron |
| مجوز | AGPL-3.0، متن‌باز | انحصاری | MIT | MIT |
| نگهداری اطلاعات ورود | صندوقچهٔ رمزنگاری‌شدهٔ محلی | حساب ابری شرکت | ندارد | فایل‌های پیکربندی محلی |
| همگام‌سازی بین دستگاه‌ها | P2P با رمزنگاری سرتاسری، رله خودمیزبان اختیاری | ابر شرکت (اشتراک) | ندارد | از طریق Tabby Web |
| SFTP | رابط گرافیکی دوپنجره‌ای **و** کنسول تعاملی | طرح پولی | فقط خط فرمان | پنل ساده |
| قیمت | رایگان | نسخهٔ رایگان + اشتراک | رایگان | رایگان |

## نصب

**Windows**

[![دریافت از Microsoft Store](https://get.microsoft.com/images/fa%20dark.svg)](https://apps.microsoft.com/detail/9NTKPPSHBTG2)

یا از طریق ترمینال:

</div>

```powershell
winget install WilsonGlasser.Oryxis
# or
scoop install extras/oryxis
```

<div dir="rtl">

**macOS**: فایل `.dmg` برای [Apple Silicon](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) یا [Intel](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg).

**Debian / Ubuntu**: از مخزن apt، تا `apt upgrade` آن را به‌روز نگه دارد. نصب فایل `.deb` از صفحهٔ انتشار هم همین مخزن را اضافه می‌کند.

</div>

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-archive-keyring.gpg | sudo tee /usr/share/keyrings/oryxis-archive-keyring.gpg >/dev/null
curl -fsSL https://dl.oryxis.app/apt/oryxis.sources | sudo tee /etc/apt/sources.list.d/oryxis.sources >/dev/null
sudo apt update && sudo apt install oryxis
```

<div dir="rtl">

**Arch Linux**

</div>

```bash
yay -S oryxis-bin
```

<div dir="rtl">

**سایر توزیع‌های Linux**: فایل `.AppImage` (خودش را به‌روز می‌کند) یا `.tar.gz` از جدول زیر.

**دانلود مستقیم** از [آخرین نسخه](https://github.com/wilsonglasser/oryxis/releases/latest):

| سکو | معماری | دانلود |
|----------|-------------|----------|
| Linux | x86_64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.AppImage) |
| Linux | ARM64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.AppImage) |
| macOS | Apple Silicon | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.tar.gz) |
| macOS | Intel | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.tar.gz) |
| Windows | x86_64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-x86_64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-x86_64.exe) · [`.zip` قابل‌حمل](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-x86_64.zip) |
| Windows | ARM64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-aarch64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-aarch64.exe) · [`.zip` قابل‌حمل](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-aarch64.zip) |

</div>

<details>
<summary dir="rtl"><b>کدام نصب‌کنندهٔ Windows؟</b> (سیستمی، کاربری یا قابل‌حمل)</summary>

<div dir="rtl">

- **سیستمی** (`oryxis-setup-*.exe`): در `Program Files` نصب می‌شود، زیر `HKLM` ثبت می‌شود و به UAC نیاز دارد. برای دستگاه‌های مشترک، یا وقتی همهٔ کاربران Windows باید از یک نصب مشترک استفاده کنند. `winget install` همین نسخه را نصب می‌کند.
- **کاربری** (`oryxis-user-setup-*.exe`): در `%LOCALAPPDATA%\Programs\Oryxis` نصب می‌شود، زیر `HKCU` ثبت می‌شود، بدون نیاز به دسترسی مدیر و بدون اعلان UAC هنگام به‌روزرسانی. برای دستگاه‌های قفل‌شده.
- **قابل‌حمل** (`oryxis-windows-*.zip`): آن را هر جا که خواستید از حالت فشرده خارج کنید و `oryxis.exe` را اجرا کنید (بخش «حالت قابل‌حمل» در پایین را ببینید).

هر دو نصب‌کننده `oryxis` و `oryxis-mcp` را در `PATH` قرار می‌دهند و به‌روزرسان خودکار نصب‌کننده‌ای را دریافت می‌کند که با دامنهٔ نصب انتخابی شما می‌خواند. فایل‌های اجرایی Windows دارای امضای Authenticode هستند ([سیاست امضای کد](README.md#code-signing-policy) را ببینید).

</div>

</details>

<details>
<summary dir="rtl"><b>حالت قابل‌حمل</b> (Windows، Linux، macOS)</summary>

<div dir="rtl">

فایل zip نسخهٔ Windows همه‌چیز (تنظیمات دستگاه، فهرست صندوقچه‌ها، خود صندوقچه‌ها، افزونه‌ها، گزارش‌ها) را در پوشهٔ `data` نگه می‌دارد که خودش کنار `oryxis.exe` می‌سازد؛ بنابراین پوشه همراه برنامه جابه‌جا می‌شود، مثلاً روی یک فلش USB، و به‌روزرسان خودکار فایل exe را درجا جایگزین می‌کند. در Linux و macOS یک پوشهٔ `oryxis-data` کنار فایل اجرایی، فایل `.AppImage` یا `Oryxis.app` بسازید تا همین اتفاق بیفتد.

در رایانه‌ای که Oryxis از پیش داده‌هایش را در `%USERPROFILE%\.oryxis` نگه می‌دارد، نسخهٔ zip تا وقتی که خودتان پوشهٔ `data` را نسازید همان را به کار می‌برد. در هر دو حالت، برای آوردن پیکربندی موجود، محتوای `.oryxis` را در این پوشه کپی کنید (هیچ چیز خودکار منتقل نمی‌شود). صندوقچه‌ای که از درایو دیگری باز شده (مثلاً یک ولوم VeraCrypt) همان‌جا که هست می‌ماند؛ صندوقچه‌ها و پوشه‌های روی خود فلش USB نسبت به این پوشه به خاطر سپرده می‌شوند، پس تغییر حرف درایو آن‌ها را از کار نمی‌اندازد. باز کردن قفل زیستی، پیکربندی کلاینت‌های MCP و ثبت پیوندهای `oryxis://` به هر رایانه جداگانه تعلق دارند.

</div>

</details>

<details>
<summary dir="rtl"><b>بیلدهای nightly</b></summary>

<div dir="rtl">

در تنظیمات کانال به‌روزرسانی را روی Nightly بگذارید تا Oryxis به آخرین بیلد شاخهٔ `main` به‌روز شود. روی نصب apt، به‌جای آن دستوری را که باید اجرا کنید نشان می‌دهد؛ برای افزودن دستی مجموعهٔ nightly:

</div>

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-nightly.sources | sudo tee /etc/apt/sources.list.d/oryxis-nightly.sources >/dev/null
```

</details>

<div dir="rtl">


### شبکه‌های محدودشده

اگر دسترسی شبکهٔ شما به GitHub کند یا محدود است، می‌توانید در
تنظیمات > پیشرفته > میرور دانلود یک پروکسی پیشوندی دلخواه (مانند
سرویس‌های ghproxy) وارد کنید و با دکمهٔ «آزمایش» اتصال آن را بسنجید.
همهٔ دانلودها با SHA-256 یا امضای Ed25519 راستی‌آزمایی می‌شوند؛
بنابراین لازم نیست به خودِ میرور اعتماد کنید.

رابط کاربری فارسی با چیدمان کاملاً راست‌به‌چپ ارائه می‌شود و
قلم‌های اسکریپت عربی همراه برنامه عرضه شده‌اند؛ نیازی به دانلود
جداگانه نیست.

## امکانات برجسته

Rust بومی با رابط [iced](https://iced.rs) که با GPU رندر می‌شود، در یک فایل اجرایی: بدون Electron، بدون webview، بدون حساب کاربری، بدون تله‌متری. همهٔ موارد زیر به‌طور کامل در **[معرفی امکانات](docs/FEATURES.md)** (انگلیسی) فهرست شده‌اند.

**[اتصال](docs/FEATURES.md#ssh--connectivity)**

- SSH با زنجیرهٔ میزبان‌های واسط چندمرحله‌ای، پروکسی SOCKS / HTTP / فرمانی، فورواردینگ Agent و پورت‌فورواردینگ `-L` / `-R` / `-D`.
- دسکتاپ‌های RDP و VNC درون یک زبانه یا پنل تقسیم‌شده، مستقیم یا از راه یک bastion SSH (فعال‌سازی در تنظیمات > ویژگی‌ها و افزونه‌ها).
- نشست‌های mosh که از خواب رفتن سیستم، Wi-Fi تازه و نشانی تازه عبور می‌کنند، بی‌آنکه چیزی اضافه روی این دستگاه نصب شود.
- Telnet (با TLS)، کنسول سریال، TCP خام، شل محلی و انتقال ZMODEM.
- YubiKey و دیگر کلیدهای FIDO2، به‌صورت بومی و بدون agent خارجی.
- اسکریپت‌های ورود برای میزبان‌های پرش منویی (JumpServer و مانند آن).

**[ترمینال](docs/FEATURES.md#terminal)**

- شبیه‌ساز مبتنی بر alacritty با تقسیم پنجره، چند پنجره و زبانه‌هایی که می‌توانید جدا کنید.
- ۳۱ پالت رنگ ترمینال، پوستهٔ مخصوص هر میزبان، پس‌زمینهٔ نیمه‌شفاف یا تصویری، قلم‌های Nerd و یک بستهٔ فونت.
- تاریخچهٔ فرمان‌هایتان که هنگام تایپ پیشنهاد می‌شود، به تفکیک میزبان.
- قطعه‌کدهایی که دنباله‌ای از فرمان‌ها و انتظارها را اجرا می‌کنند، با نوار قطعه‌کدهای اختیاری.
- ضبط نشست، با برون‌بری به asciinema با پسوند `.cast` یا متن ساده.
- تنظیم «عرض مبهم» شرق آسیا به تفکیک میزبان، تا برنامه‌های CJK درست ردیف شوند.
- متن عربی، عبری و فارسی به ترتیب خواندن و با حروف پیوسته.

**[فایل‌ها](docs/FEATURES.md#sftp--files)**

- SFTP دوپنجره‌ای: کشیدن‌ورهاکردن، ویرایش درجا، پیوندهای نمادین، کپی سرور به سرور.
- نوار کناری فایل‌ها در هر زبانهٔ SSH که پوشهٔ جاری شل را دنبال می‌کند، و یک کنسول `sftp(1)`.

**[صندوقچه و حریم خصوصی](docs/FEATURES.md#vault--security)**

- صندوقچهٔ رمزنگاری‌شده (Argon2id + ChaCha20-Poly1305 فیلد به فیلد)، باز کردن قفل با احراز هویت زیستی و قفل خودکار.
- چند صندوقچه که هم‌زمان باز می‌مانند، تا «کار» و «شخصی» از هم جدا باشند.
- کدهای TOTP برای میزبان‌های دارای ورود دومرحله‌ای، و پیشنهاد گذرواژه‌های ذخیره‌شده در اعلان‌های `sudo`.
- «حالت حریم خصوصی»، محافظ چسباندن، و حالت آفلاین که جلوی هر درخواستی را که از جانب خود برنامه باشد می‌گیرد.
- [همگام‌سازی P2P](docs/FEATURES.md#sync) روی QUIC با رمزنگاری سرتاسری، همراه با رلهٔ [خودمیزبان](SELF_HOSTING.md) اختیاری.

**[ابر و هوش مصنوعی](docs/FEATURES.md#cloud-accounts-aws-gcp-azure-alibaba-cloud-tencent-cloud-kubernetes)**

- کشف و اتصال منابع AWS، Google Cloud، Azure، Alibaba Cloud، Tencent Cloud و Kubernetes، به‌صورت افزونه‌های امضاشده با دانلود بنا به نیاز.
- دستیار هوش مصنوعی مخصوص هر زبانه با کلید خودتان (Anthropic، OpenAI، Gemini یا سرویس‌های سازگار).
- یک [سرور MCP](docs/FEATURES.md#mcp-server) برای Claude Code و شش کلاینت دیگر؛ فرمان‌های root فقط پس از آنکه خودتان روی صفحه تأییدشان کنید اجرا می‌شوند.

**کار روزمره**

- درون‌ریزی از `~/.ssh/config`، PuTTY، KiTTY، WinSCP، mRemoteNG، MobaXterm، SecureCRT، Xshell، FinalShell، Termius یا یک فایل CSV.
- اول صفحه‌کلید: اتصال سریع (Ctrl+K)، ناوبری با صفحه‌کلید در همه‌جا، و میان‌برهای قابل تغییر با پیش‌تنظیم‌های Windows Terminal، Tabby و iTerm2.
- پنل اختیاری [ابزارهای شبکه](docs/FEATURES.md#network-tools): DNS، ping، traceroute، آزمون پورت، بررسی HTTP و گواهی، WHOIS، فهرست‌های مسدودسازی.
- [۲۳ زبان](docs/FEATURES.md#themes--internationalization) با پشتیبانی کامل راست‌به‌چپ.

راهنماهای بیشتر (انگلیسی): [tmux](docs/TMUX.md) (لاگ‌ها و تاریخچه زیر tmux)، [دنبال کردن پوشهٔ پوسته](docs/CWD.md)، [پشتیبان‌گیری و محل نگهداری آن](docs/BACKUP.md).

## شروع سریع

۱. **اولین اجرا**: یک گذرواژهٔ اصلی انتخاب کنید یا فعلاً بدون آن
ادامه دهید (بعداً می‌توانید آن را همراه با قفل زیستی در تنظیمات
فعال کنید).

۲. **افزودن میزبان**: روی `+ HOST` کلیک کنید، یا فقط `user@host`
را تایپ کنید (Ctrl+K) تا بدون ذخیره متصل شوید. از کلاینت SSH دیگری
می‌آیید؟ درون‌ریزی، نشست‌های ذخیره‌شدهٔ آن را در یک گام منتقل می‌کند.

۳. **اتصال**: روی کارت میزبان کلیک کنید. تقسیم پنجره، نوار کناری
فایل‌ها، SFTP و قطعه‌کدها فقط یک کلید با شما فاصله دارند.

۴. **افزودنی‌های اختیاری**: دسکتاپ‌های RDP و VNC (تنظیمات > ویژگی‌ها و افزونه‌ها)، گفت‌وگوی هوش مصنوعی (تنظیمات > AI)، سرور MCP (تنظیمات > سرور MCP)، همگام‌سازی P2P بین دستگاه‌ها (تنظیمات > همگام‌سازی).

پرسشی دارید؟ [پرسش‌های متداول](https://github.com/wilsonglasser/oryxis/discussions/66)
را ببینید یا یک [گفت‌وگو](https://github.com/wilsonglasser/oryxis/discussions)
آغاز کنید.

## امنیت

همهٔ داده‌های حساس فیلد به فیلد رمزنگاری و ذخیره می‌شوند
(Argon2id + ChaCha20-Poly1305)، کلید میزبان‌ها به روش TOFU سنجاق
می‌شود، محموله‌های همگام‌سازی رمزنگاری سرتاسری دارند، افزونه‌ها
پیش از اجرا با امضای Ed25519 راستی‌آزمایی می‌شوند و هیچ نوع
تله‌متری وجود ندارد.

مدل کامل امنیتی و سیاست افشای آسیب‌پذیری در
[SECURITY.md](SECURITY.md) آمده است. لطفاً آسیب‌پذیری‌ها را از
مسیر خصوصی گزارش کنید.

## نقشهٔ راه

Oryxis با ریتمی تقریباً هفتگی و در گام‌های کوچک منتشر می‌شود و هر
قابلیت به‌محض آماده شدن عرضه می‌گردد. آخرین نسخهٔ پایدار
**v0.24.1** است؛ تاریخچهٔ کامل در [CHANGELOG.md](CHANGELOG.md) و
نقشهٔ راه تعاملی در
[گفت‌وگوی نقشهٔ راه](https://github.com/wilsonglasser/oryxis/discussions/67)
قرار دارد. عرضه‌شده از 0.15.0 به بعد: تقسیم پنجره و کنسول SFTP،
حالت آفلاین همراه با بستهٔ آن، Alibaba Cloud و Tencent Cloud، پنل
ابزارهای شبکه، استقرار یک‌کلیکی رله، کلید امنیتی بومی، چند پنجره
در یک فرایند، قطعه‌کدهایی که دنباله‌ای از کنش‌ها را اجرا می‌کنند،
پیش‌تنظیم‌های میان‌بر از ترمینال‌های دیگر، بازسازی صندوقچهٔ
آسیب‌دیده، چند صندوقچه، Ctrl+Tab به ترتیب خود نوار زبانه‌ها، پیشنهاد
فرمان از تاریخچه هنگام تایپ، نوار قطعه‌کدها، شکل و چشمک‌زدن نشانگر
sudo از طریق افزونهٔ MCP با تأیید روی صفحه، حالت قابل‌حمل با پوشهٔ
`data`، CSV میزبان‌ها که صندوقچه را نگه‌داری می‌کند، پیوندهای نمادین
در SFTP، دسکتاپ راه دور RDP و VNC درون برنامه و مخزن apt. مسیر در حال پیشرفت:
جعبه‌ابزار عملیات هوش مصنوعی.

## مشارکت

از مشارکت استقبال می‌کنیم. می‌توانید issue یا گفت‌وگو را به فارسی
هم ثبت کنید (نگه‌دارنده با کمک ترجمه می‌خواند)؛ کد، پیام کامیت و
توضیحات درون کد به انگلیسی باشد. راه‌اندازی محیط توسعه، معیارهای
کیفیت و قراردادهای پروژه در [CONTRIBUTING.md](CONTRIBUTING.md)
آمده است.

## مجوز

Copyright (C) 2026 Wilson Glasser. منتشرشده تحت مجوز
[AGPL-3.0-or-later](LICENSE): هر کسی می‌تواند Oryxis را استفاده،
اصلاح و توزیع کند، اما هر نسخهٔ تغییریافته‌ای که از طریق شبکه در
دسترس قرار گیرد باید کد منبع خود را با همین مجوز منتشر کند.
جزئیات در [NOTICE](NOTICE).

</div>

---

<p align="center" dir="rtl">
  ساخته‌شده با Rust، برای کسانی که خانه‌شان ترمینال است.
</p>
