'use strict';

// STUN until the room's welcome arrives; with a TURN key the server adds
// Cloudflare TURN there (only people inside a room get it, #150), which
// relays the video when a network blocks direct connections. Every
// (re)connection brings fresh credentials.
let iceServers = [{ urls: 'stun:stun.l.google.com:19302' }];

function useIceServers(list) {
  if (Array.isArray(list) && list.length) iceServers = list;
}
const roomId = location.pathname.split('/').pop();
const canShare = !!navigator.mediaDevices?.getDisplayMedia;

const shareBtn = $('share');

let ws = null; // set once we join; null means "not in the room yet"
let myId = null;
let myNick = load('nick');
let myPhoto = validPhoto(load('photo'));
let localTrack = null; // our screen's video track while sharing
let localAudio = null; // its sound (tab or system audio), when the browser gave one
// Native GPU screen sharing in the Windows desktop app (desktop/src/native_share.rs).
const nativeShare = {
  supported: false,
  active: false,
  sessionId: 0,
  encoder: '',
  width: 0,
  height: 0,
  audio: false,
  audioMuted: false,
  viewers: new Set(),
  unsupported: new Set(),
};
const isSharing = () => !!localTrack || nativeShare.active;
let roomFull = false;
let serverBusy = false;
// Room owner (#151): who it is (participant id), whether it's locked, and why
// we were turned away (locked / kicked) so the close shows the right notice.
let roomOwner = null;
let roomLocked = false;
let turnedAway = '';

// A random key per room, kept in this browser: whoever opens the room owns
// it, and gets it back on reconnecting. The server only keeps its hash.
function ownerKey() {
  let keys = {};
  try {
    keys = JSON.parse(load('roomKeys') || '{}') || {};
  } catch { /* start over */ }
  if (!/^[0-9a-f]{32}$/.test(keys[roomId] || '')) {
    keys[roomId] = [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, '0')).join('');
    const ids = Object.keys(keys);
    for (const old of ids.slice(0, Math.max(0, ids.length - 50))) delete keys[old]; // keep the last 50 rooms
    save('roomKeys', JSON.stringify(keys));
  }
  return keys[roomId];
}

const iOwnTheRoom = () => myId !== null && roomOwner === myId;

function sendAdmin(command) {
  if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ admin: command }));
}
let maxPeers = 12; // the server sends the real limit in welcome/full
let left = false;
let timer = null;
// id -> { id, nick, pc, transceiver, queue, screen,
//         sharing (they share), iWatch (I watch them), watchesMe (they watch me) }
const peers = new Map();
// Shared SVG icons used across room UI (defined here so hoisted builders like
// buildScreen() never hit TDZ when estado.js creates localScreen at boot).
const ICONS = {
  mic: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/></svg>',
  micOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3M4 4l16 16"/></svg>',
  headphones: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 15v-3a8 8 0 0 1 16 0v3"/><rect x="3" y="14" width="5" height="7" rx="2"/><rect x="16" y="14" width="5" height="7" rx="2"/></svg>',
  headphonesOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 15v-3a8 8 0 0 1 16 0v3"/><rect x="3" y="14" width="5" height="7" rx="2"/><rect x="16" y="14" width="5" height="7" rx="2"/><path d="M3 3l18 18"/></svg>',
  sliders: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 6h9M17 6h3M4 12h3M11 12h9M4 18h11M19 18h1"/><circle cx="15" cy="6" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="17" cy="18" r="2"/></svg>',
  hangup: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 15.5c5-4.7 13-4.7 18 0l-2.3 2.6a1.2 1.2 0 0 1-1.6.2l-2.4-1.6a1.2 1.2 0 0 1-.5-1v-1.6a12 12 0 0 0-4.4 0v1.6a1.2 1.2 0 0 1-.5 1l-2.4 1.6a1.2 1.2 0 0 1-1.6-.2z"/></svg>',
  pencil: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 20h4L19 9l-4-4L4 16z"/><path d="M14 6l4 4"/></svg>',
};
const PLAYER_ICONS = {
  volOn: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12"/></svg>',
  volOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M22 9l-6 6M16 9l6 6"/></svg>',
  expand: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/></svg>',
  compress: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"/></svg>',
  fit: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/></svg>',
  rotate: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 12a8 8 0 1 1-2.34-5.66M20 4v5h-5"/></svg>',
  react: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M8.5 14.5a4.5 4.5 0 0 0 7 0M9 9.5h.01M15 9.5h.01"/></svg>',
};
const localScreen = buildScreen();


// Why the camera or microphone didn't open, in words that say what to do.
// "Permission" was the only message before, even when access was already
// granted and the device was simply busy in another app.
async function mediaErrorMessage(err, kind) {
  console.warn(kind, err);
  const what = kind === 'camera' ? 'a câmera' : 'o microfone';
  const What = kind === 'camera' ? 'A câmera' : 'O microfone';
  switch (err?.name) {
    case 'NotAllowedError':
    case 'SecurityError': {
      let granted = false;
      try {
        granted = (await navigator.permissions.query({ name: kind })).state === 'granted';
      } catch { /* the Permissions API doesn't know this name: assume the site prompt */ }
      return granted
        ? `O sistema está bloqueando ${what}. No Windows: Configurações › Privacidade e segurança › ${kind === 'camera' ? 'Câmera' : 'Microfone'}, e libere o acesso para aplicativos da área de trabalho.`
        : `Não deu para usar ${what}. Libere o acesso no cadeado ao lado do endereço e tente de novo.`;
    }
    case 'NotReadableError':
    case 'AbortError':
      return `${What} está sendo usad${kind === 'camera' ? 'a' : 'o'} por outro app (Discord, OBS, Teams, Zoom…). Feche esse app e tente de novo.`;
    case 'NotFoundError':
    case 'OverconstrainedError':
      return kind === 'camera' ? 'Nenhuma câmera foi encontrada. Confira se ela está conectada.' : 'Nenhum microfone foi encontrado. Confira se ele está conectado.';
    default:
      return `Não deu para usar ${what} (${err?.name || 'erro desconhecido'}). Tente de novo.`;
  }
}

// Another group (its id) or the home ('home') on screen while the call goes
// on (sala-larga.js, #223). null = the call itself.
const BROWSE_HOME = 'home';
let browsing = null;
let browseNow = null; // who is in its rooms (/agora)
let browseDetail = null; // its members
