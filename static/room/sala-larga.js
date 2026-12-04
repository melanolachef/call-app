// ---------- sala em telas largas (docs/design/cpx-call-novas-telas.html, "Sala") ----------

// From 1200 px wide: the rooms in a thin column (like the lobby), the room's
// name, link and time at the top of the side panel, people split into "Ao
// vivo", "Na voz" and "Na sala", a "Voz conectada" box above you, and a
// compact bar with a "…" menu. The pieces are hidden on narrower layouts.

// People list in groups (every layout with the side panel).
function renderPeopleGroups(people) {
  const items = [];
  const groupHead = (text) => el('li', 'people-group', text);
  const live = [];
  if (isSharing()) live.push({ label: 'Sua tela', state: viewersOfMine(), peer: null });
  for (const peer of [...peers.values()].sort((a, b) => a.id - b.id)) {
    if (peer.sharing) live.push({ label: `Tela de ${displayName(peer)}`, state: peer.iWatch ? 'assistindo' : 'assistir', peer });
  }
  if (live.length) {
    items.push(groupHead(`Ao vivo — ${live.length}`));
    for (const item of live) {
      const li = el('li');
      const row = el('button', `live-row${item.peer?.iWatch ? ' watching' : ''}`);
      row.type = 'button';
      row.append(el('span', 'live-dot'), el('span', 'ellipsis', item.label), el('span', 'live-state', item.state));
      if (item.peer) {
        row.title = item.peer.iWatch ? 'Parar de assistir' : 'Assistir';
        row.onclick = () => setWatch(item.peer, !item.peer.iWatch);
      } else {
        row.disabled = true;
      }
      li.append(row);
      items.push(li);
    }
  }
  const inVoice = people.filter((p) => p.voiceIn);
  const elsewhere = people.filter((p) => !p.voiceIn);
  if (inVoice.length) items.push(groupHead(`Na voz — ${inVoice.length}`), ...inVoice.map(personRow));
  if (elsewhere.length) items.push(groupHead(`Na sala — ${elsewhere.length}`), ...elsewhere.map(personRow));
  $('people').replaceChildren(...items);
}

function viewersOfMine() {
  const n = [...peers.values()].filter((p) => p.watchesMe).length;
  return n ? `${n} assistindo` : 'ao vivo';
}

// Top of the side panel, the voice box and you.
function renderWideSide(people) {
  renderSideRooms();
  const here = groupOfRoom(roomId);
  const shown = shownGroup();
  $('heading-name').textContent = shown ? shown.nome : displayRoomName(roomId);
  $('heading-group').hidden = !shown;
  $('heading-meta').textContent = myId === null ? '' : `${people.length}/${maxPeers}`;
  const inVoice = people.filter((p) => p.voiceIn).length;
  $('vp-title').textContent = voice.joined ? 'Voz conectada' : 'Voz';
  $('vp-title').classList.toggle('online', voice.joined);
  // Looking at another group or the home: where the call is, and a way back.
  $('vp-sub').textContent = browsing
    ? (here ? `${here.room.nome} / ${here.group.nome}` : displayRoomName(roomId))
    : inVoice ? `${inVoice} na voz` : 'ninguém na voz';
  // Only show the sidebar voice box when in voice (to disconnect voice cleanly)
  // or while browsing another group/home (where the bottom dock is hidden).
  $('voice-panel').hidden = !voice.joined && !browsing;
  $('vp-back').hidden = !browsing;
  $('vp-join').hidden = voice.joined || myId === null || !browsing;
  $('vp-leave').hidden = !voice.joined;
  if (!$('vp-leave').innerHTML) $('vp-leave').innerHTML = ICONS.hangup; // fixed markup
  $('more-chat').textContent = chatVisible() ? 'Esconder chat' : 'Mostrar chat';
}

// ---------- ver um grupo ou o início sem sair da call (#223) ----------

// Like switching servers or going to Friends in Discord: the middle shows the
// group's text channel (or Friends) and the right its members (or Active now),
// while the call goes on (the voice box takes you back to it). Only on wide
// screens, where the group rail is.
// (browsing, browseNow, browseDetail: estado.js, since lateral.js draws first)

function isBrowsingHome() {
  return browsing === BROWSE_HOME;
}
function isBrowsingGroup() {
  return browsing !== null && browsing !== BROWSE_HOME;
}

function shownGroup() {
  if (isBrowsingHome()) return null;
  if (isBrowsingGroup()) return groups.find((g) => g.id === browsing) ?? null;
  return groupOfRoom(roomId)?.group ?? null;
}

