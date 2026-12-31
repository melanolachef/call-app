// ---------- qualidade: resolução, FPS e prioridade ----------

// One button opens a box to pick the resolution, the frame rate and what to
// keep when the PC or the network can't keep up: "Fluidez" (games: keeps
// the frame rate, contentHint motion) or "Nitidez" (code, documents: keeps
// the resolution, contentHint text). The caps are applied in the encoder
// (works for any capture source) and, best effort, in the capture itself.
const QUALITY_HEIGHTS = [480, 720, 1080, 1440];
const QUALITY_FPS = [15, 30, 60];
const PRIORITY = {
  motion: { hint: 'motion', degradation: 'maintain-framerate', label: 'Fluidez' },
  text: { hint: 'text', degradation: 'maintain-resolution', label: 'Nitidez' },
};
const QUALITY_PRESETS = [
  { name: 'Jogo', height: 720, fps: 30, priority: 'motion', note: 'leve para o PC' },
  { name: 'Jogo liso', height: 1080, fps: 60, priority: 'motion', note: 'pesa mais' },
  { name: 'Texto', height: 1080, fps: 15, priority: 'text', note: 'código e documentos' },
];

function loadQuality() {
  try {
    const saved = JSON.parse(load('shareQuality') || 'null');
    if (saved && QUALITY_HEIGHTS.includes(saved.height) && QUALITY_FPS.includes(saved.fps) && saved.priority in PRIORITY) {
      return { height: saved.height, fps: saved.fps, priority: saved.priority };
    }
  } catch { /* broken entry */ }
  // The old Jogo / Texto setting, if any.
  const { height, fps, priority } = QUALITY_PRESETS[load('shareMode') === 'texto' ? 2 : 0];
  return { height, fps, priority };
}
let quality = loadQuality();
// What the others are told ("Jogo" / "Texto") and what the old code reads.
let shareMode = quality.priority === 'text' ? 'texto' : 'jogo';

// Upload per viewer: ~0.09 bpp for motion (games/video), ~0.075 bpp for text.
// Ceilings scale with resolution so 1080p60 (8.5 Mb/s) and 1440p60 (12 Mb/s)
// aren't starved at 6 Mb/s, while browser mesh with 3+ viewers caps at 6 Mb/s
// per viewer inside encoderSettings().
function qualityBitrate(height, fps, priority = quality.priority) {
  const width = Math.round((height * 16) / 9);
  const bpp = priority === 'text' ? 0.075 : 0.09;
  const cap = priority === 'text' ? 6_000_000
    : height >= 1440 ? 12_000_000
    : height >= 1080 ? 8_500_000
    : 6_000_000;
  return Math.round(Math.min(cap, Math.max(800_000, width * height * fps * bpp)));
}

// ---------- ajuste automático (PC no limite) ----------

// Some PCs heat up after minutes of game + encoding and the game starts to
// stutter. Every 5s we read what the encoder reports: if it says it is
// CPU-limited for ~15s, the stream steps down one level (and the sharer is
// told); after 2 calm minutes it steps back up. Frame-rate
// drops alone don't count: a still screen (a game menu) also sends fewer
// frames while the PC is fine. Each step changes the capture (a small hiccup
// in the game), so after two drops in one share it stays down instead of
// going up and down for the rest of the session.
// Steps down from what was chosen: Fluidez gives up resolution first,
// Nitidez gives up frames first.
function levelCaps(level) {
  const { height, fps, priority } = quality;
  const steps = priority === 'text'
    ? [[1, 1], [1, 0.8], [1, 0.66], [0.75, 0.5]]
    : [[1, 1], [1, 0.8], [0.75, 0.8], [0.66, 0.66]];
  const [h, f] = steps[Math.min(level, steps.length - 1)];
  return { maxHeight: Math.round((height * h) / 2) * 2, fps: Math.max(5, Math.round(fps * f)) };
}
const LEVEL_COUNT = 4;
const ADAPT_EVERY_MS = 5000;
const STRIKES_TO_STEP_DOWN = 3; // ~15s CPU-limited
const CALM_TO_STEP_UP = 9; // ~45s calm before stepping back up
const CALM_AFTER_MANY_DROPS = 18; // ~90s if the PC already dipped several times
const BROWSER_TOTAL_UPLOAD_BUDGET_BPS = 10_000_000;
const BROWSER_MIN_PER_VIEWER_BPS = 1_500_000;
let adaptLevel = 0;
let drops = 0;
let strikes = 0;
let calm = 0;

function viewerCount() {
  return [...peers.values()].filter((p) => p.watchesMe).length;
}

// With 3+ people watching in the browser (one encode each), it starts one step down.
// Native GPU sharing encodes once for everyone, so viewer count doesn't step it down.
function currentCaps() {
  const extra = !nativeShare.active && viewerCount() >= 3 ? 1 : 0;
  return levelCaps(Math.min(LEVEL_COUNT - 1, adaptLevel + extra));
}

function actualCaptureHeight() {
  return Math.round(localTrack?.getSettings?.().height || 0);
}

// What the others see before clicking "Assistir": "720p · 30 fps · Fluidez".
// Clamped to the real capture height so a 1080p monitor never advertises 1440p.
function shareInfo() {
  const caps = currentCaps();
  const captured = actualCaptureHeight();
  const height = nativeShare.active && nativeShare.height
    ? nativeShare.height
    : captured > 0 ? Math.min(caps.maxHeight, captured) : caps.maxHeight;
  const audioOn = nativeShare.active
    ? (nativeShare.audio && !nativeShare.audioMuted)
    : (!!localAudio && localAudio.enabled);
  return {
    sharing: true,
    audio: audioOn,
    audioIsolated: nativeShare.active ? true : (!audioOn || shareAudioIsolated),
    mode: shareMode,
    height,
    fps: caps.fps,
  };
}
let lastShareInfo = '';
function broadcastShareInfo() {
  if (!isSharing()) return;
  const info = JSON.stringify(shareInfo());
  if (info === lastShareInfo) return;
  lastShareInfo = info;
  peers.forEach((peer) => send(peer.id, shareInfo()));
}

function retune() {
  if (nativeShare.active) {
    updateNativeShareQuality();
    broadcastShareInfo();
    refresh();
    return;
  }
  if (!localTrack) return;
  broadcastShareInfo();
  localTrack.applyConstraints(captureConstraints())
    .catch(() => { /* capture caps are best effort; the encoder caps still apply */ })
    .finally(() => peers.forEach(tuneSender));
  refresh();
}

// One step of the controller; `limited` = the encoder reported CPU limits.
function adaptQuality(limited) {
  const before = currentCaps();
  if (limited) {
    calm = 0;
    if (++strikes >= STRIKES_TO_STEP_DOWN && adaptLevel < LEVEL_COUNT - 1) {
      adaptLevel++;
      drops++;
      strikes = 0;
    }
  } else {
    strikes = 0;
    const neededCalm = drops >= 3 ? CALM_AFTER_MANY_DROPS : CALM_TO_STEP_UP;
    if (++calm >= neededCalm && adaptLevel > 0) {
      adaptLevel--;
      calm = 0;
    }
  }
  const after = currentCaps();
  if (after.fps === before.fps && after.maxHeight === before.maxHeight) return;
  retune();
  if (after.fps < before.fps || after.maxHeight < before.maxHeight) {
    toast(`Seu PC está no limite: a transmissão foi para ${after.maxHeight}p a ${after.fps} FPS para não travar o jogo. Volta sozinha quando aliviar.`, 7000);
  }
}

// Live outbound encoder telemetry (real height, FPS, codec and Mb/s) shown to
// the sharer so they see what is actually leaving the PC, not just the target.
let localShareStats = { height: 0, fps: 0, codec: '', mbps: 0 };
let localBytesPrev = new Map();
let adaptTick = 0;

function shortCodecName(stats, codecId) {
  const mime = codecId ? stats.get(codecId)?.mimeType : '';
  if (!mime) return '';
  const name = mime.split('/')[1]?.toUpperCase() || '';
  return ['H264', 'VP9', 'VP8', 'AV1'].includes(name) ? name : '';
}

