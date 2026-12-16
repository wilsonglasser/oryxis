<p align="center">
  <img src="resources/logo_128.png" width="120" alt="Logo do Oryxis">
</p>

<h1 align="center">Oryxis</h1>

<p align="center">
  Um cliente SSH e de desktop remoto moderno, construído inteiramente em Rust. Rápido, criptografado, nativo.
</p>

<p align="center">
  <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.fa.md">فارسی</a> | Português (BR)
</p>

<p align="center">
  <a href="https://github.com/wilsonglasser/oryxis/releases/latest"><img src="https://img.shields.io/github/v/release/wilsonglasser/oryxis?color=green" alt="Release"></a>
  <img src="https://img.shields.io/badge/platforms-linux%20%7C%20macos%20%7C%20windows-blue" alt="Platforms">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License"></a>
  <a href="https://oryxis.app"><img src="https://img.shields.io/badge/website-oryxis.app-3CBBB1" alt="Website"></a>
</p>

<p align="center">
  <img src="resources/screen_1.gif" width="720" alt="Oryxis em ação: conectando, executando snippets, navegando por SFTP">
</p>

> Este documento é uma tradução do README em inglês posterior à v0.24.1
> (sincronizado em 2026-12-14). A documentação detalhada
> ([tour de funcionalidades](docs/FEATURES.md),
> [arquitetura](docs/ARCHITECTURE.md)) permanece em inglês.

## O que é o Oryxis?