let browseChannel = null; // selected text channel id while browsing a group

function browse(id, channelId = null) {
  const g = groups.find((x) => x.id === id);
  if (!g) return;
  closeMenu();
  if (browsing !== id) {
    browseNow = null;
    browseDetail = null;
    browseChannel = null;
    $('group-members').replaceChildren();
  }
  browsing = id;
  browseChannel = pickGroupChannel(g, channelId ?? browseChannel).id;
  document.body.classList.add('browsing');
  document.body.classList.remove('browsing-home');
  document.body.classList.toggle('browsing-other', groupOfRoom(roomId)?.group.id !== id);
  $('home-side').hidden = true;
  groupChat.mount($('group-view'));
  groupChat.open(g, browseChannel);
  refreshBrowse();
  renderHud();
  refresh();
}

let homeTab = 'online'; // or 'todos', 'adicionar'
let homeSearch = '';
const HOME_OPTS = {
  currentRoomId: roomId,
  onBackToCall: backToCall,
  onSwitchRoom: okToSwitchRoom,
};

function browseHome() {
  closeMenu();
  groupChat.close();
  browsing = BROWSE_HOME;
  browseNow = null;
  browseDetail = null;
  document.body.classList.add('browsing', 'browsing-other', 'browsing-home');
  $('home-side').hidden = false;
  renderHomeView();
  updateFriendsHud();
  updateHudCounts();
  renderHud();
  refresh();
}

function backToCall() {
  if (!browsing) return;
  closeMenu();
  browsing = null;
  browseNow = null;
  browseDetail = null;
  document.body.classList.remove('browsing', 'browsing-other', 'browsing-home');
  $('home-side').hidden = true;
  groupChat.close();
  renderHud();
  refresh();
}

function renderHomeView() {
  if (!isBrowsingHome()) return;
  const people = collectFriends();
  const calls = collectCalls(people, hudCounts);
  const online = people.filter((p) => p.state !== 'off').length;
  $('home-friends-count').textContent = people.length ? `${online}/${people.length}` : '';
  const needle = homeSearch.trim().toLowerCase();
  const loose = orderedRooms().filter((r) => !isGroupRoom(r.id) && (!needle || displayRoomName(r.id).toLowerCase().includes(needle)));
  $('home-calls-title').hidden = !loose.length;
  $('home-calls').replaceChildren(...loose.map((room) => {
    const here = room.id === roomId;
    const link = el(here ? 'button' : 'a', 'panel-call');
    if (here) {
      link.type = 'button';
      link.onclick = backToCall;
    } else {
      link.href = `/room/${room.id}`;
      link.onclick = (e) => {
        if (!okToSwitchRoom()) e.preventDefault();
      };
    }
    const icon = el('span', 'panel-room-hash');
    icon.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/></svg>'; // fixed markup
    const n = hudCounts[room.id];
    link.append(icon, el('span', 'panel-call-text ellipsis', displayRoomName(room.id)), el('span', `panel-room-count${n ? ' online' : ''}`, n ? `${n} agora` : 'vazia'));
    const li = el('li');
    li.append(link);
    return li;
  }));
  document.querySelectorAll('.home-tab').forEach((b) => b.setAttribute('aria-selected', String(b.dataset.tab === homeTab)));
  if (document.activeElement !== $('home-search')) $('home-search').value = homeSearch;
  renderFriendsPanelBody($('home-body'), {
    people,
    tab: homeTab,
    search: homeSearch,
    onSearch(value) {
      homeSearch = value;
      renderHomeView();
    },
    onTab(tab) {
      homeTab = tab;
      renderHomeView();
    },
    opts: HOME_OPTS,
  });
  renderActiveNow($('home-now-rooms'), calls, HOME_OPTS);
}

