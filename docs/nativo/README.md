# Cliente nativo em Rust (`cpx-app` + `cpx-core` + `cpx-rtc` + `cpx-voice`)

_Atualizado em 2026-12-07. O estudo técnico original de 23/11/2026 está preservado
nos documentos `01` a `05` abaixo como referência histórica; as fases 0 a 3 já
foram implementadas e mergeadas na `main` (PR #298 / #301)._

| Documento | Assunto |
|---|---|
| [01-protocolo.md](01-protocolo.md) | Contrato HTTP, WebSocket, mensagens entre participantes e negociação WebRTC (estudo de 23/11) |
| [02-webrtc.md](02-webrtc.md) | Comparativo WebRTC em Rust, escolha do `str0m`, bitrate em mesh e SFU (estudo de 23/11) |
| [03-captura-encoder.md](03-captura-encoder.md) | Captura de tela, áudio do jogo, encoders na placa de vídeo e clipes (estudo de 23/11) |
| [04-voz-atalhos.md](04-voz-atalhos.md) | Pipeline de voz (Opus, RNNoise, jitter buffer) e atalhos globais (estudo de 23/11) |
| [05-interface-distribuicao.md](05-interface-distribuicao.md) | Interface nativa (Slint), decodificação de vídeo, câmera, instalador e migração do Tauri (estudo de 23/11) |

## Escolhas fechadas e implementadas

| Parte | O que está no código hoje (`main`) |
|---|---|
| WebRTC | **str0m** (`desktop/rtc/`, Rust puro sans-IO: `ShareSession`, `MeshRtc`, `NativeReceiver`, TURN UDP RFC 5766, controlador de bitrate sem espiral de queda + warmup 4 s) |
| Protocolo / Contas | **`cpx-core`** (`desktop/core/`: WebSocket com reconexão exponencial, cliente HTTP/HTTPS `rustls`, contas/grupos/DMs, `AppConfig`, código de amigo) |
| Codec de tela | **H.264** (`packetization-mode=1`) |
| Captura e encoder (Windows) | **WGC → D3D11 → Media Foundation H.264 GPU** (`desktop/src/share/` no Tauri `0.7.0` e `desktop/app/src/capture.rs` + `video.rs` no `cpx-app`) |
| Decodificação de vídeo (Windows) | **Media Foundation H.264 + D3D11VA** (`MF_LOW_LATENCY`, recorte por display aperture) com fallback `openh264` |
| Captura e vídeo (Linux) | **X11 (XRandR / MIT-SHM / janelas)** + **Wayland Portal ScreenCast** + `openh264` (encode/decode em hardware VA-API/Vulkan Video fica para a próxima etapa) |
| Som do jogo | **WASAPI Process Loopback** no Windows (exclui a árvore do próprio app ou isola a janela); monitor PulseAudio/PipeWire no Linux |
| Voz e áudio | **`cpx-voice`** (`desktop/voice/`): **WASAPI nativo** no Windows + **PulseAudio/PipeWire** no Linux + seletor de dispositivos, **`rusty-opus`** (Opus 100% Rust puro em todas as plataformas), **`nnnoiseless`** (RNNoise), jitter buffer adaptativo com PLC, mixer por pessoa, VAD e soundpad |
| Atalhos globais | Windows: hooks globais Win32 (teclado + mouse). Linux: XInput2 no X11 e fallback evdev |
| Interface e shell | **Slint 1.19** (`desktop/app/ui/` modular: `tokens`, `types`, `components`, `views/`, `modals/`, fontes Inter + JetBrains Mono embutidas, renderer Skia no Windows + titlebar escura, licença Royalty-Free 2.0), bandeja do sistema, instância única, deep link `cpxcall://`, notificações WinRT / `notify-send` e login Google em 1 clique (`GET /auth/google?app_port=...`) |
| Builds de teste (Windows + Linux) | [.github/workflows/app-nativo-windows.yml](../../.github/workflows/app-nativo-windows.yml) (`cpx-call-nativo-windows-x64.zip`) e [.github/workflows/app-nativo-linux.yml](../../.github/workflows/app-nativo-linux.yml) (`cpx-call-nativo-linux-x64.tar.gz`) |

> **Decisão `str0m` × `libwebrtc` (fechada):** ficamos com **`str0m` + `rusty-opus` + `nnnoiseless` + Slint** — 100% Rust, sem depender do binário C++ de 100+ MB do `libwebrtc` nem de toolchain C para `libopus`.

## Estado das fases

- ✅ **Fase 0 — Base comum (`cpx-core` + `cpx-rtc`):** concluída e na `main`.
- ✅ **Fase 1 — Compartilhar tela nativo no app Windows (Tauri `0.7.0`):** concluída e publicada na release `app-v0.7.0` (WGC + D3D11 + Media Foundation GPU, seletor com miniaturas, WASAPI Process Loopback, controlador de bitrate sem espiral de queda + warmup 4 s).
- ✅ **Fase 2 — Voz 100% em Rust (`cpx-voice`):** concluída e na `main` (WASAPI / PulseAudio-PipeWire, `rusty-opus`, `nnnoiseless`, jitter buffer adaptativo, mixer, VAD, soundpad, seletor de dispositivos).
- ✅ **Fase 3 — Cliente standalone em Slint (`cpx-app`, Windows + Linux):** implementado, compilando e passando testes em CI nos dois sistemas, com artefato `cpx-app.exe` já gerado na `main`.

## O que ainda está em aberto

### Para a virada `1.0` (substituir o app Tauri)
- [ ] **Validação em campo no Windows:** testar `cpx-app.exe` ao vivo com jogos e amigos (voz, captura GPU, áudio isolado WASAPI, assistir live, atalhos globais, bandeja e login Google 1-clique).
- [ ] **Instalador e auto-updater:** empacotar `cpx-app` com `cargo-packager` (NSIS `currentUser` com o mesmo `identifier` `app.cpxcall.desktop` e manifesto `latest.json` para migração transparente do Tauri `0.7.0` para o nativo `1.0`), além de **AppImage** e **`.deb`** no Linux.
- [ ] **Decodificador VP8 no `cpx-app`:** para assistir transmissões vindas de navegadores que escolhem VP8 em vez de H.264.
- [ ] **Câmera nativa:** Media Foundation no Windows; Portal Camera + PipeWire no Linux.
- [ ] **Hardware encode/decode no Linux:** VA-API (`vah264enc`) / Vulkan Video (`gpu-video`).

### Depois (`1.0+`)
- [ ] **Clipes (#103):** anel em RAM com os últimos ~30 s já codificados e montagem de MP4 sem recodificar ([03-captura-encoder.md](03-captura-encoder.md), seção 8).
- [ ] **SFU (#25):** quando o upload de quem compartilha em mesh não der conta (o próprio `str0m` serve de base).

## Riscos ainda relevantes

- **COSMIC (Pop 24.04) e GNOME 46 (Ubuntu 24.04)** ainda não oferecem portal `GlobalShortcuts` (fallback fica em evdev opcional ou atalhos com a janela em foco).
- **Anti-cheat e jogos rodando como administrador** no Windows podem restringir captura ou hooks em alguns títulos (validar nos testes de campo).
- **Licença do Slint (Royalty-Free 2.0):** crédito visível já incluído em `desktop/app/ui/app.slint` e no `LEIA-ME.txt`.
- **Upload em mesh:** continua proporcional ao número de espectadores × bitrate (mitigado pelo orçamento de banda e resolvido de vez só com SFU).
