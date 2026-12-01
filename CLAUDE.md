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
- **Branch `feat/nativo-compartilhar` (01/12) — Etapa 3 do compartilhamento nativo:**
  - `cpx-rtc` (`desktop/rtc/src/session.rs`): novo `ShareSession` + `FramePusher` em thread dedicada (comandos sem bloqueio, fila limitada para P-frames preservando keyframes, zero overhead quando ninguém assiste, 13 testes passando).
  - `desktop/` (`desktop/src/native_share.rs`, `desktop/src/share/sharer.rs`, `desktop/src/share/mod.rs`, `desktop/src/main.rs`, `desktop/src/tray.rs`, `desktop/build.rs`, `desktop/capabilities/remote.json`): 8 comandos Tauri (`native_share_available`, `native_share_start`, `native_share_stop`, `native_share_update_quality`, `native_share_add_viewer`, `native_share_remove_viewer`, `native_share_answer`, `native_share_candidate`), `SharerControl` cloneable para PLI/BWE direto em Rust sem cruzar a WebView, ajuste proporcional à resolução do monitor (`fit_dimensions`, sem upscaling, dimensões pares), troca de qualidade ao vivo preservando os viewers conectados e limpeza ao sair pela bandeja.
  - Página (`static/room/`, `static/room.html`, `static/configuracoes.js`, `static/lobby.js`): ponte completa do emissor nativo (toggle beta no `#share-dialog` e em Configurações › App para Windows, suporte a `answer`/ICE bidirecional com tag `role`, aviso para Firefox sem OpenH264, métricas de recepção lendo `nativePc`, e `isSharing()` unificado).
  - Testado no Linux com `cargo fmt`/`clippy`/`test` (88 testes do servidor + 13 do `cpx-rtc`), `node --check` em todos os scripts e teste ponta a ponta no Chromium real com 2 participantes (`#share-dialog`, vídeo ao vivo sobre `{ native: ... }`, troca de qualidade ao vivo, Configurações e parada limpa). Falta validar o build completo do `desktop/` no Windows (CI) e captura real de GPU no PC Windows.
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

0. **Agora:** abrir PR da `feat/nativo-compartilhar` → `development` para validar o build/clippy/testes do `desktop/` no Windows (CI), testar captura GPU real no Windows com jogo aberto (e preparar `app-v0.7.0` quando validado); avançar para **som da tela nativo (WASAPI process loopback)** e escolha de monitor/janela; corrigir o resto da revisão de segurança (fila/inundação, pong, sala trancada ao reconectar, TURN por conexão, expulsão); confirmar deploy no Fly; #153 (primeira vez) e #154 (operação).
1. **Fase 1 do app nativo ("o mais Rust possível"):** etapas 1 (`desktop/src/share/`), 2 (`desktop/rtc` + `{ native: ... }`) e 3 (`ShareSession` + comandos Tauri + ponte na página em `feat/nativo-compartilhar`) prontas. Próximo: som da tela (process loopback WASAPI), escolha de monitor/janela, voz em Rust (cpal + Opus) e interface nativa (Slint). **Linux (#141)** vem por esse mesmo caminho (`docs/nativo/`).
2. **Atividade dos amigos (#260):** desenhar conexões opcionais (Spotify via OAuth, LoL / jogos via detecção local no app Windows) respeitando privacidade e servidor leve.
3. **Segurança / ECA Digital** (discussão em aberto): fechar acesso ao grupo, moderação, denúncia, termos/idade; registros mínimos só depois de consulta jurídica.
4. **Soundpad, depois:** botão no celular.
5. **Clipes no app** (#103, estudo): buffer dos últimos ~30 s já codificados em RAM sobre o pipeline da fase 1, tecla → MP4 pelo Media Foundation.
6. **Ideias para devs:** quadro colaborativo estilo Excalidraw (#127), código no chat (#128), cartões do GitHub (#129) e apontar sobre a tela compartilhada (#130).