async function refreshBrowse() {
  if (!isBrowsingGroup() || document.hidden) return;
  const id = browsing;
  const [now, detail] = await Promise.all([
    fetchGroupNow(id),
    browseDetail?.id === id ? browseDetail : groupRequest('GET', `/api/grupos/${id}`).then((r) => (r.ok ? r.data : null)),
  ]);
  if (browsing !== id) return; // switched meanwhile
  browseNow = now;
  browseDetail = detail;
  $('group-members').replaceChildren(...groupMemberNodes(detail, now));
  renderSideRooms();
}
setInterval(refreshBrowse, 8_000);
window.addEventListener('groups-changed', () => {
  if (isBrowsingHome()) renderHomeView();
  else if (isBrowsingGroup() && !groups.some((g) => g.id === browsing)) backToCall(); // left or deleted
  else if (isBrowsingGroup()) {
    const g = groups.find((x) => x.id === browsing);
    browseChannel = pickGroupChannel(g, browseChannel).id;
    groupChat.open(g, browseChannel);
    renderSideRooms();
  }
});
window.addEventListener('account-friends-changed', renderHomeView);
window.addEventListener('friends-changed', renderHomeView);
window.addEventListener('friends-presence-changed', renderHomeView);
onAccountChange(renderHomeView);
document.querySelectorAll('.home-tab').forEach((b) => (b.onclick = () => {
  homeTab = b.dataset.tab;
  renderHomeView();
}));
$('home-search').oninput = () => {
  homeSearch = $('home-search').value;
  renderHomeView();
};
$('home-nav-friends').onclick = () => {
  if (homeTab === 'adicionar') homeTab = 'online';
  renderHomeView();
};

// ---------- canais do grupo (#189, #223) ----------

// Under the group's name, like Discord: its text channel, then its rooms as
// voice channels with who is in each (from the server every few seconds).
// This room's people are the detailed list right below.
function roomPeople(id) {
  const now = isBrowsingGroup() ? browseNow : groupNow;
  return (now?.salas?.[id] ?? []).map((p) => p.nick || 'Alguém');
}

function sideRoomPerson(nick) {
  const li = el('li', 'side-person');
  const face = el('span', 'avatar');
  face.setAttribute('aria-hidden', 'true');
  paintAvatar(face, nick, 1, '');
  li.append(face, el('span', 'ellipsis', nick));
  return li;
}

function sideTextChannel(group, ch) {
  const on = browsing === group.id && browseChannel === ch.id;
  const row = el('button', `side-room${on ? ' current' : ''}`);
  row.type = 'button';
  row.title = `Abrir #${ch.nome}`;
  if (on) row.setAttribute('aria-current', 'page');
  row.append(el('span', 'side-room-hash', '#'), el('span', 'ellipsis', ch.nome));
  row.onclick = () => browse(group.id, ch.id);
  const li = el('li');
  li.append(row);
  return li;
}

function sideVoiceRoom(room) {
  const here = room.id === roomId;
  const onStage = here && !browsing;
  // The room you are in goes back to the call; another one moves you there.
  const link = el(onStage ? 'span' : here ? 'button' : 'a', `side-room${onStage ? ' current' : ''}${here ? ' here' : ''}`);
  if (onStage) {
    link.setAttribute('aria-current', 'page');
  } else if (here) {
    link.type = 'button';
    link.title = 'Voltar para a call';
    link.onclick = backToCall;
  } else {
    link.href = `/room/${room.id}`;
    link.title = 'Entrar nesta sala';
    link.onclick = (e) => {
      if (!okToSwitchRoom()) e.preventDefault();
    };
    // Drop target for dragging a participant into another voice room (#266).
    const sameGroup = groupOfRoom(roomId)?.group.id === shownGroup()?.id;
    if (sameGroup && iOwnTheRoom()) {
      link.classList.add('drop-ready');
      link.ondragover = (e) => {
        if (draggingPeerId === null) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = 'move';
        link.classList.add('drop-target');
      };
      link.ondragleave = () => link.classList.remove('drop-target');
      link.ondrop = (e) => {
        if (draggingPeerId === null) return;
        e.preventDefault();
        link.classList.remove('drop-target');
        const id = draggingPeerId;
        draggingPeerId = null;
        document.body.classList.remove('dragging-peer');
        movePeerToRoom(id, room);
      };
    }
  }
  const icon = el('span', 'side-room-hash side-room-voice');
  icon.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/></svg>'; // fixed markup
  const people = here ? [] : roomPeople(room.id);
  const n = here ? peers.size + (myId === null ? 0 : 1) : hudCounts[room.id];
  link.append(icon, el('span', 'ellipsis', room.nome));
  if (n > 0) link.append(el('span', 'side-room-count', String(n)));
  const li = el('li');
  li.append(link);
  if (people.length) {
    const list = el('ul', 'side-room-people');
    list.append(...people.map(sideRoomPerson));
    li.append(list);
  }
  return li;
}

