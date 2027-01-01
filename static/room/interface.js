// ---------- interface ----------

// "00:42:10": how long you have been in the call (top bar).
function clock(since) {
  const seconds = Math.max(0, Math.floor((Date.now() - since) / 1000));
  return [seconds / 3600, (seconds % 3600) / 60, seconds % 60].map((n) => String(Math.floor(n)).padStart(2, '0')).join(':');
}

// (PLAYER_ICONS lives in estado.js so buildScreen() can use it during boot.)

// Pinch-to-zoom, pan and single/double tap gestures on mobile video (like YouTube/Twitch).
function attachVideoTouchGestures(card, frame, video) {
  video._zoom = { scale: 1, tx: 0, ty: 0 };
  let mode = null; // 'pinch' | 'pan'
  let startDist = 0;
  let startScale = 1;
  let startX = 0;
  let startY = 0;
  let startTx = 0;
  let startTy = 0;
  let moved = false;
  let lastTapAt = 0;
  let tapTimer = null;

  const applyTransform = () => {
    const z = video._zoom;
    const w = frame.clientWidth || 1;
    const h = frame.clientHeight || 1;
    const maxX = Math.max(0, (w * (z.scale - 1)) / 2);
    const maxY = Math.max(0, (h * (z.scale - 1)) / 2);
    z.tx = Math.max(-maxX, Math.min(maxX, z.tx));
    z.ty = Math.max(-maxY, Math.min(maxY, z.ty));
    if (z.scale <= 1.02) {
      z.scale = 1;
      z.tx = 0;
      z.ty = 0;
      video.style.transform = '';
      card.classList.remove('zoomed');
    } else {
      video.style.transform = `translate3d(${z.tx}px, ${z.ty}px, 0) scale(${z.scale})`;
      card.classList.add('zoomed');
    }
  };

  frame.addEventListener('touchstart', (e) => {
    if (e.target.closest('button, input') || !card.classList.contains('watching')) return;
    moved = false;
    if (e.touches.length === 2 && isFullscreen(card)) {
      mode = 'pinch';
      const dx = e.touches[0].clientX - e.touches[1].clientX;
      const dy = e.touches[0].clientY - e.touches[1].clientY;
      startDist = Math.hypot(dx, dy) || 1;
      startScale = video._zoom.scale;
    } else if (e.touches.length === 1 && isFullscreen(card) && video._zoom.scale > 1.02) {
      mode = 'pan';
      startX = e.touches[0].clientX;
      startY = e.touches[0].clientY;
      startTx = video._zoom.tx;
      startTy = video._zoom.ty;
    } else {
      mode = null;
    }
  }, { passive: true });

  frame.addEventListener('touchmove', (e) => {
    if (!mode || !isFullscreen(card)) return;
    if (mode === 'pinch' && e.touches.length === 2) {
      e.preventDefault();
      moved = true;
      const dx = e.touches[0].clientX - e.touches[1].clientX;
      const dy = e.touches[0].clientY - e.touches[1].clientY;
      const dist = Math.hypot(dx, dy) || startDist;
      video._zoom.scale = Math.max(1, Math.min(3.5, startScale * (dist / startDist)));
      applyTransform();
    } else if (mode === 'pan' && e.touches.length === 1) {
      e.preventDefault();
      const rawDx = e.touches[0].clientX - startX;
      const rawDy = e.touches[0].clientY - startY;
      if (Math.abs(rawDx) > 4 || Math.abs(rawDy) > 4) moved = true;
      // Map screen drag deltas into local coordinates when CSS-rotated 90deg clockwise.
      const rotated = card.classList.contains('rotated');
      const dx = rotated ? rawDy : rawDx;
      const dy = rotated ? -rawDx : rawDy;
      video._zoom.tx = startTx + dx;
      video._zoom.ty = startTy + dy;
      applyTransform();
    }
  }, { passive: false });

  frame.addEventListener('touchend', (e) => {
    if (e.touches.length > 0) return;
    const wasGesture = moved || mode === 'pinch';
    mode = null;
    if (wasGesture || e.target.closest('button, input') || !card.classList.contains('watching')) return;
    const now = Date.now();
    if (now - lastTapAt < 280) {
      clearTimeout(tapTimer);
      lastTapAt = 0;
      if (isFullscreen(card)) {
        if (video._zoom.scale > 1.02 || card.classList.contains('fill-mode')) {
          resetVideoZoom(card);
        } else {
          card.classList.add('fill-mode');
        }
        flashScreenUi(card);
      } else {
        toggleFullscreen(card);
      }
      return;
    }
    lastTapAt = now;
    tapTimer = setTimeout(() => {
      toggleScreenUi(card);
    }, 220);
  }, { passive: true });
}

