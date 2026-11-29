// ---------- apertar para falar ----------

// Optional, in the voice settings. While it is on, the mic only sends while the
// key (or the mic button) is held; the track just flips enabled, so nothing renegotiates.
const PTT_TAIL_MS = 180; // keeps sending a moment after release so word endings are not clipped
const MODIFIER_KEY = /^(Control|Shift|Alt|Meta)(Left|Right)$/;
let pttTail = null;
let pttCapturing = false;

function pttKeyName(code = voice.pttKey) {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit\d$/.test(code)) return code.slice(5);
  if (code === 'Space') return 'Espaço';
  return code.replace(/(Left|Right)$/, ' $1').replace('Left', 'esq.').replace('Right', 'dir.');
}

function isTyping(target) {
  return target instanceof HTMLElement && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName));
}

function pttChanged() {
  applyTrackEnabled();
  for (const id of ['mic', 'me-mic', 'rail-mic']) $(id).classList.toggle('talking', voice.pttHeld);
  updateSpeaking();
}

function pttDown() {
  if (!voice.joined || !voice.ptt || voice.muted || voice.deafened) return;
  clearTimeout(pttTail);
  if (voice.pttHeld) return;
  voice.pttHeld = true;
  pttChanged();
}

function pttUp(immediately = false) {
  clearTimeout(pttTail);
  const release = () => {
    if (!voice.pttHeld) return;
    voice.pttHeld = false;
    pttChanged();
  };
  if (immediately) release(); else pttTail = setTimeout(release, PTT_TAIL_MS);
}

document.addEventListener('keydown', (e) => {
  if (pttCapturing) return; // the settings are choosing a new key
  if (e.code !== voice.pttKey || !voice.joined || !voice.ptt) return;
  if (isTyping(e.target) || $('voice-settings').open) return;
  if (!MODIFIER_KEY.test(e.code) && (e.ctrlKey || e.altKey || e.metaKey)) return; // Ctrl+V and friends
  e.preventDefault(); // Space must not scroll or click a focused button
  if (!e.repeat) pttDown();
});
document.addEventListener('keyup', (e) => {
  if (e.code === voice.pttKey && voice.pttHeld) pttUp();
});
// Never leave the mic open if the key release happens while we cannot see it.
window.addEventListener('blur', () => pttUp(true));
document.addEventListener('visibilitychange', () => { if (document.hidden) pttUp(true); });

// The mic buttons work as "hold to talk" too (phones have no keyboard).
for (const id of ['mic', 'me-mic', 'rail-mic']) {
  const button = $(id);
  button.addEventListener('pointerdown', () => pttDown());
  for (const type of ['pointerup', 'pointerleave', 'pointercancel']) button.addEventListener(type, () => pttUp());
}

// ---------- push-to-talk nas configurações ----------

function renderPttSettings() {
  $('vs-ptt').checked = voice.ptt;
  $('vs-ptt-row').hidden = !voice.ptt;
  $('vs-ptt-key').textContent = pttCapturing ? 'Aperte uma tecla…' : pttKeyName();
}

$('vs-ptt').onchange = () => {
  voice.ptt = $('vs-ptt').checked;
  save('ptt', voice.ptt ? 'on' : '');
  voice.pttHeld = false;
  pttChanged();
  renderPttSettings();
  refresh();
};

$('vs-ptt-key').onclick = () => {
  pttCapturing = true;
  renderPttSettings();
};
// Capture phase, so it also wins over the dialog's own Esc handling.
document.addEventListener('keydown', (e) => {
  if (!pttCapturing) return;
  e.preventDefault();
  e.stopPropagation();
  if (e.code !== 'Escape') {
    voice.pttKey = e.code;
    save('pttKey', e.code);
  }
  pttCapturing = false;
  renderPttSettings();
  refresh();
}, true);

// ---------- app para Windows ----------

// Inside the CPX Call app (desktop/), the page tells the app which keys to
// watch, and the app reports them even while a game has the focus: push-to-talk
// and the mute/deafen shortcuts (atalhos.js) then work without switching to the call.
const desktopApp = window.__TAURI__?.core ?? null;
let desktopPttKey = null;
let desktopShortcuts = null; // "mute|deafen" last sent; false = the app is too old to change them
let desktopSounds = null; // sound shortcuts last sent, joined; false = an app from before 0.5.0
let desktopSoundIds = []; // the sounds in the order the app knows them

function syncDesktopKeys() {
  if (!desktopApp) return;
  syncDesktopSounds();
  const code = voice.joined && voice.ptt ? voice.pttKey : '';
  if (code !== desktopPttKey) {
    desktopPttKey = code;
    desktopApp.invoke('set_ptt_key', { code }).catch((err) => console.warn('app', err));
  }
  const shortcuts = `${voice.keys.mute}|${voice.keys.deafen}`;
  if (desktopShortcuts === false || shortcuts === desktopShortcuts) return;
  desktopShortcuts = shortcuts;
  // Apps before 0.4.0 don't have set_shortcuts and keep Ctrl+Shift+M/D.
  desktopApp.invoke('set_shortcuts', { mute: voice.keys.mute, deafen: voice.keys.deafen })
    .catch(() => { desktopShortcuts = false; });
}

// The soundpad's shortcuts, only while in the voice (sounds need it).
function syncDesktopSounds() {
  if (!desktopApp || desktopSounds === false) return;
  const list = voice.joined ? soundpad.list : [];
  const shortcuts = list.map((s) => s.key || '');
  const joined = `${list.map((s) => s.id).join(',')}|${shortcuts.join(',')}`;
  if (joined === desktopSounds) return;
  desktopSounds = joined;
  desktopSoundIds = list.map((s) => s.id);
  desktopApp.invoke('set_sound_shortcuts', { shortcuts }).catch(() => { desktopSounds = false; });
}

if (desktopApp) {
  window.cpxDesktop = Object.assign(window.cpxDesktop || {}, {
    // Hidden windows run timers late: release at once instead of after the tail.
    ptt: (down) => (down ? pttDown() : pttUp(document.hidden)),
    toggleMute: () => { if (voice.joined) toggleMic(); },
    toggleDeafen: () => { if (voice.joined) setDeafened(!voice.deafened); },
    playSound: (n) => {
      const sound = soundpad.list.find((s) => s.id === desktopSoundIds[n]);
      if (sound && voice.joined) toggleSound(sound);
    },
  });
  $('ptt-note').textContent = 'No app, funciona mesmo com o jogo em primeiro plano.';
}