function renderSideRooms() {
  const shown = shownGroup();
  if (!shown) return $('side-rooms').replaceChildren();
  const textHead = el('li', 'side-cat');
  textHead.append(el('span', null, 'Texto'));
  if (shown.dono) {
    const add = el('button', 'side-cat-add');
    add.type = 'button';
    add.title = 'Criar canal de texto';
    add.setAttribute('aria-label', 'Criar canal de texto');
    add.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>'; // fixed markup
    add.onclick = async () => {
      const name = window.prompt('Nome do canal de texto novo:');
      if (!name?.trim()) return;
      const res = await groupRequest('POST', `/api/grupos/${shown.id}/canais`, { nome: name.trim() });
      if (!res.ok) return toast(res.data.error || 'Não deu para criar o canal.', 4000);
      const newest = res.data.canais?.[res.data.canais.length - 1];
      putGroup(res.data);
      if (newest) browse(shown.id, newest.id);
    };
    textHead.append(add);
  }
  $('side-rooms').replaceChildren(
    textHead,
    ...groupChannels(shown).map((ch) => sideTextChannel(shown, ch)),
    el('li', 'side-cat', 'Salas de voz'),
    ...shown.salas.map(sideVoiceRoom),
  );
}
$('heading-group').onclick = () => {
  const shown = shownGroup();
  if (shown) openGroup(shown.id);
};
$('vp-back').onclick = backToCall;

// ---------- coluna de grupos ----------

// One button per group (#189). Another group or the home opens on screen
// without leaving the call (#223); the call's group gets a green dot meanwhile.
function renderRoomRail() {
  const callGroup = groupOfRoom(roomId)?.group.id;
  const shown = shownGroup()?.id;
  const onHome = isBrowsingHome();
  $('rail-home').classList.toggle('current', onHome);
  if (onHome) $('rail-home').setAttribute('aria-current', 'page');
  else $('rail-home').removeAttribute('aria-current');
  $('rail-rooms').replaceChildren(...groups.map((g) => {
    const here = g.id === shown;
    const button = el('button', `rail-room${here ? ' current' : ''}${g.id === callGroup && browsing ? ' voice-here' : ''}`);
    button.type = 'button';
    paintGroupIcon(button, g);
    const count = g.salas.reduce((n, s) => n + (hudCounts[s.id] || 0), 0);
    button.title = count ? `${g.nome} · ${count} agora` : g.nome;
    button.setAttribute('aria-label', button.title);
    if (here) button.setAttribute('aria-current', 'page');
    button.onclick = () => {
      if (g.id === callGroup) backToCall();
      else browse(g.id);
    };
    if (count > 0) button.append(el('span', 'rail-badge', String(count)));
    return button;
  }));
  if (onHome) renderHomeView();
}

$('rail-home').onclick = (e) => {
  if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  browseHome();
};
$('rail-new').onclick = async () => {
  const name = window.prompt('Nome do grupo novo:', '');
  if (!name?.trim()) return;
  const group = await createGroup(name);
  if (group) {
    browse(group.id);
    openGroup(group.id); // the invite is there, ready to send
  }
};
$('rail-paste').onclick = async () => {
  const code = parseInvite(window.prompt('Cole o link do convite do grupo:', '') || '');
  if (!code) return;
  const group = await acceptInvite(code);
  if (group) browse(group.id);
};
$('vp-join').onclick = joinVoice;
$('vp-leave').onclick = leaveVoice;
$('me-avatar').onclick = openProfile; // the "Editar perfil" button hides here
// The button beside your name opens the settings page: a gear.
$('voice-settings-btn').innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg>'; // fixed markup

// ---------- menu "…" da barra ----------

const morePop = $('more-pop');
function setMoreMenu(open) {
  morePop.hidden = !open;
  $('more-btn').setAttribute('aria-expanded', String(open));
  if (!open) return;
  const rect = $('more-btn').getBoundingClientRect();
  morePop.style.left = `${Math.min(rect.left, innerWidth - morePop.offsetWidth - 8)}px`;
  morePop.style.bottom = `${innerHeight - rect.top + 10}px`;
}
$('more-btn').onclick = () => setMoreMenu(morePop.hidden);
document.addEventListener('pointerdown', (e) => {
  if (!morePop.hidden && !morePop.contains(e.target) && !$('more-btn').contains(e.target)) setMoreMenu(false);
});
const fromMenu = (run) => () => {
  setMoreMenu(false);
  run();
};
$('more-quality').onclick = fromMenu(() => openShareDialog());
$('more-invite').onclick = fromMenu(invite);
$('more-chat').onclick = fromMenu(() => $('chat-toggle').click());
$('more-leave').onclick = fromMenu(() => okToLeave() && goToLobby());
