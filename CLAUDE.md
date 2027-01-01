# CLAUDE.md

Context for AI coding agents (Claude Code and others) working on CPX Call.
It is loaded automatically on every machine that opens the repository, so it is
the shared memory between the maintainer's computers (Windows and Pop!_OS).
**At the end of a working session, update [Estado atual](#estado-atual) and
[Próximos passos](#próximos-passos).** Humans: start at the [README](README.md)
and [CONTRIBUTING.md](CONTRIBUTING.md).

## Project in one paragraph

Screen sharing, voice, camera and chat for a group of friends who game
together. A Rust server (axum + tokio, `src/`) only relays WebRTC signaling and
chat over WebSocket and stores nothing; media goes peer to peer (mesh).
Pages are plain HTML/JS embedded in the binary (`static/`, the room script split
in `static/room/` and concatenated in `ROOM_JS` order in `src/main.rs`). A
workspace in `desktop/` holds the Windows Tauri 2 app (`cpx-call-desktop`, which
loads the site and adds global shortcuts, overlay, tray and native GPU screen
sharing + WASAPI audio) and the standalone 100% native Rust client (`cpx-app`
in Slint, plus shared crates `cpx-core`, `cpx-rtc` and `cpx-voice`).
Details: [docs/ARQUITETURA.md](docs/ARQUITETURA.md) and [docs/nativo/README.md](docs/nativo/README.md).

## How we work

- Talk to the maintainer in **Brazilian Portuguese**. Code comments in English;
  user-facing text, commits and PRs in Portuguese.
- Branch from `development` (`feat/`, `fix/`, `chore/`), PR to `development`,
  never to `main`. `main` only receives `development` via PR. CODEOWNERS review.
- New bugs/ideas often arrive mid-task: park the current work on its branch
  (commit), fix the new thing on its own branch + PR, then resume.
- Before a PR: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` (also inside `desktop/` when it changed — CI runs both, on Linux
  and Windows). Then **test in a real browser** with two or more people and look
  at screenshots; say in the PR what was and wasn't tested.
- Principles: light for whoever is gaming (no extra CPU/GPU for the sharer),
  the server stores nothing, minimal dependencies, follow the design in
  `docs/design/` and the tokens in `static/common.css`.
- New file in `static/room/` → add it to `ROOM_JS` in `src/main.rs`.
  Static changes need a rebuild (files are embedded).

## Machines

| | Windows (main) | Pop!_OS (notebook) |
|---|---|---|
| Server (`cargo run`) | yes | yes |
| `desktop/` Tauri app, `desktop/examples/captura.rs` | yes (needs VS Build Tools C++) | no: Windows-only APIs (keyboard hook, WGC, Media Foundation) |
| `desktop/` native crates (`cpx-core`, `cpx-rtc`, `cpx-voice`, `cpx-app`) | yes | yes (X11/Wayland, PulseAudio/PipeWire, Slint) |
| Shell quirks | Windows PowerShell 5.1: no `&&`, use `;` or `if ($?) {}` | bash |

Browser testing with Playwright: on Pop!_OS port 3000 is often taken by
another project, so run the server with `PORT=3001`. On Windows only Edge is installed, so use
`playwright-core` with `channel: 'msedge'`. Fake media: Edge's default fake
camera stops after ~1 s, so feed a `.y4m` file with
`--use-file-for-fake-video-capture=<absolute path>`; the fake screen capture is
a green test card, so override `getDisplayMedia` to return
`canvas.captureStream()` when a realistic picture matters.

**Windows: Smart App Control** (ligado no PC principal desde 26/11) bloqueia
binários recém-compilados sem assinatura, **de forma intermitente**: o
`cargo-fmt` sempre, DLLs de macros do `desktop/` e às vezes o `call-app.exe`
do servidor ("Uma política de Controle de Aplicativo bloqueou este arquivo").
Use `rustfmt --edition 2021 --check src/main.rs` no lugar do `cargo fmt`;
`cargo clippy`/`cargo test` costumam rodar; se o servidor não abrir, tente de
novo ou teste no Pop!_OS. O CI compila e testa o app.

## Releases

- Site: production at https://cpx-call.fly.dev, deployed by hand with `fly deploy` from `main`.
- Windows app (Tauri): bump the version in `desktop/tauri.conf.json`,
  `desktop/Cargo.toml` and `desktop/Cargo.lock` (`cd desktop && cargo update -w`),
  add a `## X.Y.Z` section on top of `desktop/NOVIDADES.md` (it becomes the
  release text, for users, in Portuguese), and merge to `main`.
  `.github/workflows/app-windows.yml` checks whether `app-vX.Y.Z` already exists;
  if it's a new version, it builds, creates the tag and publishes
  `CPX-Call-Windows.exe` + `latest.json` automatically (pushing `app-vX.Y.Z`
  manually still works too).
- Standalone native Rust app (`cpx-app.exe`, Slint, zero WebView2): built via
  `.github/workflows/app-nativo-windows.yml` (manual `workflow_dispatch` on
  `main` or tag `nativo-v*`), publishing `cpx-call-nativo-windows-x64.zip` as a
  downloadable Actions artifact.
- Code signing: free via SignPath Foundation, wired in the workflow but skipped
  until the repository variables in [docs/APP-WINDOWS.md](docs/APP-WINDOWS.md) exist.

## Estado atual

_Atualizado em 2026-12-31._

- **Produção (`main`, `2768413`, deployado no Fly.io com TURN ativo `TURN_KEY_ID` + `TURN_KEY_API_TOKEN`; app Windows Tauri `app-v0.7.1` publicado com auto-update):**
  - **TURN em produção:** `TURN_KEY_ID` e `TURN_KEY_API_TOKEN` já configurados no Fly.io (`cpx-call`) para relay automático quando P2P direto não fecha.
  - **Compartilhamento de tela e lives (PRs #288–#308):** captura e encoding H.264 nativo na GPU via `str0m` + Media Foundation (`desktop/src/share/` + `desktop/rtc`), seletor nativo estilo Discord com miniaturas de telas e janelas, áudio isolado por janela via WASAPI Process Loopback + Opus (sem eco da call) com correção do `PROPVARIANT` (PR #304), e controle de bitrate estável.
  - **Mobile:** layout dedicado com 3 abas, áudio sem pipocos e compartilhamento de tela (no iOS, funciona em segundo plano pelo Safari; PWA na tela de início é limitado pelo sistema operacional da Apple).
  - **Workflows nativos Windows e Linux:** `.github/workflows/app-nativo-windows.yml` (`cpx-call-nativo-windows-x64.zip`) e `.github/workflows/app-nativo-linux.yml` (`cpx-call-nativo-linux-x64.tar.gz`).
- **App 100% nativo em Rust (`cpx-app`, Slint 1.19 + `cpx-core` + `cpx-rtc` + `cpx-voice`, zero WebView2/JS):**
  - **Visual e telas modulares (PRs #304, #307, #309):** fontes `Inter` e `JetBrains Mono` embutidas, `renderer-skia` + barra escura Win32 (`DwmSetWindowAttribute`), Home (Amigos, Pendentes, DMs com emojis/GIFs inline, Ativo agora), Grupos estilo Discord (chat rico com agrupamento/datas/imagens/print/arquivo/GIF/lightbox, painel de Membros retrátil, ocupantes por sala de voz, gestão completa de grupo: renomear, ícone, convite, apagar/sair, remover canais/salas/membros) e Sala (entrada automática na voz, cartões centralizados, `.live-pill` com mute de som da tela ao vivo, troca de qualidade ao vivo, lista de espectadores, tela cheia + volume de tela, trancar/expulsar dono e modal Denunciar).
  - **Recursos nativos Windows em paridade 100% com o app Tauri:**
    - **Overlay nativo Win32 no jogo** (`desktop/app/src/overlay.rs`): janela transparente, sempre no topo, click-through (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`), zero WebView2, borda verde ao falar, foto real, e todas as **5 posições** (`tl`, `tr`, `bl`, `br` e `mid` *"No meio da tela (zoeira)"*).
    - **Soundpad customizado** (`desktop/app/src/soundpad.rs`): 6 sons embutidos + importação de `.wav` locais (decodificador/reamostrador 48 kHz puro em Rust), persistência em disco, botão Parar, anúncio na sala e atalhos globais por som.
    - **Voz, atalhos e shell Windows:** medidor de microfone ao vivo (VU meter), gravador interativo de atalhos (PTT, mutar, fone), iniciar silencioso na bandeja (`--bandeja`), fechar para a bandeja, avisos WinRT configuráveis, verificador de atualizações no GitHub Releases, foto e banner de perfil sincronizados na sala e no overlay, e **câmera nativa Windows** via Media Foundation (`desktop/app/src/camera.rs` + 4º transceiver `TrackKind::Camera` no `MeshRtc`).
- **Câmera em tela cheia e virar a câmera (branch `feat/camera-tela-cheia-e-virar`, só no site, que o app Tauri e o celular carregam):** `static/room/camera-cheia.js` (tela cheia, espelhar, girar e preencher, só para quem vê) e `flipCamera()` em `camera.js` (frente/trás no celular, próxima câmera no PC). Falta testar em Android e iPhone de verdade e levar para o `cpx-app`.
- **Testar contas localmente:** `DATABASE_PATH=<arquivo>`,
  `GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET` com qualquer valor e
  `PUBLIC_URL=http://localhost:3000`; criar usuários e sessões direto no
  SQLite (`token_hash` = SHA-256 do token) e mandar o cookie `cpx_sessao`.
- **Ainda em aberto (produção / infra):**
  - **Assinatura do instalador:** falta a inscrição na SignPath (o mantenedor faz).
  - **Testes reais em campo:** validar o novo `cpx-app.exe` (paridade 100%) no Windows com jogos e amigos (overlay no jogo, câmera Media Foundation, soundpad WAV, gestão de grupo, live com troca de qualidade e mute ao vivo).

## Próximos passos

0. **Validar em campo o `cpx-app.exe` (paridade 100% no Windows):** testar overlay nos 5 cantos (incluindo "No meio da tela"), câmera, soundpad WAV, live com mute/troca de qualidade, gestão de grupo, foto de perfil e bandeja `--bandeja`.
1. **Substituir o instalador Tauri pelo `cpx-app` 1.0:**
   - empacotar `cpx-app.exe` em instalador NSIS (`currentUser`, mesmo `identifier`) + auto-updater embutido para migrar usuários do Tauri `0.7.1` automaticamente;
   - pacotes Linux (AppImage / `.deb`) + encode/decode por hardware no Linux (VA-API / Vulkan Video) e câmera nativa no Linux (PipeWire/V4L2);
   - decodificador VP8 opcional no `cpx-app` (fallback para navegadores antigos que recusem H.264).
2. **Atividade dos amigos (#260):** conexões opcionais (Spotify via OAuth, LoL / jogos via detecção local no app Windows) respeitando privacidade e servidor leve.
3. **Segurança / ECA Digital** + issues `#153` e `#154`: consulta jurídica sobre registros mínimos.
4. **Clipes no app (#103):** buffer circular dos últimos ~30 s em RAM sobre o pipeline GPU → MP4 sem recodificar.
5. **Ideias para devs:** quadro colaborativo (#127), código no chat (#128), cartões do GitHub (#129) e apontar sobre a tela (#130).
