'use strict';

// The home on wide screens (docs/design/cpx-call-grupo-amigos.html, "Amigos"),
// in the shape of Discord: the groups in a thin column on the left, a side
// panel (search, Amigos, the rooms outside groups, you and your status), the
// friends in the middle (Online / Todos / Adicionar amigo) and "Ativo agora"
// on the right. Phones keep their own layout (the
// .lobby markup). Everything here is drawn from what lobby.js already loads
// (rooms and counts, friends by code and by account) on its 'lobby-changed'.

const PANEL_ICONS = {
  friends: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="9" cy="8" r="3.5"/><path d="M2.5 20a6.5 6.5 0 0 1 13 0M16 4.6a3.5 3.5 0 0 1 0 6.8M18 14.2a6.5 6.5 0 0 1 3.5 5.8"/></svg>',
  rooms: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>',
  voice: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/></svg>',
  link: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/></svg>',
  chevron: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>',
  plus: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>',
};
let showMembers = true; // the members column of an open group (the head's button)
let panelView = 'amigos'; // or 'salas' (your groups)
let panelGroup = null; // a group picked in the column on the left
let panelTab = 'online'; // or 'todos', 'adicionar'
let panelSearch = '';
let panelQueued = false;

const matches = (text) => !panelSearch || text.toLowerCase().includes(panelSearch);

// ---------- coluna de salas ----------

// One button per group (#189), like Discord's servers: opens it in the middle.
function groupCount(group) {
  return group.salas.reduce((sum, room) => sum + (counts[room.id] || 0), 0);
}

function renderRail() {
  $('rail-rooms').replaceChildren(...groups.map((g) => {
    const here = panelView === 'salas' && panelGroup === g.id;
    const button = el('button', `rail-room${here ? ' current' : ''}`);
    paintGroupIcon(button, g);
    button.type = 'button';
    const n = groupCount(g);
    button.title = n ? `${g.nome} · ${n} agora` : g.nome;
    button.setAttribute('aria-label', button.title);
    if (here) button.setAttribute('aria-current', 'true');
    if (n > 0) button.append(el('span', 'rail-badge', String(n)));
    button.onclick = () => {
      panelView = 'salas';
      panelGroup = g.id;
      queuePanel();
    };
    return button;
  }));
}

// ---------- painel lateral ----------

function renderSide(people, calls) {
  const picked = panelView === 'salas' && groups.find((g) => g.id === panelGroup);
  $('panel-group-side').hidden = !picked;
  if (picked) renderGroupSide(picked);
  const online = people.filter((p) => p.state !== 'off').length;
  $('panel-friends-count').textContent = people.length ? `${online}/${people.length}` : '';
  document.querySelectorAll('.panel-nav').forEach((b) => b.setAttribute('aria-current', String(b.dataset.view === panelView)));
  const loose = orderedRooms().filter((r) => !isGroupRoom(r.id) && matches(displayRoomName(r.id)));
  $('panel-calls-title').hidden = !loose.length;
  $('panel-calls').replaceChildren(...loose.map((room) => {
    const link = el('a', 'panel-call');
    link.href = `/room/${room.id}`;
    const icon = el('span', 'panel-room-hash');
    icon.innerHTML = PANEL_ICONS.link; // fixed markup
    const n = counts[room.id];
    link.append(icon, el('span', 'panel-call-text ellipsis', displayRoomName(room.id)), el('span', `panel-room-count${n ? ' online' : ''}`, n ? `${n} agora` : 'vazia'));
    const li = el('li');
    li.append(link);
    return li;
  }));
  // You, at the bottom.
  paintAvatar($('panel-me-face'), nick || '?', 1, photo);
  $('panel-me-name').textContent = nick || 'Escolher nick';
  $('panel-me-status').textContent = isInvisible() ? 'invisível' : account?.signedIn ? 'online' : account ? 'sem conta' : '';
  $('panel-me-status').classList.toggle('online', !isInvisible() && !!account?.signedIn);
  $('panel-signin').hidden = !account || account.signedIn;
}

