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

_Atualizado em 2026-12-07._

- **Produção (`main`, PR #301 mergeado e deployado no Fly em 07/12; app Windows `app-v0.7.0` publicado com auto-update):**
  - **Compartilhamento de tela e lives (PRs #288, #289, #290, #292, #293, #294, #299):** captura e encoding H.264 nativo na GPU via `str0m` + Media Foundation (`desktop/src/share/` + `desktop/rtc`), seletor nativo estilo Discord com miniaturas de telas e janelas, áudio isolado por janela via WASAPI Process Loopback + Opus (sem eco da call), correção da espiral de queda de bitrate (`0.85x` TWCC removida em `desktop/rtc/src/bitrate.rs`), warmup de 4 s + piso contra outliers ao entrar novo espectador (`desktop/rtc/src/viewer.rs`) e orçamento de upload de 10 Mbps + `x-google-min-bitrate=600` + auto-recovery no navegador (`static/room/compartilhar.js`, `webrtc.js`).
  - **Mobile (PRs #295, #297 e anteriores):** layout dedicado estilo app com 3 abas e player tela cheia, correção de pipocos no áudio (AudioContext ocioso, DTX, jitter buffer e prioridade de voz), entrada na sala sem entrar automaticamente na voz e botão de compartilhar tela restaurado no Android e iOS.
  - **Servidor e segurança (`b2fd3b7`):** corrigidos os pontos pendentes da revisão de segurança de 26/11 (inundação de fila sem expulsar quem recebe, timeout de pong, sala trancada ao reconectar, cota TURN por conexão e expulsão), páginas `/termos` e `/privacidade` + `src/limits.rs` ativos, e suporte a `GET /auth/google?app_port=<porta>` em `src/contas.rs` para login Google em 1 clique no app nativo.
  - **Salas, grupos e app Tauri `0.7.0`:** contas, amigos, DMs, grupos estilo Discord com vários canais de texto + GIF/emoji + mover participante entre salas, botão Acordar, som de saída, supressão de ruído IA Leve/Forte, bandeja, autostart, avisos, overlay no jogo + "no meio da tela", soundpad com atalhos e release automático `app-v0.7.0` com `latest.json` assinado.
- **App 100% nativo em Rust (`cpx-app`, mergeado na `main` via PR #298; artefato `cpx-call-nativo-windows-x64.zip` ~9,6 MB gerado na `main`):**
  - **`cpx-core` (`desktop/core/`):** protocolo completo, WebSocket com reconexão exponencial, cliente HTTP/HTTPS (`rustls`), contas/grupos/DMs, `AppConfig` em JSON e código de amigo.
  - **`cpx-rtc` (`desktop/rtc/`):** `ShareSession` + `FramePusher`/`AudioPusher`, TURN UDP (RFC 5766) sans-IO em Rust puro, `MeshRtc` bidirecional de 4 transceivers, `NativeReceiver` com STUN/TURN e controlador de bitrate sem espiral de queda + warmup de 4 s.
  - **`cpx-voice` (`desktop/voice/`):** motor full-duplex com `rusty-opus` (**Opus 100% em Rust puro** no Windows e Linux), `nnnoiseless` (RNNoise), jitter buffer adaptativo com PLC, mixer multi-peer + VAD + soundpad, WASAPI nativo no Windows (mic, saída e Process Loopback) e PulseAudio/PipeWire no Linux, com seletor de dispositivos de áudio.
  - **`cpx-app` (`desktop/app/`):** cliente standalone em **Slint 1.19** (Royalty-Free 2.0, zero WebView2/JS) para Windows e Linux — encode GPU WGC+D3D11+Media Foundation e decode GPU Media Foundation D3D11VA no Windows, X11 MIT-SHM + Wayland Portal ScreenCast + OpenH264 no Linux, atalhos globais Win32 / XInput2 / evdev, bandeja do sistema + instância única + deep link `cpxcall://`, notificações WinRT/`notify-send`, login Google 1-clique via `app_port` e workflow `.github/workflows/app-nativo-windows.yml`.
- **Testar contas localmente:** `DATABASE_PATH=<arquivo>`,
  `GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET` com qualquer valor e
  `PUBLIC_URL=http://localhost:3000`; criar usuários e sessões direto no
  SQLite (`token_hash` = SHA-256 do token) e mandar o cookie `cpx_sessao`.
- **Ainda em aberto (produção / infra):**
  - **Produção sem TURN:** falta pôr `TURN_KEY_ID`/`TURN_KEY_API_TOKEN` no Fly (criar alerta de gastos na Cloudflare antes).
  - **Assinatura do instalador:** falta a inscrição na SignPath (o mantenedor faz).
  - **Testes reais em campo:** validar `cpx-app.exe` no Windows com jogos e amigos, live com 2+ espectadores na `0.7.0`, Android/iPhone reais e "relay" numa rede que bloqueie P2P.
  - **Detalhe menor no site:** a mensagem em `static/room/inicio.js` quando `!navigator.mediaDevices?.getDisplayMedia` ainda fala só em "precisa de HTTPS ou localhost".

## Próximos passos

0. **Validar em campo (`app-v0.7.0` + `cpx-app.exe` + mobile):** testar `cpx-app.exe` no Windows com jogos/amigos (login Google 1-clique, WASAPI voz/loopback, captura GPU, assistir live, atalhos globais e bandeja), confirmar estabilidade da live com 2+ espectadores e testar compartilhamento no celular.
1. **Levar o `cpx-app` (100% Rust) para a `1.0` e substituir o Tauri:**
   - instalador NSIS + auto-updater (`cargo-packager`, mesmo `identifier` para migração transparente a partir do Tauri `0.7.0`) e pacotes Linux (AppImage / `.deb`);
   - decodificador VP8 no `cpx-app` (para assistir navegadores que não enviam H.264);
   - câmera nativa (Media Foundation no Windows; Portal Camera + PipeWire no Linux);
   - encode/decode por hardware no Linux (VA-API / Vulkan Video);
   - atualizar o texto "Sobre" em `desktop/app/ui/app.slint` para citar também os backends do Windows.
2. **Atividade dos amigos (#260):** desenhar conexões opcionais (Spotify via OAuth, LoL / jogos via detecção local no app Windows) respeitando privacidade e servidor leve.
3. **Segurança / ECA Digital** (discussão em aberto) + issues pendentes `#153` e `#154`: fechar acesso ao grupo, moderação, denúncia, termos/idade; registros mínimos só depois de consulta jurídica.
4. **Soundpad, depois:** botão no celular.
5. **Clipes no app** (#103, estudo): buffer dos últimos ~30 s já codificados em RAM sobre o pipeline da GPU, tecla → MP4 sem recodificar.
6. **Ideias para devs:** quadro colaborativo estilo Excalidraw (#127), código no chat (#128), cartões do GitHub (#129) e apontar sobre a tela compartilhada (#130).