setInterval(async () => {
  if (!localTrack) return;
  adaptTick = (adaptTick + 1) % 2;
  let limited = false;
  let sending = false;
  let bestHeight = 0;
  let bestFps = 0;
  let bestCodec = '';
  let bestMbps = 0;
  const now = performance.now();
  for (const peer of peers.values()) {
    if (!peer.transceiver?.sender.track) continue;
    sending = true;
    const stats = await peer.transceiver.sender.getStats();
    let peerHeight = 0;
    let peerLimit = 'none';
    stats.forEach((s) => {
      if (s.type !== 'outbound-rtp') return;
      if (s.qualityLimitationReason === 'cpu') limited = true;
      if (s.qualityLimitationReason) peerLimit = s.qualityLimitationReason;
      if (s.frameHeight) {
        peerHeight = Math.max(peerHeight, s.frameHeight);
        bestHeight = Math.max(bestHeight, s.frameHeight);
      }
      if (s.framesPerSecond) bestFps = Math.max(bestFps, Math.round(s.framesPerSecond));
      const c = shortCodecName(stats, s.codecId);
      if (c && !bestCodec) bestCodec = c;
      if (typeof s.bytesSent === 'number') {
        const prev = localBytesPrev.get(peer.id);
        if (prev && now > prev.at && s.bytesSent >= prev.bytes) {
          const mbps = ((s.bytesSent - prev.bytes) * 8) / ((now - prev.at) * 1000);
          bestMbps = Math.max(bestMbps, mbps);
        }
        localBytesPrev.set(peer.id, { bytes: s.bytesSent, at: now });
      }
    });
    // Chromium occasionally stays stuck at a degraded resolution after a brief
    // bandwidth dip clears. Re-applying sender parameters gently nudges it back
    // to full target resolution without forcing the viewer to leave and rejoin.
    const expectedH = Math.min(actualCaptureHeight() || currentCaps().maxHeight, currentCaps().maxHeight);
    if (peerLimit === 'none' && peerHeight > 0 && expectedH > 0 && peerHeight < expectedH * 0.72) {
      peer.stuckLowResTicks = (peer.stuckLowResTicks || 0) + 1;
      if (peer.stuckLowResTicks >= 3 && now - (peer.lastNudgeAt || 0) >= 20_000) {
        peer.stuckLowResTicks = 0;
        peer.lastNudgeAt = now;
        tuneSender(peer);
      }
    } else {
      peer.stuckLowResTicks = 0;
    }
  }
  const nextStats = sending
    ? { height: bestHeight, fps: bestFps, codec: bestCodec, mbps: bestMbps }
    : { height: 0, fps: 0, codec: '', mbps: 0 };
  const changed = nextStats.height !== localShareStats.height
    || nextStats.fps !== localShareStats.fps
    || nextStats.codec !== localShareStats.codec
    || Math.abs(nextStats.mbps - localShareStats.mbps) >= 0.3;
  localShareStats = nextStats;
  if (changed) refresh();
  if (sending && adaptTick === 0) adaptQuality(limited);
}, ADAPT_EVERY_MS / 2);

function captureConstraints(withSurface = false) {
  const caps = currentCaps();
  const base = { frameRate: { ideal: caps.fps, max: caps.fps }, height: { max: caps.maxHeight } };
  if (withSurface && selectedSurface) base.displaySurface = selectedSurface;
  return base;
}

function browserPerViewerCap(viewers, baseBitrate) {
  if (viewers <= 1) return baseBitrate;
  const fairShare = Math.max(
    BROWSER_MIN_PER_VIEWER_BPS,
    Math.round(BROWSER_TOTAL_UPLOAD_BUDGET_BPS / viewers),
  );
  return Math.min(baseBitrate, fairShare);
}

function encoderSettings(sender) {
  const caps = currentCaps();
  const height = sender.track.getSettings().height || caps.maxHeight;
  let maxBitrate = qualityBitrate(caps.maxHeight, caps.fps, quality.priority);
  if (!nativeShare.active) {
    maxBitrate = browserPerViewerCap(viewerCount(), maxBitrate);
  }
  // Avoid blurry fractional downscaling when a window is only a few pixels taller.
  const scaleResolutionDownBy = height > caps.maxHeight + 8
    ? Math.round((height / caps.maxHeight) * 100) / 100
    : 1;
  return {
    maxBitrate,
    maxFramerate: caps.fps,
    scaleResolutionDownBy,
  };
}

async function tuneSender(peer) {
  const sender = peer.transceiver?.sender;
  if (!sender?.track) return;
  const params = sender.getParameters();
  if (!params.encodings?.length) return; // not negotiated yet: retried once connected
  Object.assign(params.encodings[0], encoderSettings(sender), {
    priority: 'high',
    networkPriority: 'high',
  });
  params.degradationPreference = PRIORITY[quality.priority].degradation;
  try {
    await sender.setParameters(params);
  } catch {
    // Some browsers reject degradationPreference or priority fields: retry with core caps only.
    const retry = sender.getParameters();
    if (!retry.encodings?.length) return;
    Object.assign(retry.encodings[0], encoderSettings(sender));
    await sender.setParameters(retry).catch((err) => console.warn('encoder', err));
  }
}

// A new choice applies at once, also in the middle of a share, and starts
// the automatic adjustment over from it.
function setQuality(patch) {
  quality = { ...quality, ...patch };
  shareMode = quality.priority === 'text' ? 'texto' : 'jogo';
  save('shareQuality', JSON.stringify(quality));
  adaptLevel = 0;
  drops = 0;
  strikes = 0;
  calm = 0;
  localShareStats = { height: 0, fps: 0, codec: '', mbps: 0 };
  localBytesPrev.clear();
  if (nativeShare.active) {
    updateNativeShareQuality();
    broadcastShareInfo();
  } else if (localTrack) {
    localTrack.contentHint = PRIORITY[quality.priority].hint;
    localTrack.applyConstraints(captureConstraints())
      .catch(() => { /* capture caps are best effort; the encoder caps still apply */ })
      .finally(() => peers.forEach(tuneSender));
    broadcastShareInfo();
  }
  renderQualityPicker();
  refresh();
}

// ---------- caixa de qualidade e seletor de compartilhamento ----------

const qualityBtn = $('quality-btn');
const qualityPop = $('quality-pop');
const shareDialog = $('share-dialog');
let wantShareAudio = load('shareAudio') !== '0';
let nativeSharePref = load('nativeShare'); // '' (auto) | 'on' | 'off'
let selectedSurface = ['window', 'monitor', 'browser'].includes(load('shareSurface')) ? load('shareSurface') : 'window';
let sharePaused = false;

// State for the 1-step native Discord-style picker when Tauri exposes
// `native_share_list_sources`.
let nativePicker = {
  available: false,
  switching: false,
  tab: 'windows', // 'windows' | 'monitors'
  query: '',
  sources: { windows: [], monitors: [] },
  selected: null,
};

const SURFACE_CTA = {
  window: 'Escolher a janela',
  monitor: 'Escolher a tela',
  browser: 'Escolher a aba',
};

function useNativeShareNow() {
  if (!nativeShare.supported) return false;
  if (nativePicker.available) return nativeSharePref !== 'off';
  return nativeSharePref === 'on';
}

function sharedSourceLabel() {
  if (nativeShare.active) return nativePicker.selected?.name || 'Tela principal';
  const raw = (localTrack?.label || '').trim();
  if (!raw || /^(screen|window|web-contents-media-stream):/i.test(raw)) {
    const surface = localTrack?.getSettings?.().displaySurface || selectedSurface;
    return surface === 'monitor' ? 'Tela inteira' : surface === 'browser' ? 'Aba do navegador' : 'Sua tela';
  }
  return raw;
}

function formatUploadEstimate() {
  const { height, fps, priority } = quality;
  const perViewer = qualityBitrate(height, fps, priority) / 1_000_000;
  const others = Math.max(1, peers.size);
  const total = nativeShare.active ? perViewer : perViewer * Math.min(others, 2);
  const label = total.toFixed(1).replace('.', ',');
  const heavy = height * fps >= 1080 * 60 || height >= 1440;
  return {
    text: others === 1
      ? `Uso estimado de ~${label} Mb/s de upload.`
      : `Para ${others} pessoas na sala, estime cerca de ${label} Mb/s de upload.`,
    heavy,
  };
}

function segButton(label, checked, onclick) {
  const b = el('button', null, label);
  b.type = 'button';
  b.setAttribute('role', 'radio');
  b.setAttribute('aria-checked', String(checked));
  b.onclick = onclick;
  return b;
}

