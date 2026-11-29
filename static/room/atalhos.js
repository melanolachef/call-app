// ---------- atalhos de voz ----------

// Mute and deafen shortcuts, chosen by each person (settings → Voz). A combo is
// written "Ctrl+Shift+KeyM": modifiers in this order, then a KeyboardEvent.code;
// "off" turns it off. The Windows app gets the same strings (set_shortcuts in
// desktop/src/keys.rs) so they also work with a game in front.
const SHORTCUT_DEFAULTS = { mute: 'Ctrl+Shift+KeyM', deafen: 'Ctrl+Shift+KeyD' };
const SHORTCUT_STORAGE = { mute: 'keyMute', deafen: 'keyDeafen' };
const SHORTCUT_LABELS = { mute: 'Microfone (mutar e desmutar)', deafen: 'Fone (silenciar todo mundo)' };
const SHORTCUT_MODS = ['Ctrl', 'Shift', 'Alt'];
let shortcutCapturing = null; // 'mute' | 'deafen' while the settings wait for keys
let shortcutWarning = '';

function loadShortcut(which) {
  const saved = load(SHORTCUT_STORAGE[which]);
  return saved === 'off' ? '' : saved || SHORTCUT_DEFAULTS[which];
}
voice.keys = { mute: loadShortcut('mute'), deafen: loadShortcut('deafen') };

function setShortcut(which, combo) {
  voice.keys[which] = combo;
  save(SHORTCUT_STORAGE[which], combo === SHORTCUT_DEFAULTS[which] ? '' : combo || 'off');
}

function comboOf(e) {
  const mods = SHORTCUT_MODS.filter((mod) => e[`${mod.toLowerCase()}Key`]);
  return [...mods, e.code].join('+');
}

// "Ctrl+Shift+KeyM" → "Ctrl+Shift+M"; '' → "Desligado".
function shortcutName(combo) {
  if (!combo) return 'Desligado';
  const parts = combo.split('+');
  const code = parts.pop();
  return [...parts, pttKeyName(code)].join('+');
}

// For the buttons' tooltips: " (Ctrl+Shift+M)" or nothing when off.
function shortcutHint(which) {
  return voice.keys[which] ? ` (${shortcutName(voice.keys[which])})` : '';
}

// Who already uses `combo`: another voice shortcut, push-to-talk or a sound
// (soundpad.js). `which` / `soundId` are the one being changed.
function shortcutConflict(which, combo, soundId = null) {
  for (const other of Object.keys(SHORTCUT_DEFAULTS)) {
    if (other !== which && voice.keys[other] === combo) return SHORTCUT_LABELS[other];
  }
  if (voice.ptt && combo === voice.pttKey) return 'Apertar para falar';
  const sound = soundpad.list.find((s) => s.key === combo && s.id !== soundId);
  return sound ? `som ${sound.name}` : '';
}

const SHORTCUT_ACTIONS = { mute: () => toggleMic(), deafen: () => setDeafened(!voice.deafened) };

// Plays a sound, or stops it when it is the one playing (like its button).
function toggleSound(sound) {
  if (soundpad.playing?.id === sound.id) stopSound();
  else playSound(sound);
}

document.addEventListener('keydown', (e) => {
  if (shortcutCapturing || pttCapturing || soundKeyCapturing || !voice.joined || e.metaKey || e.repeat) return;
  const combo = comboOf(e);
  const which = Object.keys(SHORTCUT_ACTIONS).find((key) => voice.keys[key] === combo);
  const sound = which ? null : soundpad.list.find((s) => s.key === combo);
  if (!which && !sound) return;
  // A key without Ctrl/Alt (F9, a numpad key…) must still type in the chat.
  if (!e.ctrlKey && !e.altKey && isTyping(e.target)) return;
  if (soundEditor.open) return; // editing a sound: keys are for the editor
  e.preventDefault(); // Ctrl+Shift+D would bookmark every tab
  if (which) SHORTCUT_ACTIONS[which]();
  else toggleSound(sound);
});

