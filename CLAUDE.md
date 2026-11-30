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

_Atualizado em 2026-11-28._

- **main = development (#225, 27/11).** Além do que já estava no ar (contas
  1–4, amigos, mensagens diretas, foto/GIF no chat por P2P, dono da sala,
  Denunciar + 13+, CSP, limites, `/privacidade`, `/termos`, `/apoiar`), entrou
  de 26 a 27/11: #201–#207 (Sair sem perguntar, celular ouve mesmo mudo,
  `open_url`, Ctrl+Shift+D, som de compartilhar, chat ajustável, cards do
  Discord); grupos com a lógica do Discord e ícone (#209:
  `GET /api/grupos/{id}/agora`, `?nick=` na WebSocket, voz segue ao trocar de
  sala via `sessionStorage voz-continua`); trocar a tela sem parar a
  transmissão (#212, #219); app se atualiza sozinho (#213); GIF no perfil
  (#214); abrir foto/link no app não tira da call (#217); clicar numa sala do
  grupo já entra na voz (#220); ver outro grupo sem sair da call, chat do
  grupo e membros na lateral (#224). Deploy no Fly: confirmar se foi feito
  depois do #225.
- **App Windows `app-v0.3.0`** publicado em 27/11 (Latest).
- **PR aberto #226:** novidades da versão no release do app
  (`desktop/NOVIDADES.md`, passo novo ao subir a versão).
- **PRs abertos de 28/11 (CI verde, esperando revisão):** #231 escolher as
  teclas dos atalhos do microfone e do fone (#228; o lado do app precisa do
  app 0.4.0: comando `set_shortcuts`) · #232 supressão de ruído por IA
  (#227; RNNoise em WASM num AudioWorklet, `static/ruido/`, padrão, ~1,5% de
  um núcleo; CSP com `'wasm-unsafe-eval'`) · #233 chat da sala agrupa
  mensagens da mesma pessoa · #234 mensagens diretas com foto, agrupadas e
  separadas por dia (#233 e #234 são parte do #229).
- **#229, o que falta decidir:** lista de amigos (ação "Mensagem" direto na
  linha, nome verde), dois jeitos de adicionar amigo (código e @usuário) na
  mesma tela, o diálogo Amigos repetindo a página Amigos, mensagens diretas
  em janela (modal) em vez de painel como no Discord, e o Início com conta
  mostrando "Escolher nick" em vez do nick da conta.
- **Testar contas localmente:** `DATABASE_PATH=<arquivo>`,
  `GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET` com qualquer valor e
  `PUBLIC_URL=http://localhost:3000`; criar usuários e sessões direto no
  SQLite (`token_hash` = SHA-256 do token) e mandar o cookie `cpx_sessao`.
- **Revisão de segurança de 26/11:** 15 problemas; corrigidos #8, #12 e
  #13. A lista completa ficou na memória do agente no outro computador; o
  mais grave é a fila cheia expulsar quem recebe em vez de quem inunda
  (`rooms.rs`).
- **Produção sem TURN:** falta pôr `TURN_KEY_ID`/`TURN_KEY_API_TOKEN` (já
  seguro depois do #167; criar alerta de gastos na Cloudflare antes).
- **Falta testar:** app Windows com a CSP, Android/iPhone reais (o #202 só
  se confirma num iPhone) e "relay" numa rede que bloqueie P2P.
- **Celular compartilhando tela:** o Safari do iOS 27 tem `getDisplayMedia`
  (iPhone já pode pelo site); Android não (precisaria de app nativo). A
  mensagem em `static/room/inicio.js` diz errado "precisa de HTTPS".
- **Assinatura do instalador:** falta a inscrição na SignPath (o mantenedor faz).
- **Branch local `feat/compartilhar-nativo`** (só no Windows principal, ainda
  não enviada, 139 commits atrás da development): protótipo
  `desktop/examples/captura.rs` de captura + H.264 na
  GPU (Windows Graphics Capture → processador de vídeo D3D11 → encoder de
  hardware do Media Foundation). Medido numa RX 5500 XT: 31 FPS em 720p com
  4,5% de um núcleo, contra 11,9 FPS e 28,8% do Edge fazendo o mesmo.

## Próximos passos

0. **Agora:** revisar e mergear #226 e #231–#234; gerar o app 0.4.0 (traz
   `set_shortcuts`); confirmar o deploy; decidir o resto do #229 (acima);
   corrigir o resto da revisão de segurança (fila/inundação, pong, sala
   trancada ao reconectar, TURN por conexão, expulsão); #153 (primeira vez)
   e #154 (operação).
1. **Fase 1 do app nativo ("o mais Rust possível"):** ao clicar em
   "Compartilhar tela" dentro do app, o Rust captura e codifica (protótipo
   acima) e envia com `str0m` (proposta do estudo em docs/nativo) numa conexão extra por pessoa que assiste,
   sinalizada pelo mesmo WebSocket (a página faz a ponte). Quem assiste não
   muda. Ajuste pendente: encoder AMF em VBR de baixa latência (CBR enche o
   vídeo de NAL de preenchimento).
   Depois: voz em Rust (cpal + Opus), e por fim interface nativa (Slint ou
   egui + wgpu) no lugar do WebView2.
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
3. **Soundpad, depois:** botão no celular, atalhos por som no app Windows.
4. **Clipes no app** (#103, estudo): buffer dos últimos ~30 s já codificados
   em RAM sobre o pipeline da fase 1, tecla → MP4 pelo Media Foundation.
   Medir o custo com jogo rodando antes; se pesar, abandonar.
5. Ideias registradas: canais fixos do servidor iguais para todos (estilo
   servidor do Discord). Para devs: quadro
   colaborativo estilo Excalidraw (#127), código no chat (#128), cartões do
   GitHub (#129) e apontar sobre a tela compartilhada (#130).