// A shared screen: a header (who, quality, buttons) over the picture, plus a
// YouTube/Twitch-style bottom control bar on touch screens. Not watched yet,
// the card shrinks to a row with "Assistir" (see room.html).
function buildScreen() {
  const card = el('div', 'screen');
  card.hidden = true;
  const frame = el('div', 'frame');
  const video = el('video');
  video.autoplay = true;
  video.muted = true;
  video.playsInline = true;
  video.title = 'Duplo clique para tela cheia';
  video.ondblclick = () => { if (!isTouchDevice()) toggleFullscreen(card); };
  card.addEventListener('click', (e) => {
    if (isTouchDevice() || e.target.closest('button, input')) return;
    if (isPhonePlayer() && card.classList.contains('watching')) toggleScreenUi(card);
    else flashScreenUi(card);
  });
  attachVideoTouchGestures(card, frame, video);
  const waiting = el('div', 'waiting');
  const waitingBox = el('div', 'waiting-text');
  const waitingText = el('span', 'waiting-title');
  const waitingHint = el('span', 'waiting-hint');
  waitingBox.append(waitingText, waitingHint);
  const watchBtn = el('button', 'btn primary', 'Assistir');
  waiting.append(waitingBox, watchBtn);
  const failed = el('div', 'waiting failed');
  failed.hidden = true;
  const failedText = el('strong');
  const retryBtn = el('button', 'btn primary', 'Tentar de novo');
  failed.append(
    failedText,
    el('span', null, 'Costuma acontecer com VPN ligada, 4G ou rede de empresa. Desligar a VPN costuma resolver.'),
    retryBtn,
  );
  frame.append(video, waiting, failed);
  const head = el('div', 'screen-head');
  const pill = el('span', 'screen-label');
  const hint = el('span', 'screen-info');
  const soundBtn = el('button', 'btn small sound-btn');
  const volume = el('input', 'volume');
  volume.type = 'range';
  volume.min = '0';
  volume.max = '1';
  volume.step = '0.05';
  const fullBtn = el('button', 'btn small full-btn');
  fullBtn.onclick = () => toggleFullscreen(card);
  // Picture-in-Picture: a small always-on-top window, to watch while playing.
  const pipBtn = el('button', 'btn small pip-btn', 'Flutuante');
  pipBtn.title = 'Janela flutuante: fica por cima do jogo';
  pipBtn.onclick = () => togglePip(video);
  video.addEventListener('enterpictureinpicture', () => (pipBtn.textContent = 'Fechar janela'));
  video.addEventListener('leavepictureinpicture', () => (pipBtn.textContent = 'Flutuante'));
  const unwatchBtn = el('button', 'btn small unwatch-btn');
  unwatchBtn.append(el('span', 'long', 'Parar de assistir'), el('span', 'short', 'Parar'));
  const viewers = el('span', 'screen-viewers');
  const actions = el('div', 'screen-actions');
  actions.append(soundBtn, volume, pipBtn, fullBtn, unwatchBtn);
  head.append(pill, hint, viewers, actions);

  // Mobile player bottom bar (YouTube / Twitch style, hidden on desktop CSS)
  const foot = el('div', 'screen-foot');
  const sfLeft = el('div', 'sf-group');
  const sfRight = el('div', 'sf-group');
  const mSoundBtn = el('button', 'sf-btn sf-sound');
  mSoundBtn.type = 'button';
  mSoundBtn.innerHTML = PLAYER_ICONS.volOn;
  mSoundBtn.onclick = (e) => {
    e.stopPropagation();
    setSoundMuted(!soundMuted);
    flashScreenUi(card);
  };
  const mMicBtn = el('button', 'sf-btn sf-fs-only sf-mic');
  mMicBtn.type = 'button';
  mMicBtn.innerHTML = ICONS.mic;
  mMicBtn.onclick = (e) => {
    e.stopPropagation();
    if (!voice.joined) joinVoice();
    else micClick();
    flashScreenUi(card);
  };
  const mDeafBtn = el('button', 'sf-btn sf-fs-only sf-deaf');
  mDeafBtn.type = 'button';
  mDeafBtn.innerHTML = ICONS.headphones;
  mDeafBtn.onclick = (e) => {
    e.stopPropagation();
    if (voice.joined) setDeafened(!voice.deafened);
    flashScreenUi(card);
  };
  const mReactBtn = el('button', 'sf-btn sf-fs-only sf-react react-anchor');
  mReactBtn.type = 'button';
  mReactBtn.setAttribute('aria-label', 'Reagir');
  mReactBtn.innerHTML = PLAYER_ICONS.react;
  mReactBtn.onclick = (e) => {
    e.stopPropagation();
    flashScreenUi(card);
    setReactPicker(reactPop.hidden, mReactBtn);
  };
  const mQuality = el('span', 'sf-quality mono');
  const mFitBtn = el('button', 'sf-btn sf-fs-only sf-fit');
  mFitBtn.type = 'button';
  mFitBtn.setAttribute('aria-label', 'Preencher ou ajustar vídeo');
  mFitBtn.innerHTML = PLAYER_ICONS.fit;
  mFitBtn.onclick = (e) => {
    e.stopPropagation();
    if (video._zoom?.scale > 1.02 || card.classList.contains('fill-mode')) {
      resetVideoZoom(card);
    } else {
      card.classList.add('fill-mode');
    }
    flashScreenUi(card);
  };
  const mRotateBtn = el('button', 'sf-btn sf-fs-only sf-rotate');
  mRotateBtn.type = 'button';
  mRotateBtn.setAttribute('aria-label', 'Girar tela');
  mRotateBtn.innerHTML = PLAYER_ICONS.rotate;
  mRotateBtn.onclick = (e) => {
    e.stopPropagation();
    toggleRotateFullscreen(card);
  };
  const mFullBtn = el('button', 'sf-btn sf-full');
  mFullBtn.type = 'button';
  mFullBtn.setAttribute('aria-label', 'Tela cheia');
  mFullBtn.innerHTML = PLAYER_ICONS.expand;
  mFullBtn.onclick = (e) => {
    e.stopPropagation();
    toggleFullscreen(card);
  };
  sfLeft.append(mSoundBtn, mMicBtn, mDeafBtn, mReactBtn, mQuality);
  sfRight.append(mFitBtn, mRotateBtn, mFullBtn);
  foot.append(sfLeft, sfRight);

  card.append(head, frame, foot);
  $('screens').append(card);
  return {
    card, video, waiting, waitingText, waitingHint, viewers, watchBtn, failed, failedText, retryBtn,
    pill, hint, soundBtn, volume, pipBtn, fullBtn, unwatchBtn,
    foot, mSoundBtn, mMicBtn, mDeafBtn, mReactBtn, mQuality, mFitBtn, mRotateBtn, mFullBtn,
  };
}