// ---------- atalhos nas configurações ----------

// Capture phase, like the push-to-talk key: it wins over the dialog's Esc.
document.addEventListener('keydown', (e) => {
  if (!shortcutCapturing) return;
  e.preventDefault();
  e.stopPropagation();
  if (MODIFIER_KEY.test(e.code)) return; // wait for the key that goes with them
  const which = shortcutCapturing;
  shortcutCapturing = null;
  shortcutWarning = '';
  if (e.code !== 'Escape') {
    const combo = comboOf(e);
    const taken = shortcutConflict(which, combo);
    if (taken) shortcutWarning = `${shortcutName(combo)} já é o atalho de "${taken}".`;
    else setShortcut(which, combo);
  }
  renderShortcutRows();
  refresh();
}, true);

// The settings page may close while waiting for keys: stop waiting.
function stopShortcutCapture() {
  shortcutCapturing = null;
  shortcutWarning = '';
}

let shortcutList = null;

function renderShortcutRows() {
  if (!shortcutList) return;
  shortcutList.querySelectorAll('.shortcut-row, .shortcut-warning').forEach((node) => node.remove());
  const anchor = shortcutList.querySelector('h3');
  const rows = [];
  for (const which of Object.keys(SHORTCUT_DEFAULTS)) {
    const row = el('div', 'shortcut-row');
    const keys = el('button', 'btn small shortcut-key',
      shortcutCapturing === which ? 'Aperte as teclas…' : shortcutName(voice.keys[which]));
    keys.type = 'button';
    keys.title = 'Escolher outras teclas (Esc cancela)';
    keys.onclick = () => {
      shortcutCapturing = which;
      shortcutWarning = '';
      renderShortcutRows();
    };
    const actions = el('span', 'shortcut-actions');
    actions.append(keys);
    if (voice.keys[which] !== SHORTCUT_DEFAULTS[which]) {
      const reset = el('button', 'btn small ghost', 'Padrão');
      reset.type = 'button';
      reset.title = `Voltar para ${shortcutName(SHORTCUT_DEFAULTS[which])}`;
      reset.onclick = () => {
        const taken = shortcutConflict(which, SHORTCUT_DEFAULTS[which]);
        shortcutWarning = taken ? `${shortcutName(SHORTCUT_DEFAULTS[which])} já é o atalho de "${taken}".` : '';
        if (!taken) setShortcut(which, SHORTCUT_DEFAULTS[which]);
        renderShortcutRows();
        refresh();
      };
      actions.append(reset);
    }
    if (voice.keys[which]) {
      const off = el('button', 'btn small ghost', 'Desligar');
      off.type = 'button';
      off.onclick = () => {
        shortcutWarning = '';
        setShortcut(which, '');
        renderShortcutRows();
        refresh();
      };
      actions.append(off);
    }
    row.append(el('span', null, SHORTCUT_LABELS[which]), actions);
    rows.push(row);
  }
  if (voice.ptt) {
    const row = el('div', 'shortcut-row');
    row.append(el('span', null, 'Falar (apertar para falar)'), el('kbd', null, pttKeyName()));
    rows.push(row);
  }
  if (shortcutWarning) rows.push(el('p', 'shortcut-warning', shortcutWarning));
  anchor.after(...rows);
}

// The voice shortcuts in the settings page (ajustes.js).
function voiceShortcutsList() {
  stopShortcutCapture();
  shortcutList = el('div', 'settings-shortcuts');
  shortcutList.append(el('h3', null, 'Atalhos'));
  shortcutList.append(el('p', 'muted', window.__TAURI__
    ? 'No app, funcionam mesmo com o jogo em primeiro plano.'
    : 'Funcionam com esta aba em foco. No app para Windows, também com o jogo em primeiro plano.'));
  renderShortcutRows();
  return shortcutList;
}
