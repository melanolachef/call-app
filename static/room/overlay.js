// ---------- overlay no jogo (app para Windows) ----------

// Optional (Configurações › App para Windows): a small list over the game
// with who is in the voice, the ones talking lit up, like Discord's overlay.
// The app draws it in its own transparent window that lets clicks through
// (desktop/src/overlay.rs); this page sends the state only when it changes.
const overlayApp = window.__TAURI__?.core ?? null;
const overlaySent = { show: null, people: null, speaking: null, unsupported: false };

function overlaySettings() {
  return { on: load('overlay') === 'on', corner: load('overlayCorner') || 'tl' };
}

function overlaySend(message) {
  overlayApp.invoke('overlay_update', { message }).catch(() => {
    overlaySent.unsupported = true; // an app from before 0.5.0
  });
}

function syncOverlay() {
  if (!overlayApp || overlaySent.unsupported) return;
  const { on, corner } = overlaySettings();
  const shown = on && voice.joined;
  const showKey = `${shown}|${corner}`;
  if (showKey !== overlaySent.show) {
    overlaySent.show = showKey;
    overlaySent.people = null;
    overlaySent.speaking = null;
    overlaySend({ kind: 'show', on: shown, corner });
  }
  if (!shown) return;
  const people = [{ id: myId, name: myNick || 'Você', photo: myPhoto || '', muted: voice.muted || voice.deafened }];
  for (const peer of [...peers.values()].sort((a, b) => a.id - b.id)) {
    if (peer.voiceIn) people.push({ id: peer.id, name: displayName(peer), photo: peer.photo || '', muted: !!peer.voiceMuted });
  }
  // Photos are big: compare by length, send them only when someone changes.
  const peopleKey = JSON.stringify(people.map((p) => [p.id, p.name, p.muted, p.photo.length]));
  if (peopleKey !== overlaySent.people) {
    overlaySent.people = peopleKey;
    overlaySend({ kind: 'people', people });
  }
  const talking = people
    .filter((p) => (p.id === myId ? voice.speaking && micOpen() : !!peers.get(p.id)?.speaking && !voice.deafened))
    .map((p) => p.id);
  const speakingKey = talking.join(',');
  if (speakingKey !== overlaySent.speaking) {
    overlaySent.speaking = speakingKey;
    overlaySend({ kind: 'speaking', ids: talking });
  }
}

// The settings page changes it (configuracoes.js).
window.addEventListener('overlay-changed', syncOverlay);