// Top bar: one little block per seat (MAX_PEERS on the server), then "4/12".
function renderSeats(count) {
  const seats = $('seats');
  if (seats.childElementCount !== maxPeers) seats.replaceChildren(...Array.from({ length: maxPeers }, () => el('i')));
  [...seats.children].forEach((seat, i) => seat.classList.toggle('on', i < count));
  const online = $('online');
  online.replaceChildren();
  if (!count) return;
  online.append(el('b', null, String(count)), `/${maxPeers}`);
}

function peerStatus(peer) {
  switch (peer.pc.connectionState) {
    case 'failed': return ['falha na conexão', 'warn'];
    case 'disconnected': return ['conexão instável', 'warn'];
    case 'connected':
      if (peer.sharing) return ['compartilhando', 'live'];
      if (peer.watching?.length || peer.watchesMe) {
        const names = watchedNames(peer.watching ?? []);
        if (peer.watchesMe && !names.includes('você')) names.unshift('você');
        if (names.length) return [`assistindo ${names.join(', ')}`, 'online'];
      }
      if (peer.voiceIn) return peer.voiceMuted ? ['na voz · mudo', 'muted'] : ['na voz', 'online'];
      return ['na sala', 'muted'];
    default: return ['conectando…', 'muted'];
  }
}

function capitalize(text) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

// ---------- cartão de perfil ----------

// Clicking someone opens their card, as in Discord: banner, photo, name and
// what they are doing. Yours has a shortcut to edit the profile.
const personCard = $('person-card');
let personCardFor = null;

const WAKE_COOLDOWN_MS = 10_000;

function wakePeer(peer) {
  const now = Date.now();
  if (peer.lastWokeAt && now - peer.lastWokeAt < WAKE_COOLDOWN_MS) {
    const wait = Math.ceil((WAKE_COOLDOWN_MS - (now - peer.lastWokeAt)) / 1000);
    toast(`Calma! Espere ${wait} s para acordar ${displayName(peer)} de novo.`, 3000);
    return;
  }
  peer.lastWokeAt = now;
  send(peer.id, { wake: true });
  toast(`Você cutucou ${displayName(peer)} para acordar 🔔`, 3000);
}

function handleWake(peer) {
  const now = Date.now();
  if (peer.lastWokeMeAt && now - peer.lastWokeMeAt < WAKE_COOLDOWN_MS) return;
  peer.lastWokeMeAt = now;
  const who = displayName(peer);
  wakeAlarm();
  addSystem(`${who} cutucou você para acordar 🔔`);
  toast(voice.muted ? `${who} está te acordando! Desmute o microfone 🔔` : `${who} está chamando sua atenção 🔔`, 6000);
  notify(`${who} está te acordando!`, voice.muted ? 'Desmute o microfone na call.' : 'Volte para a call.', `wake-${peer.id}`);
}

let draggingPeerId = null;

function otherGroupVoiceRooms() {
  const here = groupOfRoom(roomId);
  if (!here || !iOwnTheRoom()) return [];
  return here.group.salas.filter((s) => s.id !== roomId);
}

function movePeerToRoom(peerId, targetRoom) {
  const peer = peers.get(peerId);
  if (!peer || !targetRoom || !iOwnTheRoom()) return;
  send(peer.id, { move: targetRoom.id });
  addSystem(`Você moveu ${displayName(peer)} para ${targetRoom.nome}`);
  toast(`${displayName(peer)} movido para ${targetRoom.nome}`, 3000);
}

function handleMove(peer, targetRoomId) {
  // Only the room owner can move participants, and only to another room of the
  // exact same group (prevents spoofing or open redirects).
  if (peer.id !== roomOwner || typeof targetRoomId !== 'string' || targetRoomId === roomId) return;
  const here = groupOfRoom(roomId);
  const target = here?.group.salas.find((s) => s.id === targetRoomId);
  if (!target) return;
  leavingOnPurpose = true;
  try {
    if (voice.joined) sessionStorage.setItem('voz-continua', '1');
    sessionStorage.setItem('movido-por', JSON.stringify({ by: displayName(peer), room: target.nome }));
  } catch { /* storage blocked */ }
  stopShare();
  stopCamera();
  location.assign(`/room/${target.id}`);
}

function openPersonCard(person, anchor) {
  personCardFor = person.id;
  paintBanner($('pc-banner'), person.bannerColor, person.bannerImage);
  paintAvatar($('pc-avatar'), person.name, person.id, person.photo);
  $('pc-name').textContent = person.name;
  $('pc-status').textContent = person.self ? 'Você' : capitalize(person.status[0]);
  $('pc-status').className = `pc-status ${person.self ? '' : person.status[1]}`;
  $('pc-edit').hidden = !person.self;
  $('pc-wake').hidden = person.self;
  $('pc-kick').hidden = person.self || !iOwnTheRoom();
  $('pc-report').hidden = person.self;
  $('pc-wake').onclick = () => {
    const peer = peers.get(person.id);
    if (peer) wakePeer(peer);
    closePersonCard();
  };
  const moveTargets = person.self ? [] : otherGroupVoiceRooms();
  $('pc-move').hidden = !moveTargets.length;
  $('pc-move-list').replaceChildren(...moveTargets.map((room) => {
    const btn = el('button', 'btn small ghost', `🔊 ${room.nome}`);
    btn.type = 'button';
    btn.onclick = () => {
      movePeerToRoom(person.id, room);
      closePersonCard();
    };
    return btn;
  }));
  $('pc-kick').onclick = () => {
    if (!window.confirm(`Tirar ${person.name} da sala? Ele não consegue voltar enquanto a sala existir.`)) return;
    sendAdmin({ kick: person.id });
    closePersonCard();
  };
  renderPersonAudio(person.self ? null : peers.get(person.id));
  personCard.hidden = false;
  // Beside the clicked row or card, kept inside the window; centered on phones.
  if (mobile.matches) {
    Object.assign(personCard.style, { left: '50%', top: '50%', transform: 'translate(-50%, -50%)' });
  } else {
    const rect = anchor.getBoundingClientRect();
    const w = personCard.offsetWidth;
    const h = personCard.offsetHeight;
    const left = rect.right + 12 + w < innerWidth ? rect.right + 12 : Math.max(12, rect.left - 12 - w);
    const top = Math.min(Math.max(12, rect.top), innerHeight - h - 12);
    Object.assign(personCard.style, { left: `${left}px`, top: `${top}px`, transform: '' });
  }
  $('pc-close').focus();
}

