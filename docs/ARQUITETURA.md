# Arquitetura

Como o CPX Call funciona por dentro e por que ele é assim. Para rodar, veja
[HOSPEDAR.md](HOSPEDAR.md); para mexer no código, o [CONTRIBUTING.md](../CONTRIBUTING.md).

## Visão geral

```mermaid
flowchart LR
  subgraph Navegadores ou app
    A[Ana]
    B[Beto]
    C[Caio]
  end
  S[(Servidor Rust<br/>axum + tokio)]
  T[[TURN da Cloudflare<br/>opcional]]
  A <-- "sinalização e chat<br/>(WebSocket)" --> S
  B <-- WebSocket --> S
  C <-- WebSocket --> S
  A <== "tela, som, voz e câmera<br/>(WebRTC, P2P)" ==> B
  A <==> C
  B <==> C
  A -. "quando a rede bloqueia o P2P" .-> T
```

- **Servidor:** um binário Rust (axum + tokio) que entrega as páginas e
  repassa mensagens por WebSocket. Não lê o conteúdo nem guarda nada.
- **Mídia:** vai direto entre os participantes (WebRTC em *mesh*: cada par tem
  a sua conexão). STUN público do Google; com chave da Cloudflare, o servidor
  também entrega credenciais temporárias de TURN para quem não consegue
  conectar direto.
- **Estado:** salas só na memória (`HashMap` atrás de um `Mutex`), criadas na
  primeira entrada e apagadas quando a última pessoa sai. Até 12 pessoas por
  sala (`MAX_PEERS`).
- **Amigos (presença):** cada navegador guarda um segredo aleatório; o código de
  amigo é o SHA-256 dele (40 bits em base32, `XXXX-XXXX`). Na sala, a página
  manda `{"presence": {secret, nick}}` pelo WebSocket (ou `null` se invisível);
  o servidor recalcula o código e guarda "esse código está nesta sala" só em
  memória, enquanto a conexão existe. `GET /api/friends?codes=A,B` responde
  onde cada código está agora. Quem só conhece o código não consegue se passar
  pelo dono.

## Mapa do código

| Caminho | O que tem |
|---|---|
| [src/main.rs](../src/main.rs) | Rotas, páginas e arquivos embutidos no binário, `/api/rooms`, `/api/ice`, `/api/friends`, testes de ponta a ponta |
| [src/rooms.rs](../src/rooms.rs) | Salas em memória: entrar, sair, repassar, contar |
| [src/signaling.rs](../src/signaling.rs) | O WebSocket de cada participante, com ping a cada 25 s |
| [src/presence.rs](../src/presence.rs) | Amigos: código de amigo e quem está em que sala, só em memória |
| [src/ice.rs](../src/ice.rs) | Credenciais de TURN da Cloudflare, em cache por 12 h |
| [src/contas.rs](../src/contas.rs) / [src/contas/](../src/contas/) | Contas opcionais (Google OAuth + `app_port`), amigos, grupos, canais de texto e mensagens diretas em SQLite |
| [src/limits.rs](../src/limits.rs) | Limites contra abuso (rate limit por IP e por conta) |
| [static/](../static/) | Páginas (`index.html` = início, `room.html` = sala, `termos.html`, `privacidade.html`), estilos, layout mobile e scripts comuns |
| [static/room/](../static/room/) | O script da sala, um arquivo por assunto (veja abaixo) |
| [desktop/](../desktop/) | Workspace Rust: app Windows Tauri 2 (`.` — [APP-WINDOWS.md](APP-WINDOWS.md)) + cliente 100% nativo em Slint (`app/`, `core/`, `rtc/`, `voice/` — [docs/nativo/README.md](nativo/README.md)) |
| [docs/design/](design/) | O design das telas (Claude Design) |

O script da sala fica dividido em `static/room/`: `estado`, `sessao`
(perfil e sinalização), `webrtc`, `compartilhar`, `voz`, `camera`, `camera-cheia`, `ptt`
(apertar para falar e ponte com o app), `chat`, `emojis`, `notificacoes`,
`reacoes`, `lateral`, `interface` e `inicio`. O servidor junta os arquivos na
ordem de `ROOM_JS` em `src/main.rs` e entrega um único `/room.js`; eles
compartilham o mesmo escopo. **Arquivo novo precisa entrar nessa lista.**