O Oryxis é uma alternativa open source ao [Termius](https://termius.com/):
um cliente SSH de desktop com interface moderna e um cofre local
criptografado para credenciais, sem nenhuma conta na nuvem em lugar
algum. Sem Electron, sem webview, sem servidores de terceiros. Só um
binário nativo.

|  | Oryxis | Termius | PuTTY | Tabby |
|--|--------|---------|-------|-------|
| Stack de UI | Rust nativo (iced + wgpu) | Electron | Nativo | Electron |
| Licença | AGPL-3.0, open source | Proprietária | MIT | MIT |
| Armazenamento de credenciais | Cofre local criptografado | Conta na nuvem do fornecedor | Nenhum | Arquivos de config locais |
| Sincronização entre dispositivos | P2P com criptografia de ponta a ponta, relay auto-hospedado opcional | Nuvem do fornecedor (assinatura) | Nenhuma | Via Tabby Web |
| SFTP | GUI de painel duplo **e** um console interativo | Plano pago | Só CLI | Painel básico |
| Preço | Grátis | Plano grátis + assinatura | Grátis | Grátis |

## Instalação

**Windows**

[![Baixar na Microsoft Store](https://get.microsoft.com/images/pt-br%20dark.svg)](https://apps.microsoft.com/detail/9NTKPPSHBTG2)

ou, pelo terminal:

```powershell
winget install WilsonGlasser.Oryxis
# or
scoop install extras/oryxis
```

**macOS**: o `.dmg` para [Apple Silicon](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) ou [Intel](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg).

**Debian / Ubuntu**: pelo repositório apt, assim o `apt upgrade` mantém tudo em dia. O `.deb` da página de releases adiciona o mesmo repositório ao ser instalado.

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-archive-keyring.gpg | sudo tee /usr/share/keyrings/oryxis-archive-keyring.gpg >/dev/null
curl -fsSL https://dl.oryxis.app/apt/oryxis.sources | sudo tee /etc/apt/sources.list.d/oryxis.sources >/dev/null
sudo apt update && sudo apt install oryxis
```

**Arch Linux**

```bash
yay -S oryxis-bin
```

**Outros Linux**: o `.AppImage` (que se atualiza sozinho) ou o `.tar.gz` da tabela abaixo.

**Downloads diretos** da [última versão](https://github.com/wilsonglasser/oryxis/releases/latest):

| Plataforma | Arquitetura | Download |
|----------|-------------|----------|
| Linux | x86_64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-x86_64.AppImage) |
| Linux | ARM64 | [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.tar.gz) · [`.deb`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.deb) · [`.AppImage`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-linux-aarch64.AppImage) |
| macOS | Apple Silicon | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-aarch64.tar.gz) |
| macOS | Intel | [`.dmg`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.dmg) · [`.tar.gz`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-macos-x86_64.tar.gz) |
| Windows | x86_64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-x86_64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-x86_64.exe) · [`.zip` portátil](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-x86_64.zip) |
| Windows | ARM64 | [`setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-setup-aarch64.exe) · [`user-setup.exe`](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-user-setup-aarch64.exe) · [`.zip` portátil](https://github.com/wilsonglasser/oryxis/releases/latest/download/oryxis-windows-aarch64.zip) |

<details>
<summary><b>Qual instalador do Windows?</b> (de sistema, por usuário ou portátil)</summary>

- **De sistema** (`oryxis-setup-*.exe`): instala em `Program Files`, registra em `HKLM` e exige UAC. Para máquinas compartilhadas, ou quando todos os usuários do Windows devem compartilhar a instalação. É esta a build que o `winget install` instala.
- **Por usuário** (`oryxis-user-setup-*.exe`): instala em `%LOCALAPPDATA%\Programs\Oryxis`, registra em `HKCU`, sem direitos de administrador e sem prompt do UAC nas atualizações. Para máquinas bloqueadas.
- **Portátil** (`oryxis-windows-*.zip`): descompacte em qualquer lugar e rode o `oryxis.exe` (veja Modo portátil abaixo).

Os dois instaladores colocam `oryxis` e `oryxis-mcp` no `PATH`, e o atualizador automático baixa o instalador do mesmo escopo que você escolheu. Os binários de Windows são assinados com Authenticode (veja a [política de assinatura de código](README.md#code-signing-policy)).

</details>

<details>
<summary><b>Modo portátil</b> (Windows, Linux, macOS)</summary>

O zip do Windows guarda tudo (configurações do dispositivo, a lista de cofres, os cofres, plugins, logs) numa pasta `data` que ele cria ao lado do `oryxis.exe`, então a pasta viaja junto com ele, num pendrive por exemplo, e o atualizador automático substitui o exe no lugar. No Linux e no macOS, crie uma pasta `oryxis-data` ao lado do binário, do arquivo `.AppImage` ou do `Oryxis.app` e acontece o mesmo.

Num computador em que o Oryxis já guarda seus dados em `%USERPROFILE%\.oryxis`, o zip continua usando esse lugar até você mesmo criar a pasta `data`. Em qualquer caso, copie o conteúdo de `.oryxis` para a pasta para trazer uma configuração existente junto (nada é movido por você). Um cofre aberto de outra unidade (um volume VeraCrypt) fica onde está; cofres e pastas no próprio pendrive são lembrados em relação à pasta, então outra letra de unidade não os quebra. O desbloqueio biométrico, as configurações dos clientes MCP e o registro dos links `oryxis://` pertencem a cada computador.

</details>

<details>
<summary><b>Builds nightly</b></summary>

Troque o canal de atualização para Nightly nas Configurações e o Oryxis passa a se atualizar para a build mais recente da `main`. Numa instalação via apt, ele mostra o comando a rodar em vez disso; para adicionar a suíte nightly à mão:

```bash
curl -fsSL https://dl.oryxis.app/apt/oryxis-nightly.sources | sudo tee /etc/apt/sources.list.d/oryxis-nightly.sources >/dev/null
```

</details>

## Destaques

Rust nativo com interface [iced](https://iced.rs) renderizada por GPU, num binário único: sem Electron, sem webview, sem conta, sem telemetria. Tudo abaixo está listado por completo no **[tour de funcionalidades](docs/FEATURES.md)** (em inglês).

**[Conexão](docs/FEATURES.md#ssh--connectivity)**

- SSH com jump hosts em cadeia, proxies SOCKS / HTTP / de comando, encaminhamento de agente e port forwarding `-L` / `-R` / `-D`.
- Desktops RDP e VNC embutidos numa aba ou num painel dividido, direto ou através de um bastion SSH (ativados em Configurações > Recursos e plugins).
- Sessões mosh que atravessam a suspensão, um Wi-Fi novo e um endereço novo, sem nada a mais para instalar na sua máquina.
- Telnet (com TLS), consoles seriais, TCP puro, shells locais e transferências ZMODEM.
- YubiKey e outras chaves FIDO2, nativamente, sem agente externo.
- Scripts de login para bastions de menu (JumpServer e afins).

**[Terminal](docs/FEATURES.md#terminal)**

- Um emulador baseado no alacritty com painéis divididos, várias janelas e abas que você pode destacar.
- 31 paletas de terminal, temas por host, fundo translúcido ou com imagem, Nerd Fonts e um pacote de fontes.
- Seu histórico de comandos sugerido enquanto você digita, por host.
- Snippets que rodam uma sequência de comandos e esperas, com uma barra de snippets opcional.
- Gravação de sessões, exportada para asciinema `.cast` ou texto.
- Um ajuste por host da largura ambígua do leste asiático, para os programas CJK alinharem.
- Texto em árabe, hebraico e persa na ordem de leitura, com as letras ligadas.

**[Arquivos](docs/FEATURES.md#sftp--files)**

- SFTP de painel duplo: arrastar e soltar, edição no lugar, links simbólicos, cópia servidor a servidor.
- Uma barra lateral de arquivos em toda aba SSH que segue o diretório do shell, e um console `sftp(1)`.

**[Cofre e privacidade](docs/FEATURES.md#vault--security)**

- Um cofre criptografado (Argon2id + ChaCha20-Poly1305 campo a campo), desbloqueio biométrico e bloqueio automático.
- Vários cofres abertos ao mesmo tempo, para manter Trabalho e Pessoal separados.
- Códigos TOTP para hosts com 2FA e senhas do cofre oferecidas nos prompts de `sudo`.
- Modo Privacidade, uma proteção de colagem e um modo offline que corta toda requisição feita por conta própria do app.
- [Sincronização P2P](docs/FEATURES.md#sync) sobre QUIC, com criptografia de ponta a ponta e um relay [auto-hospedado](SELF_HOSTING.md) opcional.

**[Nuvem e IA](docs/FEATURES.md#cloud-accounts-aws-gcp-azure-alibaba-cloud-tencent-cloud-kubernetes)**

- Descoberta e conexão em AWS, Google Cloud, Azure, Alibaba Cloud, Tencent Cloud e Kubernetes, como plugins assinados baixados sob demanda.
- Um assistente de IA por aba com a sua própria chave (Anthropic, OpenAI, Gemini ou compatível).
- Um [servidor MCP](docs/FEATURES.md#mcp-server) para o Claude Code e outros seis clientes; comandos como root só rodam depois que você os aprova na tela.

**Dia a dia**

- Importação de `~/.ssh/config`, PuTTY, KiTTY, WinSCP, mRemoteNG, MobaXterm, SecureCRT, Xshell, FinalShell, Termius ou um CSV.
- Teclado em primeiro lugar: conexão rápida (Ctrl+K), navegação por teclado em todo lugar, atalhos reconfiguráveis com predefinições do Windows Terminal, do Tabby e do iTerm2.
- Um painel opcional de [ferramentas de rede](docs/FEATURES.md#network-tools): DNS, ping, traceroute, teste de porta, checagens de HTTP e de certificado, WHOIS, listas de bloqueio.
- [23 idiomas](docs/FEATURES.md#themes--internationalization) com suporte completo a escrita da direita para a esquerda.

Mais guias (em inglês): [tmux](docs/TMUX.md) (logs e histórico no tmux), [seguindo o diretório do shell](docs/CWD.md), [backups e onde guardá-los](docs/BACKUP.md).

## Primeiros passos

1. **Primeira execução**: escolha uma senha mestra ou continue sem uma
   (dá para ativar depois nas Configurações, junto com o desbloqueio
   biométrico).
2. **Adicione hosts**: clique em `+ HOST`, ou só digite `user@host`
   (Ctrl+K) para conectar sem salvar. Vem de outro cliente SSH? A
   importação traz as sessões salvas dele em um passo.
3. **Conecte**: clique no card do host. Painéis divididos, barra de
   arquivos, SFTP e snippets ficam a uma tecla de distância.
4. **Extras opcionais**: desktops RDP e VNC (Configurações > Recursos e plugins), chat de IA (Configurações > IA), servidor MCP (Configurações > Servidor MCP, [guia de configuração](docs/FEATURES.md#mcp-server)), sincronização P2P entre seus dispositivos (Configurações > Sincronização, [guia de auto-hospedagem](SELF_HOSTING.md)).

Dúvidas? Veja o
[FAQ](https://github.com/wilsonglasser/oryxis/discussions/66) ou abra
uma [Discussão](https://github.com/wilsonglasser/oryxis/discussions).

## Segurança

Tudo que é sensível é criptografado campo a campo em repouso
(Argon2id + ChaCha20-Poly1305), as chaves de host são fixadas via
TOFU, os dados de sincronização têm criptografia de ponta a ponta, os
plugins são verificados por assinatura Ed25519 antes de executar, e
não existe telemetria de espécie alguma.

O modelo de segurança completo e a política de divulgação de
vulnerabilidades estão em [SECURITY.md](SECURITY.md). Reporte
vulnerabilidades por canal privado.

## Roadmap

O Oryxis lança pequeno e com frequência (aproximadamente semanal), e
as funcionalidades entram assim que ficam prontas. A última versão
estável é a **v0.24.1**; o histórico completo está no
[CHANGELOG.md](CHANGELOG.md) e o roadmap interativo na
[discussão de roadmap](https://github.com/wilsonglasser/oryxis/discussions/67).
Entregues desde a 0.15.0: painéis divididos e o console SFTP, o modo
offline com seu bundle, Alibaba Cloud e Tencent Cloud, o painel de
ferramentas de rede, o deploy do relay em um clique, chaves de
segurança nativas, várias janelas num só processo, snippets que rodam
uma sequência de ações, predefinições de atalhos de outros terminais,
a reconstrução de um cofre danificado, vários cofres abertos ao mesmo
tempo, o Ctrl+Tab na ordem da própria barra de abas, o histórico de
comandos sugerido enquanto você digita, a barra de snippets, o formato
do cursor e o `sudo` pelo plugin MCP com aprovação na tela, o modo portátil
com sua pasta `data`, o CSV de hosts que mantém o cofre, os links
simbólicos no SFTP, os desktops remotos RDP e VNC embutidos e o
repositório apt. Em andamento: o kit de operações com IA.

## Contribuindo

Contribuições são bem-vindas. **Pode abrir issue ou participar das
discussões em português**; código, mensagens de commit e comentários
ficam em inglês. O setup de desenvolvimento, os critérios de qualidade
e as convenções do projeto estão em [CONTRIBUTING.md](CONTRIBUTING.md).

## Licença

Copyright (C) 2026 Wilson Glasser. Licenciado sob
[AGPL-3.0-or-later](LICENSE): qualquer pessoa pode usar, modificar e
distribuir o Oryxis, mas qualquer versão modificada disponibilizada
pela rede precisa publicar seu código-fonte sob a mesma licença.
Detalhes em [NOTICE](NOTICE).

---

<p align="center">
  Feito em Rust, para quem vive no terminal.
</p>