// The person whose card is open (for "Denunciar").
function currentCardPerson() {
  if (personCard.hidden || personCardFor === null) return null;
  const peer = peers.get(personCardFor);
  return peer ? { id: peer.id, name: displayName(peer) } : null;
}

function closePersonCard() {
  personCard.hidden = true;
  personCardFor = null;
}

function clickable(node, person) {
  node.tabIndex = 0;
  node.setAttribute('role', 'button');
  node.setAttribute('aria-label', `Perfil de ${person.name}`);
  node.onclick = () => (personCardFor === person.id && !personCard.hidden ? closePersonCard() : openPersonCard(person, node));
  node.onkeydown = (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      node.click();
    }
  };
}

$('pc-close').onclick = closePersonCard;
$('pc-edit').onclick = () => {
  closePersonCard();
  openProfile();
};
document.addEventListener('pointerdown', (e) => {
  if (!personCard.hidden && !personCard.contains(e.target) && !e.target.closest('[role="button"][aria-label^="Perfil de"]')) closePersonCard();
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !personCard.hidden) closePersonCard();
});

// Banner behind a card on the stage: the image darkened, or the color blended in.
const darkBanner = (url) => `linear-gradient(rgb(0 0 0 / .45), rgb(0 0 0 / .62)), url("${url}") center / cover no-repeat`;
function tileBackground(person) {
  if (person.bannerImage && profileGif(person.bannerImage)) return ''; // still/animated: setGif()
  if (person.bannerImage) return darkBanner(person.bannerImage);
  if (person.bannerColor) return `color-mix(in srgb, ${person.bannerColor} 42%, var(--card))`;
  return '';
}

function p2pRetryButton(person) {
  const peer = peers.get(person.id);
  const btn = el('button', 'p2p-off', peer?.retrying ? 'tentando…' : 'sem P2P');
  btn.type = 'button';
  btn.disabled = !!peer?.retrying;
  btn.title = peer?.retrying ? 'Tentando reconectar o P2P…' : 'Sem conexão direta — clique para reconectar';
  btn.onclick = (e) => {
    e.stopPropagation();
    if (peer) retryConnection(peer, true);
  };
  return btn;
}

// "Na sala" list: avatar, name and, below it, what the person is doing.
function personRow(person) {
  const li = el('li');
  const row = el('div', 'person');
  clickable(row, person);
  if (!person.self && otherGroupVoiceRooms().length) {
    row.draggable = true;
    row.classList.add('draggable');
    row.title = `Arraste ${person.name} para outra sala de voz do grupo`;
    row.ondragstart = (e) => {
      draggingPeerId = person.id;
      e.dataTransfer.effectAllowed = 'move';
      e.dataTransfer.setData('text/plain', String(person.id));
      document.body.classList.add('dragging-peer');
    };
    row.ondragend = () => {
      draggingPeerId = null;
      document.body.classList.remove('dragging-peer');
      document.querySelectorAll('.drop-target').forEach((n) => n.classList.remove('drop-target'));
    };
  }
  const avatar = el('div', 'avatar');
  avatar.setAttribute('aria-hidden', 'true');
  paintAvatar(avatar, person.name, person.id, person.photo);
  if (mobile.matches && !person.photo) {
    avatar.style.backgroundImage = 'none';
    avatar.style.backgroundColor = colorFor(person.name || String(person.id));
  }
  markSpeaker(avatar, person);
  const text = el('div', 'person-text');
  const name = el('span', 'person-name');
  name.append(el('span', 'ellipsis', person.name));
  if (person.self) name.append(el('span', 'you', 'você'));
  if (person.id === roomOwner) name.append(el('span', 'tag owner-tag', 'dono'));
  if (person.voiceIn) name.append(voiceIcon(person));
  const [status, cls] = person.status;
  text.append(name, el('span', `person-status ellipsis ${cls}`, status));
  row.append(avatar, text);
  if (person.p2p === 'off') {
    row.append(p2pRetryButton(person));
  } else if (person.p2p) {
    const bars = el('span', `p2p q${person.p2p}`);
    const how = person.relay ? 'Via servidor de apoio (TURN): a rede bloqueou a conexão direta' : 'Conexão direta (P2P)';
    bars.title = `${how}; ${person.p2p === 3 ? 'rápida' : person.p2p === 2 ? 'média' : 'lenta'}`;
    bars.append(el('i'), el('i'), el('i'));
    const kind = el('span', 'p2p-kind', person.relay ? 'relay' : 'direto');
    kind.title = how;
    row.append(bars, kind);
  }
  li.append(row);
  return li;
}