function renderShareQualityControls() {
  const { height, fps, priority } = quality;
  const resChoices = [720, 1080, 1440];
  const resLabel = (h) => (h === 1440 ? '1440p' : `${h}p`);
  for (const resId of ['sd-res', 'sd-n-res']) {
    const box = $(resId);
    if (!box) continue;
    box.replaceChildren(...resChoices.map((h) => segButton(
      resId === 'sd-n-res' && h === 1440 ? 'Original' : resLabel(h),
      h === height || (height < 720 && h === 720),
      () => setQuality({ height: h }),
    )));
  }
  for (const fpsId of ['sd-fps', 'sd-n-fps']) {
    const box = $(fpsId);
    if (!box) continue;
    const choices = fpsId === 'sd-n-fps' ? [30, 60] : QUALITY_FPS;
    box.replaceChildren(...choices.map((f) => segButton(String(f), f === fps || (fpsId === 'sd-n-fps' && fps < 30 && f === 30), () => setQuality({ fps: f }))));
  }
  const prioBox = $('sd-prio');
  if (prioBox) {
    prioBox.replaceChildren(
      segButton('Fluidez', priority === 'motion', () => setQuality({ priority: 'motion' })),
      segButton('Nitidez', priority === 'text', () => setQuality({ priority: 'text' })),
    );
  }
  const est = formatUploadEstimate();
  for (const id of ['sd-upload', 'sd-n-upload']) {
    const node = $(id);
    if (!node) continue;
    node.textContent = est.text;
    node.classList.toggle('warn', est.heavy);
  }
}

function confirmNativePickerChoice() {
  const picked = nativePicker.selected;
  if (!picked) return;
  const switching = nativePicker.switching && nativeShare.active;
  nativePicker.switching = false;
  shareDialog.close();
  if (switching) switchNativeShare(picked);
  else startNativeShare();
}

function renderNativeSources() {
  const list = nativePicker.tab === 'windows' ? nativePicker.sources.windows : nativePicker.sources.monitors;
  const q = nativePicker.query.trim().toLowerCase();
  const filtered = q ? list.filter((s) => (s.name || '').toLowerCase().includes(q)) : list;
  $('sd-tab-windows').setAttribute('aria-selected', String(nativePicker.tab === 'windows'));
  $('sd-tab-monitors').setAttribute('aria-selected', String(nativePicker.tab === 'monitors'));
  $('sd-tab-windows-count').textContent = String(nativePicker.sources.windows.length);
  $('sd-tab-monitors-count').textContent = String(nativePicker.sources.monitors.length);
  const nAudioLabel = $('sd-n-audio-label');
  if (nAudioLabel) {
    nAudioLabel.textContent = nativePicker.tab === 'monitors' ? 'Som do PC (sem eco)' : 'Só o som do app';
  }
  const grid = $('sd-sources');
  grid.classList.toggle('monitors', nativePicker.tab === 'monitors');
  if (!filtered.some((s) => s.id === nativePicker.selected?.id)) {
    nativePicker.selected = filtered[0] ?? null;
  }
  $('sd-go').disabled = !nativePicker.selected;
  if (!filtered.length) {
    grid.replaceChildren(el(
      'p',
      'sh-empty',
      q ? 'Nenhuma fonte encontrada para essa busca.' : 'Nenhum aplicativo aberto. Troque para a aba Telas.',
    ));
    return;
  }
  grid.replaceChildren(...filtered.map((src) => {
    const btn = el('button', 'sh-source');
    btn.type = 'button';
    btn.setAttribute('role', 'radio');
    btn.setAttribute('aria-checked', String(nativePicker.selected?.id === src.id));
    const thumb = el('div', 'sh-thumb');
    if (src.thumbnail) {
      const img = el('img');
      img.src = src.thumbnail;
      img.alt = '';
      thumb.append(img);
    } else {
      thumb.textContent = src.kind === 'monitor' ? 'Monitor' : 'Janela';
    }
    const meta = el('span', 'sh-source-meta');
    meta.append(el('strong', null, src.name || 'Fonte'));
    if (src.primary) meta.append(el('span', 'tag', 'principal'));
    if (src.width && src.height) meta.append(el('span', 'mono', `${src.width}×${src.height}`));
    btn.append(thumb, meta);
    btn.onclick = () => {
      nativePicker.selected = src;
      renderNativeSources();
    };
    btn.ondblclick = () => {
      nativePicker.selected = src;
      confirmNativePickerChoice();
    };
    return btn;
  }));
}

function renderShareDialogMode() {
  const live = isSharing();
  const inNativePicker = nativePicker.available && (
    (!live && useNativeShareNow()) || (live && nativeShare.active && nativePicker.switching)
  );
  const nativeSelected = !live && useNativeShareNow();
  const totalPeople = peers.size + 1;
  $('sd-room-name').textContent = typeof displayRoomName === 'function' ? displayRoomName(roomId) : roomId;
  $('sd-room-count').textContent = totalPeople === 1 ? '1 pessoa' : `${totalPeople} pessoas`;

  $('sd-native-tabs').hidden = !inNativePicker;
  $('sd-native-body').hidden = !inNativePicker;
  $('sd-web-body').hidden = inNativePicker;
  $('sd-step').hidden = true;
  $('sd-web-fallback').hidden = true;
  $('sd-dest').hidden = false;
  $('sd-go').disabled = false;
  shareDialog.classList.toggle('compact', live && !inNativePicker);

  if (inNativePicker) {
    const switching = live && nativePicker.switching;
    $('sd-title').textContent = switching ? 'Trocar tela' : 'Compartilhar tela';
    $('sd-subtitle').textContent = switching
      ? 'Escolha o novo aplicativo ou tela. Vídeo e áudio trocam na hora sem derrubar a live.'
      : 'Escolha um aplicativo ou tela para transmitir direto pela placa de vídeo.';
    const nAudioRow = $('sd-n-audio-row');
    if (nAudioRow) nAudioRow.hidden = switching;
    const nAudio = $('sd-n-audio');
    if (nAudio) nAudio.checked = wantShareAudio;
    $('sd-cancel').hidden = false;
    $('sd-cancel').textContent = 'Cancelar';
    $('sd-live-dot').hidden = switching;
    $('sd-go-label').textContent = switching ? 'Trocar agora' : 'Ao vivo';
    renderNativeSources();
  } else if (live) {
    $('sd-title').textContent = 'Qualidade da transmissão';
    $('sd-subtitle').textContent = 'Mudanças valem na hora, sem interromper quem está assistindo.';
    $('sd-surfaces').hidden = true;
    $('sd-audio-sec').hidden = true;
    $('sd-config-grid').classList.add('single');
    $('sd-app-banner').hidden = true;
    $('sd-cancel').hidden = true;
    $('sd-live-dot').hidden = true;
    $('sd-go-label').textContent = 'Pronto';
  } else {
    const isDesktopApp = !!nativeDesktop;
    if (isDesktopApp && selectedSurface === 'browser') selectedSurface = 'window';
    $('sd-title').textContent = 'Compartilhar tela';
    $('sd-subtitle').textContent = nativeSelected
      ? 'Captura direta na placa de vídeo (tela principal).'
      : isDesktopApp
        ? 'Escolha janela ou tela inteira. Para mandar som, ligue também a chavinha de áudio na próxima janela.'
        : 'Primeiro diga o que vai mostrar. Depois o navegador abre a lista dele já na opção certa.';
    $('sd-surfaces').hidden = nativeSelected;
    $('sd-surfaces').classList.toggle('two-cols', isDesktopApp);
    $('sd-audio-sec').hidden = false;
    $('sd-config-grid').classList.remove('single');
    $('sd-native-row').hidden = !nativeShare.supported;
    $('sd-native').checked = useNativeShareNow();
    $('sd-audio-row').hidden = nativeSelected;
    $('sd-audio').checked = wantShareAudio;
    const audioHint = $('sd-audio-hint');
    if (audioHint) {
      audioHint.textContent = selectedSurface === 'browser'
        ? 'Só o som da aba escolhida vai para a call (sem eco). Na próxima tela, confira se o áudio da guia está ligado.'
        : 'Na próxima janela, ligue a chavinha "Compartilhar também o áudio" lá embaixo antes de clicar em Compartilhar.';
    }
    $('sd-app-banner').hidden = isDesktopApp;
    $('sd-cancel').hidden = false;
    $('sd-cancel').textContent = 'Cancelar';
    $('sd-live-dot').hidden = !nativeSelected;
    $('sd-go-label').textContent = nativeSelected
      ? 'Ao vivo'
      : (SURFACE_CTA[selectedSurface] || 'Escolher a tela');
    for (const btn of $('sd-surfaces').querySelectorAll('.sh-surface')) {
      btn.hidden = isDesktopApp && btn.dataset.surface === 'browser';
      btn.setAttribute('aria-checked', String(btn.dataset.surface === selectedSurface));
    }
  }
  renderShareQualityControls();
}