## Grupos (como servidores do Discord)

Salas ficam dentro de grupos (`src/contas/grupos.rs`, banco SQLite). Quem é
membro é uma conta (`u:<id>`) ou um navegador (hash da chave que ele guarda,
`X-Cpx-Aparelho`). Ao abrir a WebSocket de uma sala de grupo, o navegador
manda também o nick (`/ws/<sala>?aparelho=…&nick=…`), que fica **só na
memória** enquanto a pessoa está lá. Com isso:

- `GET /api/grupos/{id}/agora` (só para membros) diz quem está em cada sala e
  quais membros estão online — as salas aparecem como canais de voz, com quem
  está em cada uma, e os membros em Online/Offline;
- trocar de sala dentro do mesmo grupo não pergunta nada (a não ser que você
  esteja transmitindo) e entra na voz da sala nova sozinho;
- `PUT /api/grupos/{id}/icone` (só o dono) guarda o ícone do grupo: só imagem
  embutida (`data:image/jpeg|png|webp`), nunca um link.
- **Chat do grupo (múltiplos canais de texto, #223 / #258, `src/contas/conversa.rs`):** vários canais de texto por grupo (criar, renomear e apagar, com `#geral` padrão), suporte a GIFs e emojis, guardado 30 dias como as mensagens diretas. `GET /api/grupos/{id}/mensagens` (as últimas 50, `?antes=<id>` para as anteriores, `?depois=<id>` para as novas), `POST` com `{"texto"}` e `DELETE .../mensagens/{msg}` (quem mandou ou o dono). Nada é empurrado: a página pergunta o que há de novo a cada 4 s enquanto o chat está na tela (`groupChat` em `static/grupos.js`, usado no Início e na sala). Fica no limite de pedidos das mensagens, não no da conta.
- **Gestão de call no grupo:** arrastar e mover participantes entre salas de voz (#266), botão **Acordar** com som de alerta (#267) e som de saída da call (#268).
- **Ver outro grupo ou o Início sem sair da call (#223):** na sala larga (≥ 1200 px),
  clicar noutro grupo ou no ícone do Início na coluna da esquerda não troca de
  página: um grupo mostra o #geral e os membros dele, o Início mostra Amigos e
  Ativo agora (componentes compartilhados em `static/amigos.js`), e a call
  continua (o quadro "Voz conectada · sala / grupo" e o botão "Ver call" voltam
  a ela). Entrar numa sala de voz ou na call de um amigo troca de sala levando
  a voz junto. "Online" é quem está numa call em qualquer sala de grupo
  (`Rooms::present_keys`).

## Protocolo

O cliente só manda uma coisa ao servidor: `{ "to": <id>, "data": <qualquer JSON> }`,
"entregue `data` ao participante `to`". O servidor responde com:

| Mensagem | Quando |
|---|---|
| `{"type":"welcome","id","peers","max"}` | Ao entrar: o seu número e quem já está na sala |
| `{"type":"peer-joined","id"}` / `{"type":"peer-left","id"}` | Alguém entrou ou saiu |
| `{"type":"signal","from","data"}` | Um `data` que outro participante mandou para você |
| `{"type":"full","max"}` | A sala está cheia |

Todo o resto vive dentro de `data` e só os clientes entendem: perfil
(`nick`, `photo`, `hwH264`), SDP (`description`), candidatos ICE
(`candidate`), `sharing`, `watch`, `voice`, `camera`, `camWatch`, `chat`,
`reaction`, `restart` e `native` (sinalização da conexão extra de compartilhamento
nativo na GPU via `str0m`).

Quem entra por último manda a *offer*, então cada par negocia uma vez só, com
quatro faixas fixas: **tela**, **som da tela**, **voz** e **câmera**. Começar ou
parar qualquer uma é só `replaceTrack()`, sem renegociar.

## Decisões técnicas

- **Visual:** segue o design em [docs/design/cpx-call-componentes.html](design/cpx-call-componentes.html) (componentes e sala; o início e o celular seguem os mesmos tokens de `static/common.css`). As fontes Inter e JetBrains Mono vêm do próprio servidor (`/fonts/`), e não do Google Fonts, para abrir o app não avisar terceiros de quem está online.
- **HTML/JS embutidos no binário com `include_str!` em vez de `tower-http`:** uma dependência a menos e um binário único. A desvantagem é que qualquer mudança no HTML exige recompilar.
- **ID da sala gerado no navegador (`crypto.getRandomValues`):** o servidor não precisa do crate `rand`. Salas com nome ganham um final aleatório (`churrasco-k3f9x2`) para estranhos não adivinharem.
- **Faixas `sendrecv` negociadas uma vez, por quem entra:** iniciar e parar o compartilhamento é só `replaceTrack()`. Assim não há colisão de offers e o padrão "perfect negotiation" fica dispensável.
- **H.264 só quando ajuda:** cada navegador detecta se codifica H.264 na placa de vídeo (Media Capabilities, `powerEfficient`) e avisa os outros junto com o nick. Quem compartilha só usa H.264 se tiver encoder de hardware e quem assiste não for Firefox (que depende de um plugin que pode faltar); senão, VP8, que funciona em todo navegador.
- **Qualidade:** quem compartilha escolhe resolução (480p, 720p, 1080p, 1440p), FPS (15, 30, 60) e a prioridade: Fluidez (`contentHint = "motion"`, `maintain-framerate`) ou Nitidez (`"text"`, `maintain-resolution`). O padrão é 720p a 30 FPS com Fluidez. Os limites ficam no encoder (`scaleResolutionDownBy`, `maxFramerate`, `maxBitrate` ≈ 0,09 bit por pixel por quadro, entre 0,8 e 6 Mb/s; 720p30 ≈ 2,5 Mb/s), o que funciona com qualquer captura, e muda na hora durante a transmissão.
- **Ajuste automático e estabilidade com vários espectadores:** se o encoder relatar que está limitado pela CPU por ~15 s (PC esquentando com o jogo), a transmissão desce um degrau a partir da escolha (Fluidez perde resolução primeiro, Nitidez perde quadros primeiro) e quem compartilha é avisado; depois de 2 minutos tranquilos, sobe de volta (no máximo duas descidas por transmissão). No navegador, um orçamento global de upload de 10 Mbps divide a banda de forma justa entre múltiplos espectadores (com `x-google-min-bitrate=600` no SDP e auto-recovery). No compartilhamento nativo em Rust (`desktop/rtc/`), o controlador de bitrate acompanha a estimativa TWCC sem espiral de queda, usa warmup de 4 s e piso contra outliers ao entrar um novo espectador, evitando derrubar a qualidade de quem já assistia.
- **Assistir sob demanda:** quem compartilha só envia o vídeo para quem clicou em "Assistir" (`replaceTrack` com a faixa para quem assiste e `null` para os outros). Ninguém codifica nem decodifica vídeo que não está sendo visto.
- **Imagem nítida desde o começo:** o vídeo começa com uma estimativa de banda de 1,5 Mbps (`x-google-start-bitrate=1500` e `x-google-min-bitrate=600`), em vez de abrir em 180p e levar uns 20 s para ficar nítido; se a conexão real for pior, a estimativa cai sozinha.
- **Som da transmissão:** o áudio vem junto com a tela quando o navegador permite (no Chrome/Edge do Windows, "Tela inteira" com "Compartilhar áudio do sistema", ou uma aba com "Compartilhar áudio da guia") — e no app Windows (`0.7.0+`) ou no cliente nativo Rust, vem isolado por janela via **WASAPI Process Loopback** sem vazar as vozes da call. Sem tratamento de voz (que estraga música e jogo), com `restrictOwnAudio` para o som dos amigos não voltar em eco, e Opus em estéreo a 128 kbps.
- **Voz:** microfone com cancelamento de eco, supressão de ruído e ganho automático. A supressão padrão é o RNNoise (rede neural em WebAssembly, `static/ruido/`, ~1,5% de um núcleo) num AudioWorklet entre o microfone e a mixagem (`static/room/ruido.js`); sem WebAssembly SIMD ou fora de 48 kHz, cai na do navegador; só quem está na voz envia e ouve. Terceira faixa por conexão, com custo desprezível para quem compartilha.
- **Câmera leve e sob demanda:** 360p a 15 FPS e no máximo 400 kbps (240p, 12 FPS e 250 kbps enquanto a pessoa compartilha a tela). Cada um avisa (`camWatch`) se o card de quem está com câmera aparece na sua tela (aba visível e card à vista), e só então o vídeo é codificado para ele.
- **Aparência:** cor de destaque, tema (Escuro, Grafite ou Meia-noite) e fundo em degradê ou imagem própria. Só na sua tela, salva no navegador e aplicada no `<head>` para não piscar o visual padrão.
- **Avisos de estado pelo próprio WebSocket** (compartilhando, voz, câmera) em vez de um DataChannel. O servidor repassa sem ler, como faz com o resto.
- **`tokio::select!` num socket só, em vez de dividi-lo:** dispensa o crate `futures-util`.
- **Erros com `Result` e `?` (`Box<dyn Error>` no `main`) em vez de `anyhow`:** o servidor só tem dois pontos de falha, abrir a porta e ler `PORT`.
- **`ureq` para a API da Cloudflare (TURN):** um cliente HTTPS pequeno e síncrono, chamado numa thread separada, e só uma vez a cada 12 h.
- **`println!` em vez de `tracing`:** os logs mostram só o número do participante e os 6 primeiros caracteres da sala. Não registram IP nem o link completo.

## Limitações

- **GIFs:** a página busca em `GET /api/gifs` (o servidor repassa ao KLIPY, no formato da API do Tenor, com a chave `GIF_API_KEY` e um cache de 10 min em memória). O GIF escolhido vai pela sinalização como `{ gif: { url, w, h, title } }`; quem recebe só mostra URLs https dos domínios do KLIPY. A mesma busca serve para usar um GIF como **foto ou banner** (diálogo de perfil, em `common.js`): só a URL viaja, e `validPhoto`/`validBannerImage` aceitam, além de imagens inline, apenas URLs `https://…klipy…/….gif` com caracteres seguros dentro de `url("")`. O enquadramento escolhido no recorte vai no fim da URL (`#p=x,y,tamanho`, posição e largura do fundo em %), porque um GIF animado não dá para recortar sem refazê-lo. Também dá para usar um **GIF do próprio computador ou celular** (#175): ele vai embutido como as fotos (`data:image/gif;base64,…`, até 60 000 caracteres com o enquadramento, numa mensagem só dele), e quem recebe e o servidor (ao salvar na conta) percorrem o arquivo bloco a bloco (`gifInfo` em `common.js`, `gif_info` em `src/contas/perfil.rs`): só GIF bem formado, até 640×640 e 300 quadros. Fora do cartão e do diálogo de perfil, o GIF aparece parado: o primeiro quadro é desenhado num canvas (o CDN do KLIPY libera CORS) e só anima no hover.
- **TURN é opcional:** sem `TURN_KEY_ID`/`TURN_KEY_API_TOKEN`, só há STUN, e em algumas redes (NAT simétrico, VPN, redes corporativas, alguns 4G) a conexão direta falha; o card mostra "Não foi possível conectar" com "Tentar de novo".
- **Mesh:** quem compartilha envia uma cópia do vídeo para cada pessoa que assiste. Com a sala cheia (12), isso dá até 11 envios e exige um bom upload; salas bem maiores pedem um servidor de mídia (SFU, issue #25).
- **Reconexão:** se a conexão com o servidor cair, o app reconecta sozinho (1 s, 2 s, 4 s… até 30 s entre tentativas) e refaz as conexões; quem estava compartilhando continua, mas quem assistia precisa clicar em Assistir de novo.
- **Uma instância só:** como as salas ficam na memória, o servidor não escala horizontalmente. Para o tamanho de um grupo de amigos, uma máquina pequena basta.
