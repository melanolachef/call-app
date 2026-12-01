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
Windows app (`desktop/`, Tauri 2) loads the site and adds global push-to-talk.
Details: [docs/ARQUITETURA.md](docs/ARQUITETURA.md).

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
| `desktop/` app, `desktop/examples/captura.rs` | yes (needs VS Build Tools C++) | no: Windows-only APIs (keyboard hook, Windows Graphics Capture, Media Foundation) |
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
- Windows app: bump the version in `desktop/tauri.conf.json` and
  `desktop/Cargo.toml`, add a `## X.Y.Z` section on top of
  `desktop/NOVIDADES.md` (it becomes the release text, for users, in
  Portuguese), and merge to `main`. `.github/workflows/app-windows.yml` checks
  whether `app-vX.Y.Z` already exists; if it's a new version, it builds, creates
  the tag and publishes `CPX-Call-Windows.exe` + `latest.json` automatically
  (pushing `app-vX.Y.Z` manually still works too).
- Code signing: free via SignPath Foundation, wired in the workflow but skipped
  until the repository variables in [docs/APP-WINDOWS.md](docs/APP-WINDOWS.md) exist.

## Estado atual

_Atualizado em 2026-12-01._

- **Produção (`main`, PR #270 mergeado em 30/11, app Windows `app-v0.6.0`):** tudo até o pacote de 30/11 (contas, amigos, DMs agrupadas, grupos estilo Discord com vários canais de texto + GIF/emoji + mover participante entre salas de voz, botão Acordar, som de saída, painel de qualidade estilo Discord, supressão de ruído IA Leve/Forte, bandeja, autostart, avisos, overlay no jogo + "no meio da tela", soundpad com atalhos, release automático do app Windows, etapa 1 em `desktop/src/share/` e etapa 2 em `desktop/rtc` + `{ native: ... }` em `webrtc.js`).
- **Branch `feat/nativo-compartilhar` (01/12) — App nativo em Rust (Etapa 3 + núcleo completo + app standalone Slint):**
  - **`cpx-rtc` (`desktop/rtc/`):** `ShareSession` + `FramePusher`/`AudioPusher` em thread dedicada, áudio Opus 48 kHz estéreo, cliente **TURN UDP** (RFC 5766) sans-IO em Rust puro (`turn.rs`), **malha bidirecional de 4 transceivers** (`MeshRtc` em `mesh.rs`, compatível com navegadores para tela/som/voz/câmera) e receptor `{ native: ... }` (`NativeReceiver` em `native_recv.rs`). **18 testes passando.**
  - **`cpx-core` (`desktop/core/`):** protocolo completo do CPX Call, cliente WebSocket com reconexão exponencial (`RoomClient`), cliente HTTP/HTTPS (`ApiClient` sobre `rustls`), armazenamento local JSON (`AppConfig`) e código de amigo (`XXXX-XXXX` compatível com `src/presence.rs`). **5 testes passando.**
  - **`cpx-voice` (`desktop/voice/`):** motor de voz full-duplex em Rust (`VoiceEngine`), jitter buffer adaptativo com PLC (`JitterBuffer`), mixer multi-peer com volume individual + VAD + soundpad (`AudioMixer`/`SoundpadMixer`), supressão de ruído neural **RNNoise em Rust puro** (`nnnoiseless`), **Opus real** via `libopus.so.0` dinâmico no Linux (`codec.rs`), e E/S de áudio via `libpulse-simple.so.0` dinâmico no Linux (PulseAudio/PipeWire sem `-dev`). **6 testes passando.**
  - **`cpx-app` (`desktop/app/`):** cliente desktop **100% nativo em Rust (zero WebView2/JS)** usando **Slint 1.19** (`ui/app.slint` com tokens do design, Lobby, Amigos, Salas recentes, Sala com palco de vídeo ao vivo, lista de participantes/telas, chat e Configurações) + decodificador/codificador **OpenH264** (`video.rs`) + motor completo (`engine.rs`). Compilado e testado no Pop!_OS Linux (`desktop/target/debug/cpx-app`).
  - **Ponte Tauri no app Windows (`desktop/src/native_share.rs` + `static/room/`):** 8 comandos Tauri ligando `Sharer` + `ShareSession` (incluindo TURN e `nativeAudio` na recepção), toggle beta no `#share-dialog` e em Configurações › App para Windows, `isSharing()` unificado e teste E2E real em Chromium com 2 participantes.
  - **CI (`.github/workflows/ci.yml`):** atualizado para rodar `clippy` e `test` nos 4 crates nativos (`cpx-rtc`, `cpx-core`, `cpx-voice`, `cpx-app`) no Linux e `--workspace` no Windows.
- **Testar contas localmente:** `DATABASE_PATH=<arquivo>`,
  `GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET` com qualquer valor e
  `PUBLIC_URL=http://localhost:3000`; criar usuários e sessões direto no
  SQLite (`token_hash` = SHA-256 do token) e mandar o cookie `cpx_sessao`.
- **Revisão de segurança de 26/11:** 15 problemas; corrigidos #8, #12 e
  #13. O mais grave restante é a fila cheia expulsar quem recebe em vez de quem
  inunda (`rooms.rs`).
- **Produção sem TURN:** falta pôr `TURN_KEY_ID`/`TURN_KEY_API_TOKEN` (já
  seguro depois do #167; criar alerta de gastos na Cloudflare antes).
- **Falta testar:** build completo do `desktop/` no Windows (CI) e teste real com
  GPU/jogo na branch `feat/nativo-compartilhar`, Android/iPhone reais e "relay"
  numa rede que bloqueie P2P; confirmar deploy no Fly.
- **Celular compartilhando tela:** o Safari do iOS 27 tem `getDisplayMedia`
  (iPhone já pode pelo site); Android não (precisaria de app nativo). A
  mensagem em `static/room/inicio.js` diz errado "precisa de HTTPS".
- **Assinatura do instalador:** falta a inscrição na SignPath (o mantenedor faz).

## Próximos passos

0. **Agora:** abrir PR da `feat/nativo-compartilhar` → `development` para validar o build/clippy/testes do `desktop/` completo no Windows e Linux (CI); testar `cpx-app` ao vivo no Pop!_OS e a captura GPU real no Windows; próximos incrementos do nativo: captura real de tela/monitor no Linux (Portal ScreenCast + PipeWire/X11) e no Windows (escolha de monitor/janela + WASAPI process loopback para som do jogo + WASAPI mic/saída + Opus no Windows), decodificador VP8 (para assistir navegadores sem H.264), câmera nativa, atalhos globais no `cpx-app` e empacotamento (`cargo-packager`). Em paralelo: corrigir o resto da revisão de segurança (fila/inundação, pong, sala trancada ao reconectar, TURN por conexão, expulsão); confirmar deploy no Fly; #153 e #154.
1. **App nativo ("o mais Rust possível"):** toda a espinha dorsal já está de pé e testada (`cpx-core` + `cpx-rtc` com TURN/áudio/MeshRtc + `cpx-voice` com RNNoise/Opus/JitterBuffer/Mixer/PulseAudio + `cpx-app` standalone em Slint 1.19 + OpenH264). Faltam as integrações específicas de hardware/SO acima (WASAPI áudio no Windows, PipeWire ScreenCast no Linux, VP8, câmera e empacotamento) para substituir o Tauri em produção.
2. **Atividade dos amigos (#260):** desenhar conexões opcionais (Spotify via OAuth, LoL / jogos via detecção local no app Windows) respeitando privacidade e servidor leve.
3. **Segurança / ECA Digital** (discussão em aberto): fechar acesso ao grupo, moderação, denúncia, termos/idade; registros mínimos só depois de consulta jurídica.
4. **Soundpad, depois:** botão no celular.
5. **Clipes no app** (#103, estudo): buffer dos últimos ~30 s já codificados em RAM sobre o pipeline da fase 1, tecla → MP4 pelo Media Foundation.
6. **Ideias para devs:** quadro colaborativo estilo Excalidraw (#127), código no chat (#128), cartões do GitHub (#129) e apontar sobre a tela compartilhada (#130).