function choiceButton(label, pressed, onclick, title) {
  const button = el('button', 'q-choice', label);
  button.type = 'button';
  button.setAttribute('aria-pressed', String(pressed));
  if (title) button.title = title;
  button.onclick = onclick;
  return button;
}

function renderQualityPicker() {
  const { height, fps, priority } = quality;
  const compact = `${height}p · ${fps}`;
  qualityBtn.querySelector('.q-label').textContent = compact;
  qualityBtn.title = `Qualidade ao compartilhar: ${height}p a ${fps} FPS, prioridade ${PRIORITY[priority].label.toLowerCase()}`;
  const modeJogo = $('mode-jogo');
  const modeTexto = $('mode-texto');
  if (modeJogo && modeTexto) {
    modeJogo.setAttribute('aria-pressed', String(priority === 'motion'));
    modeTexto.setAttribute('aria-pressed', String(priority === 'text'));
  }
  if (shareDialog.open) renderShareQualityControls();
  // Hidden popup, unless its controls are borrowed by the settings page.
  if (qualityPop.hidden && qualityPop.contains($('q-presets'))) return;
  $('q-presets').replaceChildren(...QUALITY_PRESETS.map((p) => {
    const pressed = p.height === height && p.fps === fps && p.priority === priority;
    const button = choiceButton('', pressed, () => setQuality({ height: p.height, fps: p.fps, priority: p.priority }));
    button.classList.add('q-preset');
    button.append(el('strong', null, p.name), el('span', 'mono', `${p.height}p · ${p.fps} fps`), el('span', 'q-note', p.note));
    return button;
  }));
  $('q-heights').replaceChildren(...QUALITY_HEIGHTS.map((h) => choiceButton(`${h}p`, h === height, () => setQuality({ height: h }))));
  $('q-fps').replaceChildren(...QUALITY_FPS.map((f) => choiceButton(String(f), f === fps, () => setQuality({ fps: f }))));
  $('q-priority').replaceChildren(
    choiceButton('Fluidez', priority === 'motion', () => setQuality({ priority: 'motion' }), 'Jogos e vídeo: mantém os quadros e baixa a resolução se precisar'),
    choiceButton('Nitidez', priority === 'text', () => setQuality({ priority: 'text' }), 'Código e documentos: mantém a resolução e baixa os quadros se precisar'),
  );
  const mbps = (qualityBitrate(height, fps, priority) / 1_000_000).toFixed(1).replace('.', ',');
  const heavy = height * fps >= 1080 * 60 || height >= 1440;
  $('q-cost').textContent = `até ${mbps} Mb/s por pessoa assistindo${heavy ? ' · pesa mais no PC e na internet de quem compartilha' : ''}`;
  $('q-cost').classList.toggle('warn', heavy);
}

async function openShareDialog(opts = {}) {
  if (shareDialog.open) return;
  if (typeof closeSettings === 'function' && $('settings')?.open) closeSettings();
  setQualityPicker(false);
  nativePicker.switching = !!opts.switchNative;
  nativePicker.query = '';
  if ($('sd-search')) $('sd-search').value = '';
  const wantList = nativeDesktop && (
    (!isSharing() && useNativeShareNow())
    || (nativePicker.switching && nativeShare.active)
  );
  if (wantList) {
    try {
      const list = await nativeDesktop.invoke('native_share_list_sources');
      if (list && (Array.isArray(list.windows) || Array.isArray(list.monitors))) {
        nativePicker.available = true;
        nativePicker.sources = { windows: list.windows || [], monitors: list.monitors || [] };
        const prevId = nativePicker.selected?.id;
        const all = [...nativePicker.sources.windows, ...nativePicker.sources.monitors];
        const kept = prevId ? all.find((s) => s.id === prevId) : null;
        if (kept) {
          nativePicker.tab = kept.kind === 'monitor' ? 'monitors' : 'windows';
          nativePicker.selected = kept;
        } else {
          nativePicker.tab = nativePicker.sources.windows.length ? 'windows' : 'monitors';
          nativePicker.selected = (nativePicker.tab === 'windows' ? nativePicker.sources.windows : nativePicker.sources.monitors)[0] ?? null;
        }
      }
    } catch {
      nativePicker.available = false;
      nativePicker.switching = false;
    }
  }
  renderShareDialogMode();
  shareDialog.showModal();
  $('sd-go').focus();
}

for (const btn of $('sd-surfaces').querySelectorAll('.sh-surface')) {
  btn.onclick = () => {
    selectedSurface = btn.dataset.surface;
    save('shareSurface', selectedSurface);
    renderShareDialogMode();
  };
}
$('sd-tab-windows').onclick = () => { nativePicker.tab = 'windows'; nativePicker.selected = null; renderNativeSources(); };
$('sd-tab-monitors').onclick = () => { nativePicker.tab = 'monitors'; nativePicker.selected = null; renderNativeSources(); };
$('sd-search').oninput = () => { nativePicker.query = $('sd-search').value; renderNativeSources(); };
$('sd-close').onclick = () => { nativePicker.switching = false; shareDialog.close(); };
$('sd-cancel').onclick = () => { nativePicker.switching = false; shareDialog.close(); };
$('sd-web-fallback').onclick = () => {
  nativePicker.switching = false;
  shareDialog.close();
  // Synchronous with user click so getDisplayMedia() keeps activation.
  startShare();
};
$('sd-native').onchange = () => {
  nativeSharePref = $('sd-native').checked ? 'on' : 'off';
  save('nativeShare', nativeSharePref);
  renderShareDialogMode();
};
window.addEventListener('native-share-pref-changed', () => {
  nativeSharePref = load('nativeShare');
  if (shareDialog.open) renderShareDialogMode();
});
$('sd-audio').onchange = () => {
  wantShareAudio = $('sd-audio').checked;
  save('shareAudio', wantShareAudio ? '' : '0');
};
if ($('sd-n-audio')) {
  $('sd-n-audio').onchange = () => {
    wantShareAudio = $('sd-n-audio').checked;
    save('shareAudio', wantShareAudio ? '' : '0');
  };
}
$('sd-go').onclick = () => {
  const live = isSharing();
  const inNativePicker = nativePicker.available && (
    (!live && useNativeShareNow()) || (live && nativeShare.active && nativePicker.switching)
  );
  if (inNativePicker) {
    confirmNativePickerChoice();
    return;
  }
  nativePicker.switching = false;
  shareDialog.close();
  // Keep startShare() synchronous with this click so getDisplayMedia() has user activation.
  if (!live) {
    if (useNativeShareNow()) startNativeShare();
    else startShare();
  }
};

function setQualityPicker(open) {
  qualityPop.hidden = !open;
  qualityBtn.setAttribute('aria-expanded', String(open));
  if (!open) return;
  renderQualityPicker();
  const rect = qualityBtn.getBoundingClientRect();
  const width = qualityPop.offsetWidth;
  qualityPop.style.left = `${Math.min(Math.max(8, rect.left + rect.width / 2 - width / 2), innerWidth - width - 8)}px`;
  qualityPop.style.bottom = `${innerHeight - rect.top + 10}px`;
}

qualityBtn.onclick = () => setQualityPicker(qualityPop.hidden);
if ($('mode-jogo')) {
  $('mode-jogo').onclick = () => {
    if (quality.priority === 'motion') {
      setQualityPicker(qualityPop.hidden);
    } else {
      const p = QUALITY_PRESETS[0];
      setQuality({ height: p.height, fps: p.fps, priority: p.priority });
    }
  };
}
if ($('mode-texto')) {
  $('mode-texto').onclick = () => {
    if (quality.priority === 'text') {
      setQualityPicker(qualityPop.hidden);
    } else {
      const p = QUALITY_PRESETS[2];
      setQuality({ height: p.height, fps: p.fps, priority: p.priority });
    }
  };
}
document.addEventListener('pointerdown', (e) => {
  if (!qualityPop.hidden && !qualityPop.contains(e.target) && !qualityBtn.contains(e.target) && !$('mode-pill')?.contains(e.target)) setQualityPicker(false);
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !qualityPop.hidden) {
    setQualityPicker(false);
    qualityBtn.focus();
  }
});
renderQualityPicker();

