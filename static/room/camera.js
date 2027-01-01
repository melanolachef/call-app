// ---------- câmera ----------

// Optional webcam, off by default. Light on purpose (whoever shares a game must
// not feel it): captured small, capped in the encoder, and in a mesh it is one
// encode per person *who sees your card*. Each viewer tells us whether our card
// is on their screen (tab visible and card scrolled into view), so a friend who
// is gaming with the browser minimized costs nothing. Like the screen, the
// fourth transceiver of each connection is negotiated once and filled with
// replaceTrack().
const CAM = {
  normal: { height: 360, fps: 15, bitrate: 400_000 },
  light: { height: 240, fps: 12, bitrate: 250_000 }, // while you share your screen
};
const cam = {
  track: null, starting: false, deviceId: load('camId'),
  canFlip: false, // more than one camera to switch between
  mirrored: true, // your own preview reads like a mirror, except the back camera
};
const camBtn = $('cam-btn');
const myCamVideo = buildCamVideo();

ICONS.camera = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="6" width="13" height="12" rx="2"/><path d="M16 10.5l5-3v9l-5-3z"/></svg>';
ICONS.cameraOff = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="6" width="13" height="12" rx="2"/><path d="M16 10.5l5-3v9l-5-3zM3 3l18 18"/></svg>';
ICONS.cameraFlip = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 11a8 8 0 0 1 14-4.5L20 9M20 4v5h-5M20 13a8 8 0 0 1-14 4.5L4 15M4 20v-5h5"/><circle cx="12" cy="12" r="2.5"/></svg>';
ICONS.mirror = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v18M9 7l-6 10h6zM15 7l6 10h-6z"/></svg>';

function buildCamVideo() {
  const video = el('video', 'cam-video');
  video.autoplay = true;
  video.muted = true; // the camera carries no sound (voice has its own track)
  video.playsInline = true;
  return video;
}

function camProfile() {
  return isSharing() ? CAM.light : CAM.normal;
}

function idealCamera() {
  const { height, fps } = CAM.normal;
  return { width: { ideal: Math.round((height * 16) / 9) }, height: { ideal: height }, frameRate: { ideal: fps } };
}

// Small and slow is only a preference: a camera that can't do it still opens.
async function openCamera() {
  const ideal = idealCamera();
  const attempts = [
    ...(cam.deviceId ? [{ ...ideal, deviceId: { exact: cam.deviceId } }] : []),
    ideal, // the saved camera is gone or busy: the default one
    true, // no preferences at all
  ];
  let lastError;
  for (const video of attempts) {
    try {
      const track = (await navigator.mediaDevices.getUserMedia({ video })).getVideoTracks()[0];
      if (video !== attempts[0] && cam.deviceId) {
        cam.deviceId = '';
        save('camId', '');
      }
      return track;
    } catch (err) {
      lastError = err;
      if (err.name === 'NotAllowedError' || err.name === 'SecurityError') break; // retrying won't help
    }
  }
  throw lastError;
}

async function startCamera() {
  if (cam.track || cam.starting) return;
  cam.starting = true;
  refresh();
  try {
    cam.track = await openCamera();
  } catch (err) {
    toast(await mediaErrorMessage(err, 'camera'), 8000);
    return;
  } finally {
    cam.starting = false;
  }
  useCameraTrack(cam.track);
  peers.forEach((peer) => send(peer.id, { camera: true }));
  refresh();
  updateCanFlip();
}

// A camera just opened (turned on, or switched): preview it and send it.
function useCameraTrack(track) {
  cam.track = track;
  // The frame rate is a preference above (some cameras refuse a maximum); cap
  // it here when the camera allows, the encoder caps it anyway.
  track.applyConstraints({ frameRate: { max: CAM.normal.fps } }).catch(() => {});
  track.contentHint = 'motion';
  track.onended = stopCamera; // unplugged, or taken by another app
  cam.mirrored = track.getSettings().facingMode !== 'environment';
  myCamVideo.classList.toggle('mirror', cam.mirrored);
  myCamVideo.srcObject = new MediaStream([track]);
  peers.forEach(sendCameraTo); // goes out only to those who already see our card
}

// --- switching: front/back on phones, the next camera on a computer ---

async function listCameras() {
  try {
    return (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'videoinput');
  } catch {
    return [];
  }
}

// Only while the camera is on: before the permission, browsers hide the list.
async function updateCanFlip() {
  if (!cam.track) return;
  const canFlip = (await listCameras()).length > 1;
  if (canFlip === cam.canFlip) return;
  cam.canFlip = canFlip;
  refresh();
}
navigator.mediaDevices?.addEventListener?.('devicechange', updateCanFlip);

async function flipCamera() {
  if (!cam.track || cam.starting) return;
  const old = cam.track;
  const { deviceId, facingMode } = old.getSettings();
  cam.starting = true;
  refresh();
  let track = null;
  try {
    // Phones have several back lenses: ask for the side, not for a device.
    let next = { facingMode: { exact: facingMode === 'environment' ? 'user' : 'environment' } };
    if (!isTouchDevice()) {
      const cameras = await listCameras();
      const at = cameras.findIndex((d) => d.deviceId === deviceId);
      next = { deviceId: { exact: cameras[(at + 1) % cameras.length]?.deviceId } };
    }
    if (cam.track !== old) return; // turned off meanwhile
    // Phones open one camera at a time: let go of this one first.
    old.onended = null;
    old.stop();
    const open = async (which) => (await navigator.mediaDevices.getUserMedia({ video: { ...idealCamera(), ...which } })).getVideoTracks()[0];
    try {
      track = await open(next);
    } catch (err) {
      console.warn('camera flip', err);
      if (cam.track !== old) return;
      toast('Não deu para abrir a outra câmera.', 4000);
      track = await open({ deviceId: { exact: deviceId } });
    }
    if (cam.track !== old) { // turned off while the other one opened
      track.stop();
      return;
    }
    useCameraTrack(track);
    if (!isTouchDevice()) { // a phone always starts on the front camera
      cam.deviceId = track.getSettings().deviceId || '';
      save('camId', cam.deviceId);
    }
    if (camStage.who === 'me') camStage.mirror = cam.mirrored;
  } catch (err) {
    if (cam.track === old) stopCamera(); // neither opens any more
    toast(await mediaErrorMessage(err, 'camera'), 8000);
  } finally {
    cam.starting = false;
    refresh();
  }
}