let panelChannel = null; // selected text channel id inside panelGroup

// An open group in the side, like a Discord server's channels: its name
// (opens "Salas e pessoas"), TEXTO with its channels (#258), SALAS DE VOZ with who is in each.
function renderGroupSide(g) {
  const head = el('button', 'gs-head');
  head.type = 'button';
  head.title = 'Convidar, salas e pessoas';
  head.append(el('span', null, g.nome));
  head.insertAdjacentHTML('beforeend', PANEL_ICONS.chevron); // fixed markup
  head.onclick = () => openGroup(g.id);

  const activeCh = pickGroupChannel(g, panelChannel);
  panelChannel = activeCh.id;

  const text = el('div', 'gs-title');
  text.append(el('span', null, 'Texto'));
  if (g.dono) {
    const addText = el('button', 'gs-add');
    addText.type = 'button';
    addText.title = 'Criar canal de texto';
    addText.setAttribute('aria-label', 'Criar canal de texto');
    addText.innerHTML = PANEL_ICONS.plus; // fixed markup
    addText.onclick = async () => {
      const name = window.prompt('Nome do canal de texto novo:');
      if (!name?.trim()) return;
      const res = await groupRequest('POST', `/api/grupos/${g.id}/canais`, { nome: name.trim() });
      if (!res.ok) return toast(res.data.error || 'Não deu para criar o canal.', 4000);
      const newest = res.data.canais?.[res.data.canais.length - 1];
      if (newest) panelChannel = newest.id;
      putGroup(res.data);
    };
    text.append(addText);
  }
  const channels = groupChannels(g).map((ch) => {
    const wrap = el('div', 'gs-row-wrap');
    const row = el('button', `gs-row${ch.id === activeCh.id ? ' current' : ''}`);
    row.type = 'button';
    if (ch.id === activeCh.id) row.setAttribute('aria-current', 'page');
    row.append(el('span', 'hash', '#'), el('span', 'name', ch.nome));
    row.onclick = () => {
      panelChannel = ch.id;
      queuePanel();
    };
    wrap.append(row);
    if (g.dono && ch.id != null) {
      const edit = el('button', 'gs-edit');
      edit.type = 'button';
      edit.title = `Renomear #${ch.nome}`;
      edit.setAttribute('aria-label', `Renomear ${ch.nome}`);
      edit.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/></svg>'; // fixed markup
      edit.onclick = async (e) => {
        e.stopPropagation();
        const name = window.prompt('Novo nome do canal de texto:', ch.nome);
        if (!name?.trim()) return;
        const res = await groupRequest('PUT', `/api/grupos/${g.id}/canais/${ch.id}`, { nome: name.trim() });
        if (!res.ok) return toast(res.data.error || 'Não deu para renomear.', 4000);
        putGroup(res.data);
      };
      wrap.append(edit);
    }
    return wrap;
  });

  const voice = el('div', 'gs-title');
  voice.append(el('span', null, 'Salas de voz'));
  if (g.dono) {
    const add = el('button', 'gs-add');
    add.type = 'button';
    add.title = 'Criar sala';
    add.setAttribute('aria-label', 'Criar sala');
    add.innerHTML = PANEL_ICONS.plus; // fixed markup
    add.onclick = async () => {
      const name = window.prompt('Nome da sala nova:');
      if (!name?.trim()) return;
      const res = await groupRequest('POST', `/api/grupos/${g.id}/salas`, { nome: name.trim() });
      if (!res.ok) return toast(res.data.error || 'Não deu para criar a sala.', 4000);
      putGroup(res.data);
    };
    voice.append(add);
  }
  const rooms = g.salas.flatMap((room) => {
    const inside = panelNow?.salas?.[room.id] ?? [];
    const link = el('a', `gs-row${inside.length ? ' busy' : ''}`);
    link.href = `/room/${room.id}`;
    link.title = 'Entrar na call';
    link.innerHTML = PANEL_ICONS.voice; // fixed markup
    link.append(el('span', 'name', room.nome));
    if (inside.length) link.append(el('span', 'count', String(inside.length)));
    const nodes = [link];
    if (inside.length) {
      const people = el('ul', 'gs-people');
      people.append(...inside.map((p) => {
        const li = el('li');
        li.append(friendFaceNode({ name: p.nick || 'Alguém', key: `m${p.membro}` }), el('span', 'ellipsis', p.nick || 'Alguém'));
        return li;
      }));
      nodes.push(people);
    }
    return nodes;
  });
  $('panel-group-side').replaceChildren(head, text, ...channels, voice, ...rooms);
}