function personTile(person) {
  const tile = el('div', person.self ? 'tile card self' : 'tile card');
  markSpeaker(tile, person);
  clickable(tile, person);
  const background = tileBackground(person);
  if (background) tile.style.setProperty('--tile-bg', background);
  if (person.bannerImage && profileGif(person.bannerImage)) {
    // Stage cards aren't 3:1: keep the framing's focus, filled with cover.
    const gif = splitGif(person.bannerImage);
    const at = gif.size ? `${gif.x}% ${gif.y}%` : 'center';
    setGif(tile, gif.url, (url) => `linear-gradient(rgb(0 0 0 / .45), rgb(0 0 0 / .62)), url("${url}") ${at} / cover no-repeat`, 'gif-bg');
  }
  tile.classList.toggle('is-live', person.status[1] === 'live');
  // Shown in the strip under a shared screen as soon as the camera is on: the
  // video is only requested once the card is visible, so it can't wait for it.
  tile.classList.toggle('cam-on', !!person.camOn);
  if (person.camVideo) {
    // The same <video> moves into each rebuilt card, so the picture never restarts.
    tile.classList.add('has-cam');
    tile.append(person.camVideo);
    if (person.camVideo.paused) person.camVideo.play().catch(() => {});
  }
  // Even without the picture: phones only show it in the card while they talk.
  if (person.camOn) tile.append(camTileTools(person)); // camera-cheia.js
  const avatar = el('div', 'avatar');
  avatar.setAttribute('aria-hidden', 'true');
  paintAvatar(avatar, person.name, person.id, person.photo);
  if (mobile.matches && !person.photo) {
    avatar.style.backgroundImage = 'none';
    avatar.style.backgroundColor = colorFor(person.name || String(person.id));
  }
  markSpeaker(avatar, person);
  const status = person.self ? ['você', ''] : person.status;
  const text = el('div', 'tile-text');
  const name = el('strong', 'ellipsis', person.self && mobile.matches ? 'você' : person.name);
  if (person.voiceIn) name.append(voiceIcon(person));
  // Phones (docs/design/cpx-call-mobile.html): voice people as big faces with
  // a short word under the name, the others as rows ("na sala, fora da voz").
  const [shortText, shortCls] = shortStatus(person);
  tile.classList.toggle('away', !person.voiceIn);
  tile.classList.toggle('muted', !!person.voiceIn && !!person.voiceMuted);
  text.append(name, el('span', `status ${status[1]}`, status[0]), el('span', `m-status ellipsis ${shortCls}`, shortText), el('span', 'm-talk', 'falando'));
  const badge = el('span', 'mute-badge');
  badge.setAttribute('aria-hidden', 'true');
  badge.innerHTML = ICONS.micOff; // fixed markup
  tile.append(avatar, text, badge);
  // Computer, like Discord's voice tiles: the name in a dark label at the
  // bottom-left with the mute/deafen icon, "AO VIVO" for whoever shares.
  const label = el('span', 'tile-label');
  label.append(el('span', 'ellipsis', person.name));
  const deafened = person.self ? voice.deafened : false;
  if (person.voiceIn && person.voiceMuted) {
    const icon = el('span', 'tl-icon');
    icon.innerHTML = deafened ? ICONS.headphonesOff : ICONS.micOff; // fixed markup
    icon.title = deafened ? 'Sem som' : 'Mudo';
    label.append(icon);
  }
  if (!person.voiceIn) label.append(el('span', 'tl-away', 'fora da voz'));
  tile.append(label);
  if (person.status[1] === 'live') tile.append(el('span', 'live-badge', 'AO VIVO'));
  if (person.p2p === 'off') tile.append(p2pRetryButton(person));
  return tile;
}

// The word under a face on phones.
function shortStatus(person) {
  const live = person.self ? isSharing() : person.status[1] === 'live';
  if (live) return ['ao vivo', 'live'];
  if (person.voiceIn) return person.voiceMuted ? ['mudo', ''] : ['na voz', 'online'];
  if (!person.self && person.status[0] !== 'na sala') return person.status;
  return ['fora da voz', ''];
}

// `watching` false shows the "Assistir" placeholder instead of the video.
// `failedText` replaces both the video and the "Assistir" placeholder.
function showScreen(screen, { visible, watching, label, hint, waitingText = '', waitingHint = '', viewers = [], canUnwatch = false, failedText = '', sound = false }) {
  if (screen.soundBtn.isConnected) {
    screen.soundBtn.hidden = !sound;
    screen.volume.hidden = !sound;
    screen.soundBtn.textContent = soundMuted ? 'Ouvir' : 'Silenciar';
    screen.soundBtn.setAttribute('aria-pressed', String(soundMuted));
    screen.volume.value = String(soundVolume);
  }
  screen.fullBtn.hidden = !canUnwatch; // only for a screen you are watching
  // Leave theater when its picture goes away (stopped sharing, unwatched).
  if (theaterCard === screen.card && (!visible || !watching || failedText)) placeTheater(null);
  const full = isFullscreen(screen.card);
  screen.fullBtn.textContent = full ? 'Sair da tela cheia' : 'Tela cheia';
  if (screen.foot) {
    const showFoot = visible && watching && !failedText && canUnwatch;
    screen.foot.hidden = !showFoot;
    screen.mSoundBtn.hidden = !sound;
    screen.mSoundBtn.innerHTML = soundMuted ? PLAYER_ICONS.volOff : PLAYER_ICONS.volOn;
    screen.mSoundBtn.classList.toggle('off', soundMuted);
    screen.mSoundBtn.setAttribute('aria-label', soundMuted ? 'Ativar som da transmissão' : 'Silenciar som da transmissão');
    const silentMic = voice.muted || voice.deafened;
    screen.mMicBtn.innerHTML = voice.joined && silentMic ? ICONS.micOff : ICONS.mic;
    screen.mMicBtn.classList.toggle('active', voice.joined && !silentMic);
    screen.mMicBtn.classList.toggle('off', voice.joined && silentMic);
    screen.mMicBtn.setAttribute('aria-label', !voice.joined ? 'Entrar na voz' : silentMic ? 'Ligar microfone' : 'Silenciar microfone');
    screen.mDeafBtn.hidden = !voice.joined;
    screen.mDeafBtn.innerHTML = voice.deafened ? ICONS.headphonesOff : ICONS.headphones;
    screen.mDeafBtn.classList.toggle('off', voice.deafened);
    screen.mDeafBtn.setAttribute('aria-label', voice.deafened ? 'Voltar a ouvir' : 'Silenciar fone');
    screen.mQuality.textContent = hint;
    screen.mFullBtn.innerHTML = full ? PLAYER_ICONS.compress : PLAYER_ICONS.expand;
    screen.mFullBtn.setAttribute('aria-label', full ? 'Sair da tela cheia' : 'Tela cheia');
  }
  screen.pipBtn.hidden = !canUnwatch || !document.pictureInPictureEnabled;
  // Close the floating window when that screen stops being watched.
  if ((!visible || !watching || failedText) && document.pictureInPictureElement === screen.video) {
    document.exitPictureInPicture().catch(() => {});
  }
  screen.card.hidden = !visible;
  screen.card.classList.toggle('watching', visible && watching && !failedText);
  screen.card.classList.toggle('idle', visible && !watching);
  screen.video.hidden = !watching || !!failedText;
  screen.waiting.hidden = watching || !!failedText;
  if (screen.failed) {
    screen.failed.hidden = !failedText;
    screen.failedText.textContent = failedText;
  }
  screen.waitingText.textContent = waitingText;
  screen.waitingHint.textContent = waitingHint;
  renderViewers(screen.viewers, viewers);
  screen.pill.textContent = label;
  screen.hint.textContent = hint;
  screen.unwatchBtn.hidden = !canUnwatch;
  if (visible && watching && screen.video.paused) screen.video.play().catch(() => {});
}

