# App para Windows

O app abre a mesma sala do site numa janela própria e faz o que o navegador não
consegue: a **tecla de falar** e os atalhos do **microfone** e do **fone**
(Ctrl+Shift+M e Ctrl+Shift+D, se a pessoa não trocar em Configurações → Voz)
funcionam com o jogo em primeiro plano.

- **Download:** [CPX-Call-Windows.exe](https://github.com/melanolachef/call-app/releases/latest/download/CPX-Call-Windows.exe) (sempre a versão mais nova, atualmente `0.7.0`), também no botão **Baixar app para Windows** do início, que só aparece no Windows.
- **Instalação:** só para o seu usuário, sem pedir administrador. Usa o WebView2 que já vem no Windows 10 e 11, então o instalador tem cerca de 4 MB.

## Como funciona

O app é feito em Rust com [Tauri 2](https://tauri.app), em [desktop/](../desktop/).
A janela carrega o site, então toda mudança na página chega sem atualizar o app.

Para os atalhos, a página diz ao app quais teclas vigiar (comandos `set_ptt_key`
e `set_shortcuts`, este a partir do app 0.4.0; antes dele o app fica no
Ctrl+Shift+M e Ctrl+Shift+D). Um gancho de teclado do Windows (`WH_KEYBOARD_LL`)
**observa** só essas teclas (e os atalhos dos sons do soundpad, `set_sound_shortcuts`, enquanto você está na voz), sem consumir nenhuma (o jogo continua recebendo), e descarta todas
as outras ali mesmo. Quando a própria janela do app está na frente, o gancho fica
quieto e a página cuida das teclas.

A barra de título é desenhada pela página (no fim de `static/theme.js`), para
seguir o tema e o fundo, com o nome no centro. O app começa com a barra do
Windows e só a tira quando a página pede (comando `window_control`, que também
minimiza, maximiza, fecha e arrasta). Se o site não carregar, a janela continua
com a barra normal; um app antigo não conhece o comando e a página não desenha a
dela, então nunca aparecem duas barras.

Como o Discord, o app fica **perto do relógio** (`desktop/src/tray.rs`): o X
esconde a janela e a call continua; clicar no ícone traz de volta e "Sair", no
menu do botão direito, fecha de vez. Dá para desligar em Configurações › App
para Windows (`set_close_to_tray`). Ali também ficam **Abrir com o Windows**
(`desktop/src/autostart.rs`: um valor na chave `Run` do usuário, sem
administrador; o app abre com `--bandeja` e fica só no ícone) e os **avisos do
Windows** (`desktop/src/notify.rs`): dentro do WebView a notificação do navegador
é sempre negada, então a página pede ao app (`notify`) quando chega mensagem
direta, alguém escreve no chat, entra na sala ou começa a compartilhar, e você
não está olhando o app. Só roda **uma cópia** do app
(`tauri-plugin-single-instance`): abrir de novo traz a janela que já existe.

A página só pode chamar os comandos do próprio app: a permissão fica em
[desktop/capabilities/remote.json](../desktop/capabilities/remote.json), restrita
aos endereços do CPX Call.

Desde a versão **0.7.0**, o app também inclui em Rust:
- **Compartilhamento de tela nativo na GPU** (`desktop/src/share/` + `desktop/rtc/`): captura via Windows Graphics Capture (WGC), conversão D3D11 e encoding H.264 por hardware no Media Foundation, enviado em WebRTC (`str0m`) sem pesar no navegador.
- **Seletor nativo de telas e janelas com miniaturas** estilo Discord.
- **Áudio isolado por janela** via WASAPI Process Loopback + Opus (compartilha o som do jogo/programa sem vazar as vozes da call).
- **Overlay no jogo** (`desktop/src/overlay.rs`), com posição configurável nos cantos ou "No meio da tela".

## Desenvolver

```sh
cargo run --release                         # o servidor, em outro terminal
cd desktop
CPX_URL=http://localhost:3000 cargo run     # PowerShell: $env:CPX_URL="http://localhost:3000"; cargo run
```

Para inspecionar a página dentro do app, clique com o botão direito ›
**Inspecionar** (só no build de desenvolvimento).

Para gerar o instalador localmente:

```sh
cargo install tauri-cli --version "^2" --locked
cd desktop
cargo tauri build      # target/release/bundle/nsis/CPX Call_<versão>_x64-setup.exe
```

## Publicar uma versão

1. Suba a versão em [desktop/tauri.conf.json](../desktop/tauri.conf.json) e [desktop/Cargo.toml](../desktop/Cargo.toml), e atualize o lockfile (`cd desktop && cargo update -w`, obrigatório porque o CI usa `--locked`).
   Escreva as novidades da versão em [desktop/NOVIDADES.md](../desktop/NOVIDADES.md),
   numa seção `## X.Y.Z` no topo: ela vira o texto do release.
2. Faça o merge na `main`.
3. O workflow [app-windows.yml](../.github/workflows/app-windows.yml) confere a
   versão: se a tag `app-vX.Y.Z` ainda não existir, ele compila, assina (quando
   a assinatura estiver configurada), cria a tag e publica o release com
   `CPX-Call-Windows.exe` e `latest.json`. O link de download nunca muda.
   Quando um merge na `main` não muda a versão do app, o workflow termina em
   segundos sem compilar nada.

Criar e subir uma tag `app-vX.Y.Z` manualmente continua funcionando, caso
precise republicar. Rodar o workflow pela aba **Actions** (sem tag) só gera o
instalador como artefato, para testar antes de publicar.

## Atualização automática

Ao abrir, o app procura uma versão nova em
`releases/latest/download/latest.json`. Se tiver, a página mostra **Nova versão
do app · Reiniciar e atualizar**: o app baixa o instalador, confere a
assinatura, instala sem assistente e reabre. As páginas não dependem disso (o
app carrega o site); só a parte nativa (atalhos, barra de título, links) pede
instalador novo.

A assinatura do atualizador é **separada** da SignPath e liga cada instalador
à sua versão (`requireSignedVersion`), para ninguém empurrar uma versão antiga
como se fosse nova. Para ligar, uma vez:

1. No Windows, com o `tauri-cli`: `cargo tauri signer generate -w %USERPROFILE%\.tauri\cpx-call.key`
   (guarde o arquivo e a senha: sem eles, não dá para publicar atualizações).
2. Em **Settings › Secrets and variables › Actions** do repositório:

   | Tipo | Nome | Valor |
   |---|---|---|
   | Secret | `TAURI_SIGNING_PRIVATE_KEY` | conteúdo do arquivo `cpx-call.key` |
   | Secret | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | a senha |
   | Variable | `TAURI_UPDATER_PUBKEY` | conteúdo do arquivo `cpx-call.key.pub` |

Sem esses três, o workflow publica o instalador como antes e o app não procura
atualização. Quem está numa versão sem atualizador baixa a próxima à mão uma
última vez; dali em diante, atualiza sozinho.

## Assinatura

O instalador é assinado gratuitamente pela [SignPath Foundation](https://signpath.org),
conforme a [política de assinatura](../CODE_SIGNING_POLICY.md). Enquanto o
projeto não for aprovado, ou a configuração abaixo não existir, o workflow
publica o instalador sem assinatura.

Configuração no repositório (**Settings › Secrets and variables › Actions**):

| Tipo | Nome | Valor |
|---|---|---|
| Secret | `SIGNPATH_API_TOKEN` | Token de API de um usuário *submitter* na SignPath |
| Variable | `SIGNPATH_ORGANIZATION_ID` | ID da organização na SignPath |
| Variable | `SIGNPATH_PROJECT_SLUG` | Slug do projeto (ex.: `call-app`) |
| Variable | `SIGNPATH_SIGNING_POLICY_SLUG` | `release-signing` |

Mesmo assinado, o SmartScreen do Windows pode avisar nas primeiras versões até o
certificado ganhar reputação com os downloads.

## App 100% nativo em Rust (`cpx-app.exe`, sem WebView2)

Em paralelo ao app Tauri (`CPX-Call-Windows.exe`), o workspace [desktop/](../desktop/)
agora contém o cliente **100% nativo em Rust** (`desktop/app/`, interface em Slint,
voz em `cpx-voice`, WebRTC em `cpx-rtc` e protocolo em `cpx-core`). Veja o estado
completo em [docs/nativo/README.md](nativo/README.md).

Para baixar o executável de testes (`cpx-app.exe`):
1. No GitHub, abra **Actions › App Nativo Rust (Windows) › Run workflow** na branch `main` (ou crie uma tag `nativo-v*`), rodando [.github/workflows/app-nativo-windows.yml](../.github/workflows/app-nativo-windows.yml).
2. Baixe o artifact **`cpx-call-nativo-windows-x64`** (`cpx-call-nativo-windows-x64.zip`).
3. Extraia e execute `cpx-app.exe` diretamente — ele não substitui o app Tauri atual enquanto estiver em testes.
