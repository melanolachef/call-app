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
  Portuguese), merge to `main`, then the maintainer pushes a tag
  `app-vX.Y.Z`; `.github/workflows/app-windows.yml` builds and publishes
  `CPX-Call-Windows.exe` (the lobby's download link always points to the latest).
- Code signing: free via SignPath Foundation, wired in the workflow but skipped
  until the repository variables in [docs/APP-WINDOWS.md](docs/APP-WINDOWS.md) exist.

## Estado atual

_Atualizado em 2026-11-30._

- **main = development (#254, 30/11), app Windows `app-v0.6.0` publicado.**
  Entrou entre 28 e 30/11:
  - **App 0.4.0** (#226, #231–#236): novidades da versão no release
    (`desktop/NOVIDADES.md`), atalhos configuráveis do microfone/fone
    (`set_shortcuts`), supressão de ruído por IA (RNNoise), chat agrupado,
    DMs agrupadas com foto e separador de dia, lista de membros estilo Discord.
  - **App 0.5.0** (#238–#243): bandeja do sistema, abrir com o Windows,
    avisos do Windows, instância única, overlay no jogo, atalho por som no
    soundpad, supressão **Forte (GTCRN)** que tira até violão, Palco do
    celular (#137).
  - **App 0.6.0** (#245–#255): etapa 1 do compartilhamento de tela nativo
    (`desktop/src/share/` + `examples/captura.rs`, captura WGC + H.264 na GPU
    com remoção de NAL 12 e controle ao vivo de bitrate/IDR); a sala virou a
    call (#246); mandar print no chat do grupo (#247); correção de zoom do
    ícone do grupo (#248); telas novas de Amigos e Grupo (#250, #251); som de
    entrada mais alto e overlay "No meio da tela" (#252); abrir Início sem
    sair da call (#255).
- **PR aberto #256 (`chore/release-automatico-app`):** CI verde, esperando
  revisão/merge. Automatiza a criação da tag e publicação do release do app
  Windows no merge na `main`.
- **Issues novas abertas em 30/11:** #257 painel de qualidade ao clicar em
  compartilhar tela (estilo Discord) · #258 vários canais de texto no grupo ·
  #259 GIF e emoji no chat do grupo · #260 ideia de mostrar atividade dos
  amigos (Spotify, LoL, etc.).
- **Testar contas localmente:** `DATABASE_PATH=<arquivo>`,
  `GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET` com qualquer valor e
  `PUBLIC_URL=http://localhost:3000`; criar usuários e sessões direto no
  SQLite (`token_hash` = SHA-256 do token) e mandar o cookie `cpx_sessao`.
- **Revisão de segurança de 26/11:** 15 problemas; corrigidos #8, #12 e
  #13. O mais grave restante é a fila cheia expulsar quem recebe em vez de quem
  inunda (`rooms.rs`).
- **Produção sem TURN:** falta pôr `TURN_KEY_ID`/`TURN_KEY_API_TOKEN` (já
  seguro depois do #167; criar alerta de gastos na Cloudflare antes).
- **Falta testar:** Android/iPhone reais (o #202 só se confirma num iPhone) e
  "relay" numa rede que bloqueie P2P; confirmar se o deploy no Fly foi feito
  depois do #254.
- **Celular compartilhando tela:** o Safari do iOS 27 tem `getDisplayMedia`
  (iPhone já pode pelo site); Android não (precisaria de app nativo). A
  mensagem em `static/room/inicio.js` diz errado "precisa de HTTPS".
- **Assinatura do instalador:** falta a inscrição na SignPath (o mantenedor faz).

## Próximos passos

0. **Agora:** revisar e mergear #256 (release automático do app); avançar na
   **etapa 2 do compartilhamento de tela nativo** (`str0m` + ponte de
   sinalização `{ native: ... }` no `webrtc.js`); confirmar o deploy no Fly;
   fechar pendências do #229, da revisão de segurança (fila/inundação, pong,
   sala trancada ao reconectar, TURN por conexão, expulsão), #153 (primeira
   vez), #154 (operação) e #257–#259.
1. **Fase 1 do app nativo ("o mais Rust possível"):** etapa 1 (captura +
   H.264 na GPU em `desktop/src/share/`) já está na `main` (#245).
   Etapa 2: enviar os quadros H.264 com `str0m` numa conexão extra por pessoa
   que assiste, sinalizada pelo mesmo WebSocket (`{ native: ... }`, a página
   faz a ponte; `webrtc.js` abre um segundo `RTCPeerConnection` que só
   responde). Quem assiste não muda.
   Depois: som da tela (process loopback WASAPI), voz em Rust (cpal + Opus), e
   por fim interface nativa (Slint) no lugar do WebView2.
   **Linux (#141) vem por esse caminho:** o WebKitGTK do Ubuntu/Pop não tem
   WebRTC, então o app Tauri não serve lá; o cliente nativo é escrito para
   Windows e Linux desde o início (parte comum: WebRTC, sinalização, voz,
   interface; por sistema: captura/encoder e atalhos globais). Estudo de
   todas as fases em [docs/nativo/](docs/nativo/).
2. **Segurança / ECA Digital** (discussão em aberto): a ANPD suspendeu o vídeo
   do Discord no Brasil em ago/2026 porque a plataforma não vê as transmissões.
   Proposta: fechar o acesso ao grupo (login do Google + lista), moderação pelo
   dono da sala, botão "Denunciar" com o que quem denuncia viu, termos/idade;
   registros mínimos só depois de consulta jurídica.
3. **Soundpad, depois:** botão no celular.
4. **Clipes no app** (#103, estudo): buffer dos últimos ~30 s já codificados
   em RAM sobre o pipeline da fase 1, tecla → MP4 pelo Media Foundation.
   Medir o custo com jogo rodando antes; se pesar, abandonar.
5. **Ideias registradas:** painel de qualidade ao compartilhar (#257), vários
   canais de texto no grupo (#258), GIF/emoji no chat do grupo (#259),
   atividade dos amigos via API (#260). Para devs: quadro colaborativo estilo
   Excalidraw (#127), código no chat (#128), cartões do GitHub (#129) e apontar
   sobre a tela compartilhada (#130).