// "[L][B] 2 assistindo" in a screen's header (up to 3 faces).
function renderViewers(node, people) {
  node.hidden = people.length === 0;
  if (!people.length) return;
  const faces = el('span', 'viewer-faces');
  for (const person of people.slice(0, 3)) {
    const face = el('span', 'avatar');
    face.title = person.name;
    paintAvatar(face, person.name, person.id, person.photo);
    faces.append(face);
  }
  node.replaceChildren(faces, `${people.length} assistindo`);
  node.title = people.map((p) => p.name).join(', ');
}

function shareHint(info) {
  if (!info) return '';
  return [info.height && `${info.height}p`, info.fps && `${info.fps} fps`, info.mode].filter(Boolean).join(' · ');
}

// Names of the screens someone watches, "você" for yours.
function watchedNames(ids) {
  return ids.map((id) => (id === myId ? (isSharing() ? 'você' : null) : peers.get(id)?.sharing ? displayName(peers.get(id)) : null)).filter(Boolean);
}

// Yours, in the people list: what you are doing for the room right now.
function myStatus(list) {
  if (isSharing()) return ['compartilhando', 'live'];
  const watched = list.filter((p) => p.iWatch && p.sharing).map(displayName);
  if (watched.length) return [`assistindo ${watched.join(', ')}`, 'online'];
  return voice.joined ? ['na voz', 'online'] : ['na sala', ''];
}

function personOf(peer) {
  return { id: peer.id, name: displayName(peer), photo: peer.photo };
}