// ---------- amigos (shared with sala-larga.js in amigos.js) ----------

function renderFriendsView(people) {
  renderFriendsPanelBody($('panel-body'), {
    people,
    tab: panelTab,
    search: $('panel-search').value,
    onSearch(value) {
      $('panel-search').value = value;
      panelSearch = value.trim().toLowerCase();
      renderFriendsView(collectFriends());
    },
    onTab(tab) {
      panelTab = tab;
      queuePanel();
    },
  });
}

// ---------- grupos ----------

function roomRow(room) {
  const row = el('li', 'panel-room');
  const link = el('a', 'panel-room-link');
  link.href = `/room/${room.id}`;
  const text = el('span', 'panel-friend-text');
  text.append(el('strong', 'ellipsis', room.nome));
  const n = counts[room.id];
  link.append(el('span', 'panel-room-hash', '#'), text, el('span', `panel-room-count${n ? ' online' : ''}`, n === undefined ? '' : n ? `${n} agora` : 'vazia'));
  row.append(link);
  // Who is in it, like a voice channel in Discord (#198).
  const inside = panelNow?.salas?.[room.id] ?? [];
  if (inside.length) {
    const list = el('ul', 'panel-room-people');
    list.append(...inside.map((p) => {
      const li = el('li');
      li.append(friendFaceNode({ name: p.nick || 'Alguém', key: String(p.membro ?? p.nick) }, 'small'), el('span', 'ellipsis', p.nick || 'Alguém'));
      return li;
    }));
    row.append(list);
  }
  return row;
}

// ---------- um grupo aberto: quem está onde, membros online/offline (#198) ----------

let panelNow = null; // { salas: { room: [{ nick, membro }] }, online: [membro] }
let panelDetail = null; // the open group with its members
let panelDetailFor = null;

async function refreshOpenGroup() {
  const id = panelView === 'salas' ? panelGroup : null;
  if (!id || document.hidden) return;
  const [now, detail] = await Promise.all([
    fetchGroupNow(id),
    panelDetailFor === id && panelDetail ? panelDetail : groupRequest('GET', `/api/grupos/${id}`).then((r) => (r.ok ? r.data : null)),
  ]);
  if (panelGroup !== id) return; // switched meanwhile
  panelNow = now;
  panelDetail = detail;
  panelDetailFor = id;
  queuePanel();
}
setInterval(refreshOpenGroup, 8000);

function groupActions(g) {
  const bar = el('div', 'panel-group-actions');
  const invite = el('button', 'btn small primary', 'Convidar');
  invite.type = 'button';
  invite.onclick = () => inviteToGroup(g);
  const open = el('button', 'btn small ghost', g.dono ? 'Salas e pessoas' : 'Ver grupo');
  open.type = 'button';
  open.onclick = () => openGroup(g.id);
  bar.append(invite, open);
  return bar;
}

