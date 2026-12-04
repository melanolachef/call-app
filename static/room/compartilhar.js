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
const CALM_TO_STEP_UP = 24; // ~2 min fine
const MAX_DROPS_TO_STEP_UP = 2;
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
  return { sharing: true, audio: !!localAudio, mode: shareMode, height, fps: caps.fps };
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
    if (++calm >= CALM_TO_STEP_UP && adaptLevel > 0 && drops < MAX_DROPS_TO_STEP_UP) {
      adaptLevel--;
      calm = 0;
    }
  }
  const after = currentCaps();
  if (after.fps === before.fps && after.maxHeight === before.maxHeight) return;
  retune();
  if (after.fps < before.fps || after.maxHeight < before.maxHeight) {
    toast(`Seu PC está no limite: a transmissão foi para ${after.maxHeight}p a ${after.fps} FPS para não travar o jogo. ${drops < MAX_DROPS_TO_STEP_UP ? 'Volta sozinha quando aliviar.' : 'Fica assim até o fim desta transmissão.'}`, 7000);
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
    stats.forEach((s) => {
      if (s.type !== 'outbound-rtp') return;
      if (s.qualityLimitationReason === 'cpu') limited = true;
      if (s.frameHeight) bestHeight = Math.max(bestHeight, s.frameHeight);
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

function captureConstraints() {
  const caps = currentCaps();
  return { frameRate: { ideal: caps.fps, max: caps.fps }, height: { max: caps.maxHeight } };
}

function encoderSettings(sender) {
  const caps = currentCaps();
  const height = sender.track.getSettings().height || caps.maxHeight;
  let maxBitrate = qualityBitrate(caps.maxHeight, caps.fps, quality.priority);
  if (!nativeShare.active && viewerCount() >= 3) {
    maxBitrate = Math.min(maxBitrate, 6_000_000);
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

// ---------- caixa de qualidade ----------

const qualityBtn = $('quality-btn');
const qualityPop = $('quality-pop');
const shareDialog = $('share-dialog');
let wantShareAudio = load('shareAudio') !== '0';
let wantNativeShare = load('nativeShare') === 'on';
let shareDialogPutBack = null;
const shareQualityLabels = [$('share-quality')]; // live "720p · 30" buttons (dock + preview bar)
$('share-quality').onclick = openShareDialog;

function useNativeShareNow() {
  return nativeShare.supported && wantNativeShare;
}

function renderShareSummary() {
  const { height, fps, priority } = quality;
  const parts = [`${height}p`, `${fps} fps`, PRIORITY[priority].label];
  if (nativeShare.active) {
    parts.push('na GPU');
  } else if (!isSharing()) {
    if (useNativeShareNow()) parts.push('na GPU', 'sem som');
    else parts.push(wantShareAudio ? 'com som' : 'sem som');
  }
  $('sd-summary').textContent = parts.join(' · ');
}

function renderShareDialogMode() {
  const live = isSharing();
  const nativeSelected = !live && useNativeShareNow();
  $('sd-native-row').hidden = live || !nativeShare.supported;
  $('sd-native').checked = wantNativeShare;
  $('sd-audio-row').hidden = live || nativeSelected;
  $('sd-audio').checked = wantShareAudio;
  $('sd-go').textContent = live
    ? 'Pronto'
    : nativeSelected ? 'Transmitir tela principal' : 'Escolher tela e transmitir';
  renderShareSummary();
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
  for (const btn of shareQualityLabels) btn.textContent = compact;
  renderShareSummary();
  // Hidden popup, unless its controls are borrowed by the share dialog or settings page.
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

// Discord-style share quality panel (#257): opens right when clicking
// "Compartilhar tela", reusing the same controls as Settings › Transmissão.
function openShareDialog() {
  if (shareDialog.open) return;
  if (typeof closeSettings === 'function' && $('settings')?.open) closeSettings();
  setQualityPicker(false);
  const live = isSharing();
  $('sd-title').textContent = live ? 'Qualidade da transmissão' : 'Compartilhar tela';
  $('sd-cancel').hidden = live;
  renderShareDialogMode();
  const parts = [...qualityPop.children].filter((node) => node.id !== 'q-title');
  shareDialogPutBack = borrowNodes(parts, $('sd-quality'));
  renderQualityPicker();
  shareDialog.showModal();
  $('sd-go').focus();
}

shareDialog.addEventListener('close', () => {
  shareDialogPutBack?.();
  shareDialogPutBack = null;
});
$('sd-close').onclick = $('sd-cancel').onclick = () => shareDialog.close();
$('sd-native').onchange = () => {
  wantNativeShare = $('sd-native').checked;
  save('nativeShare', wantNativeShare ? 'on' : '');
  renderShareDialogMode();
};
window.addEventListener('native-share-pref-changed', () => {
  wantNativeShare = load('nativeShare') === 'on';
  if (shareDialog.open) renderShareDialogMode();
});
$('sd-audio').onchange = () => {
  wantShareAudio = $('sd-audio').checked;
  save('shareAudio', wantShareAudio ? '' : '0');
  renderShareSummary();
};
$('sd-go').onclick = () => {
  const live = isSharing();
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
    if (theaterCard || document.fullscreenElement) {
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
    // The click on "Assistir" lets the browser play sound: unmute right here.
    const video = peer.screen.video;
    video.volume = soundVolume * personAudio(peer).screen;
    video.muted = soundMuted;
    video.play().catch(() => {});
    flashScreenUi(peer.screen.card);
  } else {
    if (isFullscreen(peer.screen.card)) exitFullscreen();
    else resetVideoZoom(peer.screen.card);
    closeNativePc(peer);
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
  refresh();
}

// ---------- compartilhar / parar / sair ----------

shareBtn.onclick = () => (isSharing() ? stopShare() : openShareDialog());

// What is shared also brings its sound when the browser allows it: a tab, or
// the whole screen's system audio on Windows. No voice processing (it ruins
// music and game audio), and restrictOwnAudio keeps what this tab plays (the
// friends' streams) out of it, so nobody hears an echo of themselves.
const SHARE_AUDIO = {
  echoCancellation: false,
  noiseSuppression: false,
  autoGainControl: false,
  restrictOwnAudio: true,
  suppressLocalAudioPlayback: false,
};

// By default, Chrome and Edge bring the chosen window or tab to the front as
// soon as sharing starts, which hides the call. A CaptureController asks them
// to stay here instead, so you can see that the share worked. It has to be
// called right after the picker resolves; browsers without it just switch.
async function getDisplay(options) {
  const controller = typeof CaptureController === 'function' ? new CaptureController() : null;
  const stream = await navigator.mediaDevices.getDisplayMedia(controller ? { ...options, controller } : options);
  try {
    controller?.setFocusBehavior?.('no-focus-change');
  } catch {
    // Whole screens can't take focus anyway, and some captures refuse the call.
  }
  return stream;
}

async function captureScreen() {
  if (!wantShareAudio) return getDisplay({ video: captureConstraints(), audio: false, surfaceSwitching: 'include' });
  try {
    // surfaceSwitching: Chrome/Edge offer "share this tab instead" in their own bar.
    return await getDisplay({ video: captureConstraints(), audio: SHARE_AUDIO, systemAudio: 'include', surfaceSwitching: 'include' });
  } catch (err) {
    if (err.name === 'NotAllowedError' || err.name === 'AbortError') throw err; // picker cancelled
    // A browser that rejects audio capture outright: share without sound.
    return getDisplay({ video: captureConstraints(), audio: false });
  }
}

// A fresh capture's tracks become what we share (first share or a switch).
function adoptShareTracks(stream) {
  localTrack = stream.getVideoTracks()[0];
  localAudio = stream.getAudioTracks()[0] ?? null;
  if (localAudio) {
    localAudio.contentHint = 'music'; // Opus in music mode, not voice
    localAudio.onended = () => { // sound stopped but the screen goes on
      localAudio = null;
      peers.forEach((peer) => {
        sendScreenTo(peer);
        send(peer.id, shareInfo());
      });
      refresh();
    };
  }
  // "motion" keeps the frame rate (games); "text" keeps sharpness (code).
  localTrack.contentHint = PRIORITY[quality.priority].hint;
  localTrack.onended = stopShare; // the browser's own "stop sharing" bar
}

const NO_SOUND_TIP = 'Compartilhando sem som. Para incluir o som, escolha "Tela inteira" e marque "Compartilhar áudio do sistema", ou uma aba do Chrome com "Compartilhar áudio da guia".';

async function startShare() {
  let stream;
  try {
    stream = await captureScreen();
  } catch {
    return; // usuário cancelou a escolha
  }
  adoptShareTracks(stream);
  if (wantShareAudio && !localAudio) toast(NO_SOUND_TIP, 9000);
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
  adoptShareTracks(stream);
  await Promise.all([...peers.values()].map(sendScreenTo));
  old.forEach((track) => track.stop());
  setPreview(previewOn);
  broadcastShareInfo(); // the sound may have come or gone
  toast(hadSound && !localAudio ? `Tela trocada. ${NO_SOUND_TIP}` : 'Tela trocada.', hadSound && !localAudio ? 9000 : 2500);
  refresh();
}
$('share-switch').onclick = switchShare;

// Our own preview is one more video to decode and paint, so it starts hidden.
let previewOn = load('preview') === 'on';
localScreen.watchBtn.textContent = 'Mostrar prévia';
localScreen.pipBtn.remove(); // no point floating your own screen
localScreen.soundBtn.remove(); // your own sound is never played back to you
localScreen.volume.remove();
localScreen.unwatchBtn.textContent = 'Esconder prévia';
localScreen.watchBtn.onclick = () => setPreview(true);
// "Trocar tela" in words too, not only the ⇄ in the controls (easy to miss).
// Keep the hidden-preview banner uncluttered (the dock already has #share-quality);
// add a small quality pill to the visible-preview header where there is room.
const localSwitchBtns = [];
for (const [box, cls, withQuality] of [[localScreen.watchBtn, 'btn', false], [localScreen.unwatchBtn, 'btn small', true]]) {
  if (withQuality) {
    const qual = el('button', `${cls} mono`, `${quality.height}p · ${quality.fps}`);
    qual.type = 'button';
    qual.title = 'Mudar resolução, FPS ou prioridade ao vivo';
    qual.onclick = openShareDialog;
    shareQualityLabels.push(qual);
    box.before(qual);
  }
  const again = el('button', cls, 'Trocar tela');
  again.type = 'button';
  again.title = 'Escolher outra janela ou monitor, sem parar de compartilhar';
  again.onclick = switchShare;
  localSwitchBtns.push(again);
  box.before(again);
}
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

function nativeShareOptions() {
  const caps = currentCaps();
  const maxBitrate = qualityBitrate(caps.maxHeight, caps.fps);
  const minBitrate = Math.min(400_000, Math.round(maxBitrate / 3));
  return {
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
    nativeShare.viewers.clear();
    nativeShare.unsupported.clear();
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

async function updateNativeShareQuality() {
  if (!nativeShare.active || !nativeDesktop) return;
  try {
    const info = await nativeDesktop.invoke('native_share_update_quality', { options: nativeShareOptions() });
    if (!nativeShare.active) return;
    if (info?.encoder) nativeShare.encoder = info.encoder;
    if (info?.width) nativeShare.width = info.width;
    if (info?.height) nativeShare.height = info.height;
    broadcastShareInfo();
    refresh();
  } catch (err) {
    console.warn('native quality', err);
    toast(`Não deu para mudar a qualidade na captura nativa (${err}).`, 5000);
  }
}

function stopNativeShare() {
  if (!nativeShare.active) return;
  const viewers = [...nativeShare.viewers];
  nativeShare.active = false;
  nativeShare.sessionId = 0;
  nativeShare.encoder = '';
  nativeShare.width = 0;
  nativeShare.height = 0;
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
  localShareStats = { height: 0, fps: 0, codec: '', mbps: 0 };
  localBytesPrev.clear();
  localTrack.onended = null;
  localTrack.stop();
  localTrack = null;
  if (localAudio) {
    localAudio.onended = null;
    localAudio.stop();
    localAudio = null;
  }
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