// "Tentar de novo": an ICE restart (new offer with fresh ICE credentials).
// Only the participant with the higher number sends it, so both sides
// clicking at once can't produce two colliding offers; the other one asks.
function retryConnection(peer, manual = false) {
  if (manual) peer.autoRetries = 0;
  clearAutoRetry(peer);
  clearTimeout(peer.retryUiTimer);
  peer.retrying = true;
  refresh();
  peer.retryUiTimer = setTimeout(() => {
    peer.retryUiTimer = null;
    if (peers.get(peer.id) === peer && peer.pc.connectionState !== 'connected') {
      peer.retrying = false; // give the button back if nothing changed
      refresh();
    }
  }, 15_000);
  if (myId > peer.id) restartIce(peer);
  else send(peer.id, { restart: true });
}

function restartIce(peer) {
  if (peer.pc.signalingState === 'closed') return;
  const now = Date.now();
  if (now - (peer.lastRestartAt || 0) < 2500) return;
  peer.lastRestartAt = now;
  enqueue(peer, async () => {
    if (peer.pc.signalingState === 'closed') return;
    await sendLocalDescription(peer, await peer.pc.createOffer({ iceRestart: true }));
  });
}

function togglePip(video) {
  if (document.pictureInPictureElement === video) {
    document.exitPictureInPicture().catch(() => {});
  } else {
    video.requestPictureInPicture().catch((err) => console.warn('picture-in-picture', err));
  }
}

// ---------- tela cheia (estilo YouTube / Twitch no celular) ----------

// The whole screen card goes fullscreen so controls stay over the picture.
// On Android, Fullscreen API + screen.orientation.lock('landscape') rotates
// natively. On iPhone Safari (no Element.requestFullscreen or orientation.lock)
// or when rotation lock is on, the card moves to document.body ("theater",
// escaping overflow/scroll-snap clipping) and rotates 90deg in CSS while the
// phone is upright — automatically un-rotating if the user turns the phone.
let theaterCard = null;
let autoTheater = false;
const phoneLandscape = matchMedia('(orientation: landscape) and (max-height: 540px) and (pointer: coarse)');
const isTouchDevice = () => matchMedia('(pointer: coarse)').matches;
const isPhonePlayer = () => isTouchDevice() || (typeof mobile !== 'undefined' && mobile.matches);

function isFullscreen(card) {
  return document.fullscreenElement === card || theaterCard === card;
}

function activeFullscreenCard() {
  if (theaterCard) return theaterCard;
  const full = document.fullscreenElement;
  return full?.classList.contains('screen') ? full : null;
}

function resetVideoZoom(card) {
  if (!card) return;
  card.classList.remove('fill-mode', 'zoomed');
  const video = card.querySelector('video');
  if (video) {
    video.style.transform = '';
    video._zoom = { scale: 1, tx: 0, ty: 0 };
  }
}

function applyAutoRotation(card) {
  if (!card || !isPhonePlayer()) return;
  if (window.innerHeight > window.innerWidth) {
    card.classList.add('rotated');
  } else {
    card.classList.remove('rotated');
  }
}

function toggleRotateFullscreen(card) {
  if (!card || !isFullscreen(card)) return;
  card.classList.toggle('rotated');
  resetVideoZoom(card);
  flashScreenUi(card);
}

function toggleFullscreen(card) {
  if (isFullscreen(card)) {
    exitFullscreen();
    return;
  }
  const touch = isPhonePlayer();
  if (document.fullscreenEnabled && card.requestFullscreen) {
    card.requestFullscreen({ navigationUI: 'hide' }).then(
      () => {
        if (!touch) return;
        const lock = screen.orientation?.lock?.('landscape');
        if (lock && typeof lock.then === 'function') {
          lock.catch(() => applyAutoRotation(card));
        } else {
          applyAutoRotation(card);
        }
      },
      () => {
        setTheater(card);
        applyAutoRotation(card);
      },
    );
  } else {
    setTheater(card);
    applyAutoRotation(card);
  }
}

function exitFullscreen() {
  closeCamStage();
  const card = activeFullscreenCard();
  if (card) {
    card.classList.remove('rotated');
    resetVideoZoom(card);
  }
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  setTheater(null);
}

// Only the classes + safe DOM lift out of scrollable/overflow containers: safe to call from refresh().
function placeTheater(card, auto = false) {
  if (theaterCard && theaterCard !== card) {
    const prev = theaterCard;
    prev.classList.remove('theater', 'rotated', 'show-ui');
    resetVideoZoom(prev);
    if (prev._theaterHome) {
      const [parent, next] = prev._theaterHome;
      prev._theaterHome = null;
      if (parent && parent.isConnected) {
        if (next && next.parentNode === parent) parent.insertBefore(prev, next);
        else parent.append(prev);
      }
    }
  }
  theaterCard = card;
  autoTheater = !!card && auto;
  if (card) {
    if (!card._theaterHome && card.parentNode !== document.body) {
      card._theaterHome = [card.parentNode, card.nextSibling];
      document.body.append(card);
    }
    card.classList.add('theater');
  }
  document.body.classList.toggle('in-theater', !!card);
}

function setTheater(card, auto = false) {
  placeTheater(card, auto);
  refresh();
  if (card) flashScreenUi(card); // show controls briefly like YouTube/Twitch
}

document.addEventListener('fullscreenchange', () => {
  const full = document.fullscreenElement;
  if (full) {
    flashScreenUi(full);
  } else {
    document.querySelectorAll('.screen.rotated, .screen.zoomed, .screen.fill-mode').forEach((c) => {
      c.classList.remove('rotated');
      resetVideoZoom(c);
    });
    try { screen.orientation?.unlock?.(); } catch { /* unsupported */ }
  }
  refresh();
});

function syncFullscreenRotation() {
  const card = activeFullscreenCard();
  if (!card) return;
  // If the user physically turned the phone sideways, drop CSS rotation so
  // native landscape fills the display cleanly.
  if (window.innerWidth > window.innerHeight && card.classList.contains('rotated')) {
    card.classList.remove('rotated');
    resetVideoZoom(card);
  }
}
window.addEventListener('resize', syncFullscreenRotation);
window.addEventListener('orientationchange', syncFullscreenRotation);

phoneLandscape.addEventListener('change', () => {
  if (phoneLandscape.matches) {
    if (theaterCard || document.fullscreenElement || camStage.who !== null) {
      syncFullscreenRotation();
      return;
    }
    const watched = [...peers.values()].find((p) => p.sharing && p.iWatch);
    if (watched) setTheater(watched.screen.card, true);
  } else if (autoTheater) {
    setTheater(null);
  }
});

// On touch screens the player HUD (both inline and fullscreen) hides after a
// few seconds; a single tap toggles it back, matching YouTube & Twitch.
function flashScreenUi(card) {
  if (!card) return;
  if (!isFullscreen(card) && !isPhonePlayer()) return;
  card.classList.add('show-ui');
  clearTimeout(card.uiTimer);
  card.uiTimer = setTimeout(() => card.classList.remove('show-ui'), 3500);
}

function toggleScreenUi(card) {
  if (!card) return;
  if (!isFullscreen(card) && !isPhonePlayer()) return;
  if (card.classList.contains('show-ui')) {
    clearTimeout(card.uiTimer);
    card.classList.remove('show-ui');
  } else {
    flashScreenUi(card);
  }
}

// One volume and mute for every stream you watch, saved in this browser.
let soundVolume = Math.min(1, Math.max(0, Number(load('volume') || 1)));
let soundMuted = load('muted') === '1';

function setVolume(value) {
  soundVolume = value;
  save('volume', String(value));
  if (value > 0 && soundMuted) setSoundMuted(false);
  else refresh();
}

function setSoundMuted(muted) {
  soundMuted = muted;
  save('muted', muted ? '1' : '');
  refresh();
}

function setWatch(peer, watch) {
  peer.iWatch = watch;
  if (watch) {
    // The click on "Assistir" lets the browser play sound: attach & unmute right here.
    attachScreenStream(peer);
    const video = peer.screen.video;
    video.volume = soundVolume * personAudio(peer).screen;
    video.muted = soundMuted;
    video.play().catch(() => {});
    flashScreenUi(peer.screen.card);
  } else {
    if (isFullscreen(peer.screen.card)) exitFullscreen();
    else resetVideoZoom(peer.screen.card);
    closeNativePc(peer);
    attachScreenStream(peer);
  }
  send(peer.id, { watch });
  refresh(); // also tells everyone else (broadcastWatching)
}