function groupForms() {
  const create = el('form', 'panel-create');
  const input = el('input', 'input');
  input.maxLength = 32;
  input.required = true;
  input.placeholder = 'Nome do grupo novo';
  input.setAttribute('aria-label', 'Nome do grupo novo');
  create.append(input, el('button', 'btn small primary', 'Criar grupo'));
  create.onsubmit = (e) => {
    e.preventDefault();
    newGroup(input.value);
  };
  const join = el('form', 'panel-create');
  const link = el('input', 'input');
  link.placeholder = 'Cole o link de um convite';
  link.setAttribute('aria-label', 'Link do convite');
  join.append(link, el('button', 'btn small', 'Entrar'));
  join.onsubmit = (e) => {
    e.preventDefault();
    joinInvite(link.value);
  };
  return [create, join];
}

function renderGroupsView() {
  const one = groups.find((g) => g.id === panelGroup);
  if (one) {
    if (panelDetailFor !== one.id) {
      panelNow = null;
      panelDetail = null;
      panelDetailFor = one.id;
      refreshOpenGroup();
    }
    // Like a Discord server: its #geral in the middle (#223); the rooms are
    // in the side and the members on the right (renderPanel).
    let chat = $('panel-body').querySelector(':scope > .panel-group-chat');
    if (!chat) {
      chat = el('div', 'panel-group-chat');
      $('panel-body').replaceChildren(chat);
    }
    groupChat.mount(chat);
    groupChat.open(one, panelChannel);
    return;
  }
  const body = [];
  for (const g of groups.filter((x) => matches(x.nome) || x.salas.some((r) => matches(r.nome)))) {
    const head = el('button', 'panel-group-title');
    head.type = 'button';
    head.append(el('strong', 'ellipsis', g.nome), el('span', 'muted', `${g.membros} ${g.membros === 1 ? 'pessoa' : 'pessoas'}`));
    head.onclick = () => {
      panelGroup = g.id;
      queuePanel();
    };
    const list = el('ul', 'panel-list');
    list.append(...g.salas.map(roomRow));
    body.push(head, list);
  }
  if (!groups.length) {
    body.push(el('p', 'panel-empty', groupsOn
      ? 'Você ainda não está em nenhum grupo. Crie um e mande o convite para a galera, ou cole um convite que te mandaram.'
      : 'Grupos estão desligados neste servidor.'));
  }
  $('panel-body').replaceChildren(...(groupsOn ? groupForms() : []), ...body);
}

// ---------- coluna "Agora" ----------

function renderNow(calls) {
  renderActiveNow($('now-rooms'), calls);
}

// Your status, from your name at the bottom (like Discord): online or
// invisible, and editing the profile.
function meMenu(anchor) {
  closeMenu();
  const menu = el('div', 'me-menu card');
  menu.setAttribute('role', 'menu');
  const head = el('div', 'me-menu-head');
  const avatar = el('span', 'avatar');
  paintAvatar(avatar, nick || '?', 1, photo);
  const who = el('span');
  who.append(el('strong', 'ellipsis', nick || 'Escolher nick'), account?.signedIn && account.username ? `@${account.username}` : 'sem conta');
  head.append(avatar, who);
  menu.append(head);
  const status = (label, hint, invisible) => {
    const item = el('button', 'me-menu-item');
    item.type = 'button';
    item.setAttribute('role', 'menuitemradio');
    item.setAttribute('aria-checked', String(isInvisible() === invisible));
    const text = el('span');
    text.append(label);
    if (hint) text.append(el('small', null, hint));
    item.append(el('span', `me-dot${invisible ? ' off' : ''}`), text);
    item.onclick = () => {
      setInvisible(invisible);
      closeMenu();
      queuePanel();
    };
    menu.append(item);
  };
  status('Online', '', false);
  status('Invisível', 'você vê os amigos, eles não te veem', true);
  menu.append(el('div', 'me-menu-sep'));
  const edit = el('button', 'me-menu-item', 'Editar perfil');
  edit.type = 'button';
  edit.onclick = () => {
    closeMenu();
    $('edit').click();
  };
  menu.append(edit);
  document.body.append(menu);
  const rect = anchor.getBoundingClientRect();
  menu.style.left = `${rect.left}px`;
  menu.style.top = `${rect.top - menu.offsetHeight - 8}px`;
  openMenu = menu;
}