function refresh() {
  const list = [...peers.values()].sort((a, b) => a.id - b.id);
  const me = {
    self: true, id: myId, name: myNick, photo: myPhoto,
    status: myStatus(list),
    voiceIn: voice.joined, voiceMuted: voice.muted || voice.deafened, speaking: voice.speaking,
    camVideo: cam.track ? myCamVideo : null, camOn: !!cam.track,
    bannerColor: validBannerColor(load('bannerColor')), bannerImage: validBannerImage(load('bannerImage')),
  };
  const others = list.map((p) => ({
    id: p.id, name: displayName(p), photo: p.photo, status: peerStatus(p),
    p2p: p.pc.connectionState === 'failed' ? 'off' : p.p2p ?? 0,
    relay: !!p.relay,
    voiceIn: p.voiceIn, voiceMuted: p.voiceMuted, speaking: p.speaking,
    camVideo: camLive(p) ? p.camVideo : null, camOn: p.camOn,
    bannerColor: p.bannerColor || '', bannerImage: p.bannerImage || '',
  }));
  const people = myId === null ? [] : [me, ...others];
  // An open card follows changes (status, banner) or closes if the person left.
  const carded = people.find((p) => p.id === personCardFor);
  if (!personCard.hidden) {
    if (carded) {
      paintBanner($('pc-banner'), carded.bannerColor, carded.bannerImage);
      paintAvatar($('pc-avatar'), carded.name, carded.id, carded.photo);
      $('pc-name').textContent = carded.name;
      if (!carded.self) $('pc-status').textContent = capitalize(carded.status[0]);
      renderPersonAudio(carded.self ? null : peers.get(carded.id));
    } else {
      closePersonCard();
    }
  }

  renderSeats(people.length);
  renderPeopleGroups(people); // sala-larga.js
  $('tiles').replaceChildren(...people.map(personTile));
  $('tiles').classList.toggle('no-cams', !people.some((p) => p.camOn));
  observeTiles();
  syncCamStage();

  const viewers = list.filter((p) => p.watchesMe).length;
  const viewersText = viewers === 0 ? 'ninguém assistindo' : viewers === 1 ? '1 pessoa assistindo' : `${viewers} pessoas assistindo`;
  const nativeHint = [
    viewersText,
    nativeShare.encoder ? `GPU · ${nativeShare.encoder}` : 'na placa de vídeo',
    nativeShare.height ? `${nativeShare.height}p · ${quality.fps} fps` : `${quality.height}p · ${quality.fps} fps`,
    'sem som',
  ].join(' · ');
  const caps = currentCaps();
  const capturedH = actualCaptureHeight();
  const liveParts = [viewersText];
  if (localShareStats.height) {
    const rate = localShareStats.mbps >= 0.1 ? `${localShareStats.mbps.toFixed(1).replace('.', ',')} Mb/s` : '';
    liveParts.push([
      `${localShareStats.height}p`,
      localShareStats.fps ? `${localShareStats.fps} fps` : '',
      localShareStats.codec,
      rate,
    ].filter(Boolean).join(' · '));
  } else if (capturedH > 0) {
    const realH = Math.min(caps.maxHeight, capturedH);
    liveParts.push(`${realH}p · ${caps.fps} fps${capturedH < caps.maxHeight ? ' (tela)' : ''}`);
  }
  const audioLabel = localAudio
    ? !localAudio.enabled ? 'som mudo' : shareAudioIsolated ? 'com som' : 'com som · anti-eco'
    : 'sem som';
  liveParts.push(audioLabel);
  if (caps.fps < quality.fps || caps.maxHeight < quality.height) {
    liveParts.push(`${caps.maxHeight}p ${caps.fps} FPS (ajuste automático)`);
  }
  const browserHint = liveParts.join(' · ');
  const showPreview = !!localTrack && previewOn;
  localScreen.watchBtn.hidden = nativeShare.active;
  showScreen(localScreen, {
    visible: isSharing(),
    watching: showPreview,
    label: 'Sua tela',
    hint: nativeShare.active ? nativeHint : browserHint,
    waitingText: nativeShare.active
      ? 'Tela principal sendo codificada na placa de vídeo (modo nativo).'
      : 'Sua tela está indo para quem clicar em Assistir. A prévia fica escondida para poupar o PC.',
    waitingHint: nativeShare.active ? nativeHint : '',
    viewers: list.filter((p) => p.watchesMe).map(personOf),
    canUnwatch: showPreview,
  });
  for (const peer of list) {
    const name = displayName(peer);
    const failed = peer.pc.connectionState === 'failed';
    showScreen(peer.screen, {
      visible: peer.sharing,
      watching: peer.iWatch,
      label: mobile.matches ? `Tela de ${name}` : name,
      hint: failed ? '' : peer.iWatch ? [peer.quality, peer.hasAudio ? '' : 'sem som'].filter(Boolean).join(' · ') : '',
      sound: peer.iWatch && peer.hasAudio && !failed,
      waitingText: `${name} está compartilhando`,
      waitingHint: shareHint(peer.shareInfo),
      viewers: [...(peer.iWatch ? [{ id: myId, name: myNick, photo: myPhoto }] : []), ...list.filter((p) => p !== peer && p.watching?.includes(peer.id)).map(personOf)],
      canUnwatch: peer.iWatch && !failed,
      failedText: failed ? (peer.retrying ? 'Tentando conectar de novo…' : `Não foi possível conectar com ${name}`) : '',
    });
    peer.screen.retryBtn.hidden = !!peer.retrying;
    const wantScreenVol = !peer.shareAudioIsolated && viewerSelfEchoShieldActive()
      ? 0
      : soundVolume * personAudio(peer).screen;
    const wantScreenMuted = !peer.iWatch || soundMuted;
    if (Math.abs(peer.screen.video.volume - wantScreenVol) > 0.001) peer.screen.video.volume = wantScreenVol;
    if (peer.screen.video.muted !== wantScreenMuted) peer.screen.video.muted = wantScreenMuted;
  }
  const shown = (isSharing() ? 1 : 0) + list.filter((p) => p.sharing).length;
  $('empty').hidden = shown > 0;
  $('content').classList.toggle('has-screens', shown > 0);
  layoutTiles(); // after the cards and the screens are in place
  $('screens').style.setProperty('--cols', shown > 2 ? 2 : 1);
  $('live').hidden = shown === 0;
  $('reconnecting').hidden = true; // the banner on the stage says it now
  renderReconnect();

  paintAvatar($('me-avatar'), myNick, myId, myPhoto);
  $('me-nick').textContent = myNick;
  $('me-status').textContent = isSharing() ? 'Compartilhando'
    : !voice.joined ? 'Na sala'
      : voice.deafened ? 'Na voz · sem som' : voice.muted ? 'Na voz · mudo' : 'Na voz';
  $('me-status').className = me.status[1] === 'live' ? 'live' : voice.joined ? 'online' : '';
  broadcastWatching();
  renderVoiceUi();
  renderCameraUi();
  if (!soundPop.hidden) renderSoundpad(); // "entre na voz" hint follows the voice
  syncDesktopKeys();
  syncOverlay();
  renderMobile(people);
  renderWideSide(people);
  renderRoomLock();

  const sharing = isSharing();
  document.body.classList.toggle('is-sharing', sharing);
  $('share-long').textContent = sharing ? 'Parar compartilhamento' : 'Compartilhar tela';
  $('share-short').textContent = sharing ? 'Parar' : 'Compartilhar';
  $('share').classList.toggle('sharing', sharing);

  const livePill = $('live-pill');
  livePill.hidden = !sharing;
  if (sharing) {
    const watchingMe = list.filter((p) => p.watchesMe).map(personOf);
    const liveH = nativeShare.active && nativeShare.height
      ? nativeShare.height
      : localShareStats.height || (capturedH > 0 ? Math.min(caps.maxHeight, capturedH) : caps.maxHeight);
    const liveFps = localShareStats.fps || caps.fps;
    $('lp-title').textContent = sharedSourceLabel();
    const nativeAudioLabel = nativeShare.audio
      ? (nativeShare.audioMuted ? 'GPU · som silenciado' : 'GPU · som isolado')
      : 'GPU · sem som';
    $('lp-sub').textContent = [
      `${liveH}p`,
      `${liveFps} fps`,
      nativeShare.active ? nativeAudioLabel : audioLabel,
    ].join(' · ');
    $('lp-viewers').hidden = watchingMe.length === 0;
    $('lp-faces').replaceChildren(...watchingMe.slice(0, 3).map((p) => {
      const av = el('span', 'avatar');
      paintAvatar(av, p.name, p.id, p.photo);
      return av;
    }));
    $('lp-viewers-text').textContent = `${watchingMe.length} assistindo`;
    $('lp-switch').hidden = nativeShare.active && !nativePicker.available;
    const lpAudio = $('lp-audio');
    const soundActive = nativeShare.active
      ? (nativeShare.audio && !nativeShare.audioMuted)
      : (!!localAudio && localAudio.enabled);
    lpAudio.hidden = nativeShare.active && !nativeShare.audio;
    lpAudio.innerHTML = soundActive ? PLAYER_ICONS.volOn : PLAYER_ICONS.volOff;
    lpAudio.setAttribute('aria-pressed', String(!soundActive));
    lpAudio.title = nativeShare.active
      ? (soundActive ? 'Silenciar som da transmissão' : 'Voltar som da transmissão')
      : !localAudio
        ? 'Transmitindo sem som (troque para tela inteira, janela ou aba com áudio)'
        : soundActive
          ? shareAudioIsolated
            ? 'Silenciar som da transmissão'
            : 'Silenciar som da transmissão (anti-eco ativo: silencia quando falam na call)'
          : 'Voltar som da transmissão';
  }
  const pausedBar = $('share-paused');
  pausedBar.hidden = !sharing || !sharePaused;
  if (!pausedBar.hidden) {
    $('share-paused-text').textContent = `A janela ${sharedSourceLabel()} foi minimizada. A galera está vendo a tela de pausa.`;
  }
}