// Everyone learns who watches whom, for "assistindo Rafa" and the viewers
// on each screen. The sharer already knew from { watch }; this is the same
// fact for the rest of the room. Sent only when it changes.
function myWatching() {
  return [...peers.values()].filter((p) => p.iWatch && p.sharing).map((p) => p.id).sort((a, b) => a - b);
}
let lastWatching = '[]';
function broadcastWatching() {
  const list = myWatching();
  const text = JSON.stringify(list);
  if (text === lastWatching) return;
  lastWatching = text;
  peers.forEach((peer) => send(peer.id, { watching: list }));
}

function removePeer(id) {
  const peer = peers.get(id);
  if (!peer) return;
  const wasWatching = peer.watchesMe;
  clearAutoRetry(peer);
  clearTimeout(peer.retryUiTimer);
  if (nativeShare.viewers.delete(id)) {
    window.__TAURI__?.core?.invoke('native_share_remove_viewer', { peer: id }).catch(() => {});
  }
  nativeShare.unsupported.delete(id);
  closeNativePc(peer);
  peer.pc.close();
  peer.voiceAnalyser = dropAnalyser(peer.voiceAnalyser);
  dropVoiceBoost(peer);
  if (document.pictureInPictureElement === peer.screen.video) document.exitPictureInPicture().catch(() => {});
  peer.screen.card.remove();
  peer.voiceAudio?.remove();
  peers.delete(id);
  if (wasWatching && !nativeShare.active && localTrack) {
    peers.forEach((p) => { if (p.watchesMe) tuneSender(p); });
  }
  refresh();
}

// ---------- compartilhar / parar / sair ----------

shareBtn.onclick = () => {
  if (isSharing()) {
    stopShare();
    return;
  }
  if (useNativeShareNow()) {
    if (nativePicker.available) openShareDialog();
    else startNativeShare();
    return;
  }
  // 1-click straight into the browser/OS picker (no redundant modal or double audio switch).
  // Quality/FPS lives in the dock pill before sharing and in the Ao vivo pill while sharing.
  startShare();
};

// What is shared also brings its sound when the browser allows it:
// - Tabs (`displaySurface: 'browser'`) are natively isolated to that tab.
// - Windows (`windowAudio: 'window'`) capture only that window's process audio
//   on Chromium 132+ (Windows 11 / macOS), never the call.
// - Full screens (`systemAudio: 'include'`) ask for `restrictOwnAudio: true` so
//   the browser excludes CPX Call's own audio from system loopback.
// When the OS/browser cannot guarantee isolation (e.g. Linux PipeWire, Firefox,
// older Chrome, or capturing the same browser window), a real-time anti-loopback
// guard mutes system loopback whenever call voices are playing so viewers never
// hear themselves echo back.
const SHARE_AUDIO = {
  echoCancellation: false,
  noiseSuppression: false,
  autoGainControl: false,
  restrictOwnAudio: true,
  suppressLocalAudioPlayback: false,
};

let shareAudioIsolated = true;
let shareAudioGuard = null; // { ctx, source, gain, dest, track, timer, lastCallAudioAt }

function shareAudioOutboundTrack() {
  return shareAudioGuard?.track ?? localAudio;
}

function isSameBrowserWindow(label) {
  if (!label) return false;
  const low = label.toLowerCase();
  if (low.includes('cpx call')) return true;
  // In the Windows Tauri app (WebView2), the app runs in its own process, so
  // sharing Chrome/Edge/Brave/games is always a completely separate process.
  if (nativeDesktop) return false;
  const ua = navigator.userAgent.toLowerCase();
  const isEdge = ua.includes('edg/');
  const isOpera = ua.includes('opr/');
  const isVivaldi = ua.includes('vivaldi');
  const isBrave = !!navigator.brave;
  const isFirefox = ua.includes('firefox');
  if (isEdge) return low.includes('edge');
  if (isFirefox) return low.includes('firefox');
  if (isOpera) return low.includes('opera');
  if (isVivaldi) return low.includes('vivaldi');
  if (isBrave) return low.includes('brave');
  if (ua.includes('chrome')) return low.includes('chrome') || low.includes('chromium');
  return false;
}

function anyCallAudioPlaying() {
  if (typeof soundpad === 'object' && soundpad.playing) return true;
  for (const peer of peers.values()) {
    if (peer.iWatch && peer.hasAudio && !soundMuted && soundVolume > 0 && personAudio(peer).screen > 0) {
      return true;
    }
    if (!voice.joined || voice.deafened || !peer.voiceIn || peer.voiceMuted) continue;
    if (personAudio(peer).muted) continue;
    if (peer.speaking) return true;
    const nativeLvl = typeof remoteVoiceLevel === 'function' ? remoteVoiceLevel(peer) : null;
    if (nativeLvl !== null && nativeLvl > 0.003) return true;
    if (peer.voiceAnalyser && typeof levelOf === 'function' && levelOf(peer.voiceAnalyser) > 0.006) return true;
  }
  return false;
}

function dropShareAudioGuard() {
  if (!shareAudioGuard) return;
  const g = shareAudioGuard;
  shareAudioGuard = null;
  clearInterval(g.timer);
  try { g.source.disconnect(); } catch { /* ignore */ }
  try { g.gain.disconnect(); } catch { /* ignore */ }
  try { g.track.stop(); } catch { /* ignore */ }
  g.ctx.close().catch(() => {});
}

function buildShareAudioGuard(rawAudio) {
  dropShareAudioGuard();
  if (typeof AudioContext !== 'function') return null;
  try {
    const ctx = new AudioContext({ latencyHint: 'interactive' });
    const source = ctx.createMediaStreamSource(new MediaStream([rawAudio]));
    const gain = ctx.createGain();
    gain.gain.value = rawAudio.enabled ? 1 : 0;
    const dest = ctx.createMediaStreamDestination();
    source.connect(gain).connect(dest);
    const track = dest.stream.getAudioTracks()[0];
    track.contentHint = 'music';
    track.enabled = rawAudio.enabled;
    const guard = { ctx, source, gain, dest, track, timer: null, lastCallAudioAt: 0 };
    guard.timer = setInterval(() => {
      if (shareAudioGuard !== guard) return;
      if (ctx.state === 'suspended') ctx.resume().catch(() => {});
      const nowMs = performance.now();
      const userMuted = !localAudio || !localAudio.enabled;
      if (userMuted) {
        gain.gain.setTargetAtTime(0, ctx.currentTime, 0.005);
        return;
      }
      if (anyCallAudioPlaying()) {
        guard.lastCallAudioAt = nowMs;
        gain.gain.setTargetAtTime(0, ctx.currentTime, 0.005); // 5ms instant mute: zero echo
      } else if (nowMs - guard.lastCallAudioAt > 340) {
        gain.gain.setTargetAtTime(1, ctx.currentTime, 0.04); // 40ms smooth restore
      }
    }, 20);
    shareAudioGuard = guard;
    return guard;
  } catch (err) {
    console.warn('shareAudioGuard', err);
    return null;
  }
}

async function detectAudioIsolation(videoTrack, audioTrack) {
  if (!audioTrack) return true;
  const surface = videoTrack?.getSettings?.().displaySurface || '';
  if (surface === 'browser') return true; // tab capture is strictly isolated to that tab
  let settings = audioTrack.getSettings?.() || {};
  if (settings.restrictOwnAudio === true) return true;
  // Explicitly request restrictOwnAudio in case the initial dict was ignored.
  try {
    await audioTrack.applyConstraints({ restrictOwnAudio: true });
    settings = audioTrack.getSettings?.() || {};
    if (settings.restrictOwnAudio === true) return true;
  } catch { /* unsupported on this browser/OS */ }
  // Window capture of a separate app/game (not the same browser) is process-isolated.
  if (surface === 'window' && !isSameBrowserWindow(videoTrack?.label || '')) return true;
  return false;
}

// By default, Chrome and Edge bring the chosen window or tab to the front as
// soon as sharing starts, which hides the call. A CaptureController asks them
// to stay here instead, so you can see that the share worked. It has to be
// called right after the picker resolves; browsers without it just switch.
async function getDisplay(options) {
  const controller = !isTouchDevice() && typeof CaptureController === 'function' ? new CaptureController() : null;
  const stream = await navigator.mediaDevices.getDisplayMedia(controller ? { ...options, controller } : options);
  try {
    controller?.setFocusBehavior?.('no-focus-change');
  } catch {
    // Whole screens can't take focus anyway, and some captures refuse the call.
  }
  return stream;
}