// ---------- tudo junto ----------

function renderPanel() {
  panelQueued = false;
  if (!$('home-panel') || getComputedStyle($('home-panel')).display === 'none') return;
  const people = collectFriends();
  const calls = collectCalls(people, counts);
  renderRail();
  renderSide(people, calls);
  const picked = panelView === 'salas' && groups.find((g) => g.id === panelGroup);
  if (panelView === 'salas' && !picked) panelGroup = null; // left or deleted
  if (!picked) groupChat.close();
  $('home-panel').classList.toggle('group-mode', !!picked);
  $('home-panel').classList.toggle('no-members', !!picked && !showMembers);
  $('panel-head-note').hidden = !picked;
  $('panel-members-btn').hidden = !picked;
  $('panel-members-btn').setAttribute('aria-pressed', String(showMembers));
  const activeCh = picked ? pickGroupChannel(picked, panelChannel) : null;
  if (picked) panelChannel = activeCh.id;
  $('panel-title').textContent = panelView === 'amigos' ? 'Amigos' : activeCh ? activeCh.nome : 'Grupos';
  if (picked) $('panel-title-icon').replaceChildren(el('span', 'panel-title-hash', '#'));
  else $('panel-title-icon').innerHTML = panelView === 'amigos' ? PANEL_ICONS.friends : PANEL_ICONS.rooms; // fixed markup
  $('panel-tabs').hidden = panelView !== 'amigos';
  document.querySelectorAll('.panel-tab').forEach((b) => b.setAttribute('aria-selected', String(b.dataset.tab === panelTab)));
  if (panelView === 'amigos') renderFriendsView(people);
  else renderGroupsView();
  // On the right: the open group's members (Na call / Online / Offline), or "Ativo agora".
  if (picked) $('now-rooms').replaceChildren(...groupMemberNodes(panelDetail, panelNow));
  else renderNow(calls);
}

function queuePanel() {
  if (panelQueued) return;
  panelQueued = true;
  requestAnimationFrame(renderPanel);
}

window.addEventListener('lobby-changed', queuePanel);
window.addEventListener('groups-changed', queuePanel);
window.addEventListener('group-created', (e) => {
  panelView = 'salas';
  panelGroup = e.detail;
  queuePanel();
});
window.addEventListener('account-friends-changed', queuePanel);
window.addEventListener('friends-changed', queuePanel);
onAccountChange(queuePanel);
matchMedia('(max-width: 760px), (max-height: 500px) and (pointer: coarse)').addEventListener('change', queuePanel);

document.querySelectorAll('.panel-nav').forEach((b) => (b.onclick = () => {
  panelView = b.dataset.view;
  panelGroup = null;
  queuePanel();
}));
document.querySelectorAll('.panel-tab').forEach((b) => (b.onclick = () => {
  panelTab = b.dataset.tab;
  queuePanel();
}));
$('panel-search').oninput = () => {
  panelSearch = $('panel-search').value.trim().toLowerCase();
  queuePanel();
};
document.querySelector('.rail-logo').onclick = (e) => {
  if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  panelView = 'amigos';
  panelGroup = null;
  queuePanel();
};
$('rail-new').onclick = () => $('m-new').click(); // same "Nova sala" dialog as the phone
$('rail-paste').onclick = () => $('m-paste').click();
$('panel-me-settings').onclick = () => openSettings('perfil');
$('panel-me-face').onclick = () => $('edit').click();
$('panel-signin').onclick = () => location.assign(signInUrl());
$('panel-me-menu').onclick = () => (openMenu ? closeMenu() : meMenu($('panel-me-menu')));
$('panel-members-btn').onclick = () => {
  showMembers = !showMembers;
  queuePanel();
};
queuePanel();