// Viewer-side self-echo shield: when watching a full-screen share whose OS/browser
// could not isolate CPX Call's own audio (`shareAudioIsolated === false`), duck the
// watched screen's volume to 0 while *I* am speaking (+480 ms RTT tail) so I never
// hear my own voice echoing back. Does nothing for isolated tab/window/Chrome shares.
let viewerLastSpokeAt = 0;
function viewerSelfEchoShieldActive() {
  return performance.now() - viewerLastSpokeAt < 480;
}
setInterval(() => {
  let watchingUnisolated = false;
  for (const peer of peers.values()) {
    if (peer.iWatch && peer.sharing && peer.hasAudio && peer.shareAudioIsolated === false) {
      watchingUnisolated = true;
      break;
    }
  }
  if (!watchingUnisolated) return;
  const speakingNow = voice.joined && micOpen() && (
    voice.speaking
    || (voice.analyser && typeof levelOf === 'function' && levelOf(voice.analyser) > 0.006)
  );
  if (speakingNow) viewerLastSpokeAt = performance.now();
  const shielded = viewerSelfEchoShieldActive();
  for (const peer of peers.values()) {
    if (!peer.iWatch || !peer.sharing || !peer.hasAudio || peer.shareAudioIsolated !== false) continue;
    const targetVol = shielded ? 0 : soundVolume * personAudio(peer).screen;
    if (Math.abs(peer.screen.video.volume - targetVol) > 0.001) {
      peer.screen.video.volume = targetVol;
    }
  }
}, 30);

// "1080p · 60 fps · H264" on the screens you watch: the receiver's real numbers,
// read every 2 s and only for screens being watched (nothing runs otherwise).
setInterval(async () => {
  for (const peer of peers.values()) {
    if (!peer.iWatch || !peer.sharing) continue;
    const receiver = peer.nativePc?.getReceivers?.().find((r) => r.track?.kind === 'video') || peer.transceiver?.receiver;
    if (!receiver) continue;
    let quality = '';
    const stats = await receiver.getStats();
    stats.forEach((s) => {
      if (s.type === 'inbound-rtp' && s.frameHeight) {
        const codec = shortCodecName(stats, s.codecId);
        quality = [`${s.frameHeight}p`, `${Math.round(s.framesPerSecond || 0)} fps`, codec].filter(Boolean).join(' · ');
      }
    });
    if (quality !== peer.quality) {
      peer.quality = quality;
      const text = [quality, peer.hasAudio ? '' : 'sem som'].filter(Boolean).join(' · ');
      peer.screen.hint.textContent = text;
      if (peer.screen.mQuality) peer.screen.mQuality.textContent = text;
    }
  }
}, 2000);

// ---------- dono da sala: trancar (#151) ----------

const LOCK_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>';
const UNLOCK_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 7.5-2"/></svg>';

function renderRoomLock() {
  const button = $('lock-btn');
  button.hidden = !iOwnTheRoom();
  button.innerHTML = roomLocked ? LOCK_ICON : UNLOCK_ICON; // fixed markup
  button.setAttribute('aria-pressed', String(roomLocked));
  const label = roomLocked ? 'Destrancar a sala' : 'Trancar a sala (ninguém novo entra)';
  button.title = label;
  button.setAttribute('aria-label', label);
  $('locked-pill').hidden = !roomLocked || myId === null;
}
$('lock-btn').onclick = () => sendAdmin({ lock: !roomLocked });

// ---------- grade dos cards (computador) ----------

// Like Discord: for N people, try 1, 2, 3… columns and keep the one that gives
// the biggest 16:9 cards that still fit the stage. Recomputed when the stage
// or the number of cards changes.
const TILE_GAP = 12;
function layoutTiles() {
  const box = $('tiles');
  if (mobile.matches || $('content').classList.contains('has-screens')) {
    box.style.removeProperty('--tile-w');
    return;
  }
  const count = [...box.children].filter((t) => t.offsetParent !== null || t.style.display !== 'none').length;
  const { width, height } = box.getBoundingClientRect();
  if (!count || width < 50 || height < 50) return;
  let best = 0;
  for (let cols = 1; cols <= count; cols++) {
    const rows = Math.ceil(count / cols);
    const byWidth = (width - (cols - 1) * TILE_GAP) / cols;
    const byHeight = ((height - (rows - 1) * TILE_GAP) / rows) * (16 / 9);
    best = Math.max(best, Math.min(byWidth, byHeight));
  }
  box.style.setProperty('--tile-w', `${Math.floor(Math.min(best, 640))}px`);
}
new ResizeObserver(layoutTiles).observe($('tiles'));