function stopCamera() {
  if (!cam.track) return;
  cam.track.onended = null;
  cam.track.stop();
  cam.track = null;
  myCamVideo.srcObject = null;
  peers.forEach((peer) => {
    sendCameraTo(peer);
    send(peer.id, { camera: false });
  });
  refresh();
}

camBtn.onclick = () => (cam.track ? stopCamera() : startCamera());

// --- sending: only to people who see our card ---

function sendCameraTo(peer) {
  const sender = peer.camTransceiver?.sender;
  if (!sender) return;
  const track = cam.track && peer.camWantsMe ? cam.track : null;
  if (sender.track === track) return;
  sender.replaceTrack(track)
    .then(() => track && tuneCamSender(peer))
    .catch((err) => console.warn('camera', err));
}

async function tuneCamSender(peer) {
  const sender = peer.camTransceiver?.sender;
  if (!sender?.track) return;
  const params = sender.getParameters();
  if (!params.encodings?.length) return; // not negotiated yet: retried once connected
  const { height, fps, bitrate } = camProfile();
  const captured = sender.track.getSettings().height || height;
  Object.assign(params.encodings[0], {
    maxBitrate: bitrate,
    maxFramerate: fps,
    scaleResolutionDownBy: Math.max(1, captured / height),
  });
  await sender.setParameters(params).catch((err) => console.warn('camera encoder', err));
}

// Sharing the screen switches the camera to its lightest profile, and back.
function retuneCamera() {
  if (cam.track) peers.forEach(tuneCamSender);
}

// --- receiving: ask for a camera only while its card is on screen ---

const tileVisible = new Map(); // peer id -> card at least partly on screen
const tileObserver = new IntersectionObserver((entries) => {
  for (const entry of entries) tileVisible.set(Number(entry.target.dataset.pid), entry.isIntersecting);
  updateCamWants();
});

function attachCamera(peer, camTransceiver) {
  if (peer.camTransceiver === camTransceiver) return; // ICE restarts re-run the answer path
  peer.camTransceiver = camTransceiver;
  const track = camTransceiver.receiver.track;
  peer.camVideo.srcObject = new MediaStream([track]);
  // The receiver track is "muted" while no frames arrive: show the avatar then.
  track.onmute = refresh;
  track.onunmute = refresh;
  sendCameraTo(peer);
}

const MOBILE_CAM_HOLD_MS = 2500;
let mobileCamTimer = null;

// On phones, only show/request cameras of whoever is speaking or sharing screen
// (never a full grid of every camera), or the one opened in fullscreen.
function mobileShowPeerCam(peer) {
  if (camStage.who === peer.id) return true;
  if (typeof mobile === 'undefined' || !mobile.matches) return true;
  if (peer.sharing || peer.speaking) return true;
  return !!peer.lastLoud && (Date.now() - peer.lastLoud < MOBILE_CAM_HOLD_MS);
}

function updateCamWants() {
  let soonest = 0;
  peers.forEach((peer) => {
    const show = mobileShowPeerCam(peer);
    if (typeof mobile !== 'undefined' && mobile.matches && peer.camOn && !peer.speaking && !peer.sharing && show && peer.lastLoud) {
      const left = MOBILE_CAM_HOLD_MS - (Date.now() - peer.lastLoud);
      if (left > 0 && (!soonest || left < soonest)) soonest = left;
    }
    const want = peer.camOn && !document.hidden && (tileVisible.get(peer.id) !== false || camStage.who === peer.id) && show;
    if (want === peer.iWantCam) return;
    peer.iWantCam = want;
    send(peer.id, { camWatch: want });
  });
  clearTimeout(mobileCamTimer);
  if (soonest) {
    mobileCamTimer = setTimeout(() => {
      updateCamWants();
      refresh();
    }, soonest + 60);
  }
}
document.addEventListener('visibilitychange', updateCamWants);

// Whether a card shows its camera instead of the avatar.
function camLive(peer) {
  return peer.camOn && peer.iWantCam && mobileShowPeerCam(peer) && !!peer.camTransceiver && !peer.camTransceiver.receiver.track.muted;
}

// Called by refresh() after rebuilding the participant cards.
function observeTiles() {
  tileObserver.disconnect();
  document.querySelectorAll('#tiles .tile[data-pid]').forEach((tile) => tileObserver.observe(tile));
}

function renderCameraUi() {
  camBtn.disabled = cam.starting || myId === null || !navigator.mediaDevices?.getUserMedia;
  camBtn.innerHTML = cam.track ? ICONS.camera : ICONS.cameraOff;
  camBtn.classList.toggle('on', !!cam.track);
  const label = cam.track ? 'Desligar câmera' : 'Ligar câmera';
  camBtn.title = label;
  camBtn.setAttribute('aria-label', label);
}
