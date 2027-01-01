// ---------- câmera em tela cheia ----------

// One camera over everything. Unlike a shared screen, the card in #tiles is
// rebuilt on every refresh, so this is a separate element with its own <video>
// on the same stream: nothing is decoded or sent twice. Turning and mirroring
// here are CSS only and change nothing for the other people.
const CAM_UI_MS = 3500;
const camStage = { who: null, turn: 0, mirror: false, fill: false, ...buildCamStage() };

function camTool(icon, label, onclick) {
  const btn = el('button', 'cam-tool');
  btn.type = 'button';
  btn.innerHTML = icon; // fixed markup
  btn.title = label;
  btn.setAttribute('aria-label', label);
  btn.onclick = (e) => {
    e.stopPropagation(); // the card behind opens the profile
    onclick();
  };
  return btn;
}

function buildCamStage() {
  const root = el('div', 'cam-stage');
  root.hidden = true;
  root.setAttribute('role', 'dialog');
  const video = buildCamVideo();
  video.className = '';
  const waiting = el('p', 'cam-stage-wait', 'Esperando a imagem…');
  const name = el('strong', 'ellipsis');
  const press = (change) => () => {
    change();
    paintCamStage();
    flashCamUi();
  };
  const flipBtn = camTool(ICONS.cameraFlip, 'Virar câmera', () => {
    flipCamera();
    flashCamUi();
  });
  const mirrorBtn = camTool(ICONS.mirror, 'Espelhar (só para você)', press(() => (camStage.mirror = !camStage.mirror)));
  const turnBtn = camTool(PLAYER_ICONS.rotate, 'Girar (só para você)', press(() => (camStage.turn = (camStage.turn + 90) % 360)));
  const fillBtn = camTool(PLAYER_ICONS.fit, 'Preencher a tela', press(() => (camStage.fill = !camStage.fill)));
  const closeBtn = camTool(PLAYER_ICONS.compress, 'Sair da tela cheia', closeCamStage);
  const bar = el('div', 'cam-stage-bar');
  bar.append(name, flipBtn, mirrorBtn, turnBtn, fillBtn, closeBtn);
  root.append(video, waiting, bar);
  document.body.append(root);

  // Mouse: moving shows the buttons. Touch: a tap shows or hides them.
  root.addEventListener('pointermove', (e) => { if (e.pointerType === 'mouse') flashCamUi(); });
  root.addEventListener('click', () => {
    if (isTouchDevice() && root.classList.contains('show-ui')) root.classList.remove('show-ui');
    else flashCamUi();
  });
  root.addEventListener('focusin', () => flashCamUi());
  video.ondblclick = () => { if (!isTouchDevice()) closeCamStage(); };
  return { root, video, waiting, name, flipBtn, mirrorBtn, turnBtn, fillBtn, closeBtn };
}

function flashCamUi() {
  const { root } = camStage;
  root.classList.add('show-ui');
  clearTimeout(root.uiTimer);
  root.uiTimer = setTimeout(() => root.classList.remove('show-ui'), CAM_UI_MS);
}

// `who` is a peer id, or 'me'.
function openCamStage(who) {
  Object.assign(camStage, { who, turn: 0, fill: false, mirror: who === 'me' && cam.mirrored });
  camStage.root.hidden = false;
  syncCamStage();
  updateCamWants(); // on phones a silent person's camera is only asked for here
  flashCamUi();
  camStage.closeBtn.focus({ preventScroll: true });
  // Without the Fullscreen API (iPhone) the element simply covers the page.
  if (document.fullscreenEnabled && camStage.root.requestFullscreen) {
    camStage.root.requestFullscreen({ navigationUI: 'hide' }).then(
      () => { if (camStage.who === null) document.exitFullscreen().catch(() => {}); }, // closed meanwhile
      () => {},
    );
  }
}

function closeCamStage() {
  if (camStage.who === null) return;
  camStage.who = null;
  camStage.root.hidden = true;
  camStage.video.srcObject = null;
  if (document.fullscreenElement === camStage.root) document.exitFullscreen().catch(() => {});
  updateCamWants();
}

// Called by refresh(): follows the camera on screen, closes when it ends.
function syncCamStage() {
  const { who, video } = camStage;
  if (who === null) return;
  const mine = who === 'me';
  const peer = mine ? null : peers.get(who);
  if (mine ? !cam.track : !peer?.camOn) {
    closeCamStage();
    return;
  }
  const stream = (mine ? myCamVideo : peer.camVideo).srcObject;
  if (video.srcObject !== stream) video.srcObject = stream;
  if (video.paused) video.play().catch(() => {});
  camStage.waiting.hidden = mine || camLive(peer);
  camStage.name.textContent = mine ? 'Sua câmera' : displayName(peer);
  camStage.root.setAttribute('aria-label', mine ? 'Sua câmera em tela cheia' : `Câmera de ${displayName(peer)} em tela cheia`);
  camStage.flipBtn.hidden = !mine || !cam.canFlip;
  camStage.flipBtn.disabled = cam.starting;
  paintCamStage();
}

function paintCamStage() {
  const { root, video, turn, mirror, fill } = camStage;
  root.classList.toggle('sideways', turn % 180 !== 0);
  root.classList.toggle('fill', fill);
  // Mirror last on the list = applied first, so it is always left-right of the
  // picture itself, whatever the turn.
  video.style.transform = `translate(-50%, -50%) rotate(${turn}deg) scaleX(${mirror ? -1 : 1})`;
  camStage.mirrorBtn.setAttribute('aria-pressed', String(mirror));
  camStage.fillBtn.setAttribute('aria-pressed', String(fill));
}

// Buttons over the card of someone with the camera on (personTile).
function camTileTools(person) {
  const tools = el('div', 'cam-tools');
  if (person.self && cam.canFlip) {
    const flip = camTool(ICONS.cameraFlip, 'Virar câmera', flipCamera);
    flip.disabled = cam.starting;
    tools.append(flip);
  }
  const who = person.self ? 'me' : person.id;
  tools.append(camTool(PLAYER_ICONS.expand, person.self ? 'Ver sua câmera em tela cheia' : `Ver câmera de ${person.name} em tela cheia`, () => openCamStage(who)));
  // Enter/Space on a button must not reach the card, which would cancel it.
  tools.onkeydown = (e) => e.stopPropagation();
  return tools;
}

document.addEventListener('fullscreenchange', () => {
  // Esc, F11 or Android's back left the browser's fullscreen.
  if (camStage.who !== null && !document.fullscreenElement) closeCamStage();
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') closeCamStage();
});