async function captureScreen() {
  const video = captureConstraints(false);
  const base = {
    video,
    selfBrowserSurface: 'exclude', // never allow picking the CPX Call tab itself
    surfaceSwitching: 'include',
    preferCurrentTab: false,
  };
  try {
    // Always offer audio in the picker: windowAudio: 'window' isolates per-app audio
    // on Chromium 132+, tab audio is natively isolated, and full-screen system audio
    // uses restrictOwnAudio + our Anti-Loopback Guard so call voices never echo.
    return await getDisplay({
      ...base,
      audio: SHARE_AUDIO,
      windowAudio: 'window',
      systemAudio: 'include',
    });
  } catch (err) {
    if (err.name === 'NotAllowedError' || err.name === 'AbortError') throw err; // picker cancelled
    try {
      return await getDisplay({ video, audio: true });
    } catch (err2) {
      if (err2.name === 'NotAllowedError' || err2.name === 'AbortError') throw err2;
      // A browser that rejects audio capture outright: share without sound.
      return getDisplay({ video, audio: false });
    }
  }
}

// A fresh capture's tracks become what we share (first share or a switch).
async function adoptShareTracks(stream) {
  dropShareAudioGuard();
  sharePaused = false;
  shareAudioIsolated = true;
  localTrack = stream.getVideoTracks()[0];
  localAudio = stream.getAudioTracks()[0] ?? null;
  if (localAudio) {
    localAudio.contentHint = 'music'; // Opus in music mode, not voice
    shareAudioIsolated = await detectAudioIsolation(localTrack, localAudio);
    if (!shareAudioIsolated) {
      // OS/browser did not isolate CPX Call audio: enable browser AEC if accepted
      // and wrap with the real-time Anti-Loopback Guard so call voices never echo.
      try {
        await localAudio.applyConstraints({
          echoCancellation: true,
          noiseSuppression: false,
          autoGainControl: false,
        });
      } catch { /* keep raw track under our Web Audio guard */ }
      buildShareAudioGuard(localAudio);
    }
    localAudio.onended = () => { // sound stopped but the screen goes on
      dropShareAudioGuard();
      localAudio = null;
      shareAudioIsolated = true;
      peers.forEach((peer) => {
        sendScreenTo(peer);
        send(peer.id, shareInfo());
      });
      refresh();
    };
  }
  // "motion" keeps the frame rate (games); "text" keeps sharpness (code).
  localTrack.contentHint = PRIORITY[quality.priority].hint;
  localTrack.onmute = () => { sharePaused = true; refresh(); };
  localTrack.onunmute = () => { sharePaused = false; refresh(); };
  localTrack.onended = stopShare; // the browser's own "stop sharing" bar
}

const NO_SOUND_TIP = 'Sem som: na janela de escolha, ative a chavinha "Compartilhar também o áudio" antes de clicar em Compartilhar. Clique em "Trocar" para ativar.';
const ANTI_ECHO_TIP = 'Proteção anti-eco ativada: o som da tela silencia automaticamente enquanto alguém fala na call para ninguém se escutar. Para som 100% isolado, compartilhe a janela do jogo ou a aba.';

async function startShare() {
  let stream;
  try {
    stream = await captureScreen();
  } catch (err) {
    if (err?.name && err.name !== 'NotAllowedError' && err.name !== 'AbortError') {
      toast('Não deu para compartilhar a tela neste navegador.', 5000);
    }
    return; // usuário cancelou a escolha ou navegador não suportou
  }
  await adoptShareTracks(stream);
  if (!localAudio) toast(NO_SOUND_TIP, 9000);
  else if (!shareAudioIsolated) toast(ANTI_ECHO_TIP, 9000);
  setPreview(previewOn);
  retuneCamera(); // the camera steps down while you share
  lastShareInfo = JSON.stringify(shareInfo());
  peers.forEach((peer) => send(peer.id, shareInfo())); // media only once they ask
  refresh();
}

// "Trocar tela" (#187): another window or screen without stopping. The same
// senders get the new tracks (replaceTrack, no renegotiation), so whoever is
// watching keeps watching; the old capture only stops once the new one is out
// there (no black frame). Cancelling the picker keeps the current screen.
let switchingShare = false;
async function switchShare() {
  if (nativeShare.active && nativePicker.available) {
    openShareDialog({ switchNative: true });
    return;
  }
  if (!localTrack || switchingShare) return;
  switchingShare = true;
  let stream;
  try {
    stream = await captureScreen();
  } catch {
    return; // cancelled: the current screen goes on
  } finally {
    switchingShare = false;
  }
  if (!localTrack) { // stopped while the picker was open
    stream.getTracks().forEach((t) => t.stop());
    return;
  }
  const old = [localTrack, localAudio].filter(Boolean);
  for (const track of old) track.onended = null; // stopping them must not end the share
  const hadSound = !!localAudio;
  await adoptShareTracks(stream);
  await Promise.all([...peers.values()].map(sendScreenTo));
  old.forEach((track) => track.stop());
  setPreview(previewOn);
  broadcastShareInfo(); // the sound may have come or gone
  toast(
    hadSound && !localAudio ? `Tela trocada. ${NO_SOUND_TIP}`
      : localAudio && !shareAudioIsolated ? `Tela trocada. ${ANTI_ECHO_TIP}`
      : 'Tela trocada.',
    (hadSound && !localAudio) || (localAudio && !shareAudioIsolated) ? 9000 : 2500,
  );
  refresh();
}
function toggleShareAudioLive() {
  if (nativeShare.active) {
    if (!nativeShare.audio) {
      toast('Essa transmissão começou sem som. Pare e inicie novamente com a chavinha de som ligada.', 6000);
      return;
    }
    nativeShare.audioMuted = !nativeShare.audioMuted;
    nativeDesktop?.invoke('native_share_set_audio_muted', { muted: nativeShare.audioMuted }).catch(() => {});
    broadcastShareInfo();
    refresh();
    return;
  }
  if (!localAudio) {
    toast(NO_SOUND_TIP, 7000);
    return;
  }
  localAudio.enabled = !localAudio.enabled;
  if (shareAudioGuard) {
    shareAudioGuard.track.enabled = localAudio.enabled;
    if (!localAudio.enabled) {
      shareAudioGuard.gain.gain.setTargetAtTime(0, shareAudioGuard.ctx.currentTime, 0.005);
    }
  }
  broadcastShareInfo();
  refresh();
}
$('lp-info').onclick = openShareDialog;
$('lp-switch').onclick = switchShare;
$('lp-audio').onclick = toggleShareAudioLive;
$('lp-stop').onclick = stopShare;

// Our own preview is one more video to decode and paint, so it starts hidden.
// Switch/quality/stop live exclusively in the Ao vivo pill (zero duplicates).
let previewOn = load('preview') === 'on';
localScreen.watchBtn.textContent = 'Mostrar prévia';
localScreen.pipBtn.remove(); // no point floating your own screen
localScreen.soundBtn.remove(); // your own sound is never played back to you
localScreen.volume.remove();
localScreen.unwatchBtn.textContent = 'Esconder prévia';
localScreen.watchBtn.onclick = () => setPreview(true);
localScreen.unwatchBtn.onclick = () => setPreview(false);

function setPreview(on) {
  previewOn = on;
  save('preview', on ? 'on' : '');
  localScreen.video.srcObject = on && localTrack ? new MediaStream([localTrack]) : null;
  refresh();
}

// ---------- compartilhamento nativo na GPU (app Windows, desktop/src/native_share.rs) ----------

const nativeDesktop = window.__TAURI__?.core ?? null;
let startingNativeShare = false;

function nativeStunServers() {
  const urls = [];
  for (const server of iceServers) {
    const list = Array.isArray(server?.urls) ? server.urls : server?.urls ? [server.urls] : [];
    for (const u of list) {
      if (typeof u === 'string' && u.startsWith('stun:')) urls.push(u);
    }
  }
  return urls;
}

