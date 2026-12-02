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