function nativeTurnServers() {
  const turns = [];
  for (const server of iceServers) {
    if (!server?.username || !server?.credential) continue;
    const list = Array.isArray(server?.urls) ? server.urls : server?.urls ? [server.urls] : [];
    for (const u of list) {
      if (typeof u === 'string' && u.startsWith('turn:') && !u.includes('transport=tcp')) {
        turns.push({ url: u, username: server.username, credential: server.credential });
      }
    }
  }
  return turns;
}

function nativeShareOptions(sourceOverride) {
  const caps = currentCaps();
  const maxBitrate = qualityBitrate(caps.maxHeight, caps.fps);
  const minBitrate = Math.min(400_000, Math.round(maxBitrate / 3));
  const src = sourceOverride ?? nativePicker.selected;
  return {
    ...(src?.id ? { sourceId: src.id } : {}),
    audio: wantShareAudio,
    height: caps.maxHeight,
    fps: caps.fps,
    bitrate: maxBitrate,
    minBitrate,
    maxBitrate,
    stunServers: nativeStunServers(),
    turnServers: nativeTurnServers(),
  };
}

function handleNativeShareEvent(ev) {
  if (!ev || !nativeShare.active || ev.sessionId !== nativeShare.sessionId) return;
  const peerId = ev.peerId;
  switch (ev.kind) {
    case 'offer':
      if (typeof ev.sdp === 'string') {
        send(peerId, { native: { description: { type: 'offer', sdp: ev.sdp } } });
      }
      break;
    case 'candidate':
      if (ev.candidate) {
        send(peerId, { native: { candidate: ev.candidate, role: 'sender' } });
      }
      break;
    case 'connected':
      nativeShare.unsupported.delete(peerId);
      refresh();
      break;
    case 'disconnected':
      nativeShare.viewers.delete(peerId);
      refresh();
      break;
    case 'unsupported': {
      nativeShare.viewers.delete(peerId);
      nativeShare.unsupported.add(peerId);
      send(peerId, { native: { stop: true } });
      const peer = peers.get(peerId);
      const who = peer ? displayName(peer) : `Participante ${peerId}`;
      toast(`${who} não aceita H.264 nativo (ex.: Firefox sem OpenH264). Desligue a captura nativa para compartilhar com essa pessoa.`, 8000);
      refresh();
      break;
    }
  }
}

function syncNativeViewer(peer) {
  if (!nativeShare.active || !nativeDesktop) return;
  if (peer.watchesMe) {
    if (!nativeShare.viewers.has(peer.id)) {
      nativeShare.viewers.add(peer.id);
      nativeDesktop.invoke('native_share_add_viewer', { peer: peer.id }).catch((err) => {
        console.warn('native add viewer', err);
        nativeShare.viewers.delete(peer.id);
      });
    }
  } else if (nativeShare.viewers.delete(peer.id)) {
    nativeDesktop.invoke('native_share_remove_viewer', { peer: peer.id }).catch(() => {});
    send(peer.id, { native: { stop: true } });
  }
}

function nativeShareAnswer(peerId, sdp) {
  if (!nativeShare.active || !nativeDesktop || !nativeShare.viewers.has(peerId) || typeof sdp !== 'string') return;
  nativeDesktop.invoke('native_share_answer', { peer: peerId, sdp }).catch((err) => console.warn('native answer', err));
}

function nativeShareCandidate(peerId, candidate) {
  if (!nativeShare.active || !nativeDesktop || !nativeShare.viewers.has(peerId) || typeof candidate !== 'string') return;
  nativeDesktop.invoke('native_share_candidate', { peer: peerId, candidate }).catch(() => {});
}

async function startNativeShare() {
  if (!nativeShare.supported || !nativeDesktop || isSharing() || startingNativeShare) return;
  startingNativeShare = true;
  try {
    const info = await nativeDesktop.invoke('native_share_start', { options: nativeShareOptions() });
    nativeShare.active = true;
    nativeShare.sessionId = info?.sessionId || 0;
    nativeShare.encoder = info?.encoder || '';
    nativeShare.width = info?.width || 0;
    nativeShare.height = info?.height || 0;
    nativeShare.audio = !!info?.audio;
    nativeShare.audioMuted = false;
    nativeShare.viewers.clear();
    nativeShare.unsupported.clear();
    if (wantShareAudio && !nativeShare.audio && info?.audioError) {
      toast(`Compartilhando sem som (${info.audioError}).`, 7000);
    }
    retuneCamera();
    lastShareInfo = JSON.stringify(shareInfo());
    peers.forEach((peer) => send(peer.id, shareInfo()));
    refresh();
  } catch (err) {
    toast(`Não deu para usar a captura na placa de vídeo (${err}). Você pode desligar a opção e usar a captura normal.`, 7000);
  } finally {
    startingNativeShare = false;
  }
}

async function updateNativeShareQuality(sourceOverride) {
  if (!nativeShare.active || !nativeDesktop) return;
  try {
    const info = await nativeDesktop.invoke('native_share_update_quality', { options: nativeShareOptions(sourceOverride) });
    if (!nativeShare.active) return;
    if (info?.encoder) nativeShare.encoder = info.encoder;
    if (info?.width) nativeShare.width = info.width;
    if (info?.height) nativeShare.height = info.height;
    if (typeof info?.audio === 'boolean') nativeShare.audio = info.audio;
    broadcastShareInfo();
    refresh();
  } catch (err) {
    console.warn('native quality', err);
    toast(`Não deu para atualizar a captura nativa (${err}).`, 5000);
  }
}

async function switchNativeShare(source) {
  if (!nativeShare.active || !nativeDesktop || !source) return;
  nativePicker.selected = source;
  await updateNativeShareQuality(source);
  toast(`Transmitindo ${source.name || 'nova tela'}.`, 2500);
}

function stopNativeShare() {
  if (!nativeShare.active) return;
  const viewers = [...nativeShare.viewers];
  nativeShare.active = false;
  nativeShare.sessionId = 0;
  nativeShare.encoder = '';
  nativeShare.width = 0;
  nativeShare.height = 0;
  nativeShare.audio = false;
  nativeShare.audioMuted = false;
  nativeShare.viewers.clear();
  nativeShare.unsupported.clear();
  nativeDesktop?.invoke('native_share_stop').catch(() => {});
  retuneCamera();
  peers.forEach((peer) => {
    peer.watchesMe = false;
    if (viewers.includes(peer.id)) send(peer.id, { native: { stop: true } });
    send(peer.id, { sharing: false });
  });
  refresh();
}

if (nativeDesktop) {
  window.cpxDesktop = Object.assign(window.cpxDesktop || {}, {
    nativeShareEvent: handleNativeShareEvent,
  });
  nativeDesktop.invoke('native_share_available').then((ok) => {
    if (!ok) return;
    nativeShare.supported = true;
    if (myId !== null) shareBtn.disabled = false;
    if (shareDialog.open) renderShareDialogMode();
    nativeDesktop.invoke('native_share_list_sources').then((list) => {
      if (list && (Array.isArray(list.windows) || Array.isArray(list.monitors))) {
        nativePicker.available = true;
      }
    }).catch(() => {});
  }).catch(() => {}); // app older than native sharing support
  window.addEventListener('pagehide', () => {
    if (nativeShare.active) nativeDesktop.invoke('native_share_stop').catch(() => {});
  });
}

function stopShare() {
  if (nativeShare.active) {
    stopNativeShare();
    return;
  }
  if (!localTrack) return;
  adaptLevel = 0;
  drops = 0;
  strikes = 0;
  calm = 0;
  sharePaused = false;
  localShareStats = { height: 0, fps: 0, codec: '', mbps: 0 };
  localBytesPrev.clear();
  localTrack.onmute = null;
  localTrack.onunmute = null;
  localTrack.onended = null;
  localTrack.stop();
  localTrack = null;
  if (localAudio) {
    localAudio.onended = null;
    localAudio.stop();
    localAudio = null;
  }
  dropShareAudioGuard();
  shareAudioIsolated = true;
  localScreen.video.srcObject = null;
  retuneCamera();
  peers.forEach((peer) => {
    peer.watchesMe = false;
    sendScreenTo(peer);
    send(peer.id, { sharing: false });
  });
  refresh();
}

function leaveRoom(title, text, action) {
  left = true;
  leaveVoice();
  stopCamera();
  clearTimeout(reconnectTimer);
  stopShare();
  ws?.close();
  clearInterval(timer);
  [...peers.keys()].forEach(removePeer);
  shareBtn.disabled = true;
  setChatEnabled(false);
  releaseLock?.();
  showNotice(title, text, action);
}

