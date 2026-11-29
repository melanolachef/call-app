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
  dots: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="19" cy="12" r="1.2"/></svg>',
  search: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.2-4.2"/></svg>',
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

// Everyone you follow, by account or by code, in one shape.
function panelFriends() {
  const people = (accountFriends?.amigos ?? []).map((f) => ({
    key: `u${f.id}`, name: accountFriendName(f), sub: `@${f.username}`, account: f,
    state: f.sala ? 'call' : f.online ? 'online' : 'off', room: f.sala, count: f.pessoas, secs: f.desde, unread: f.nao_lidas || 0,
  }));
  if (friendsSupported) {
    for (const f of loadFriends()) {
      const seen = friendPresence[f.code];
      people.push({
        key: f.code, name: friendLabel(f), sub: formatFriendCode(f.code), code: f,
        state: seen ? 'call' : 'off', room: seen?.room, count: seen?.count, secs: seen?.secs, unread: 0,
      });
    }
  }
  const rank = { call: 0, online: 1, off: 2 };
  return people.sort((a, b) => rank[a.state] - rank[b.state] || a.name.localeCompare(b.name, 'pt-BR'));
}

// Rooms with people now: yours (counts) and wherever friends are.
function panelCalls(people) {
  const rooms = new Map();
  for (const r of orderedRooms()) if (counts[r.id] > 0) rooms.set(r.id, { id: r.id, count: counts[r.id], friends: [], secs: 0 });
  for (const p of people) {
    if (p.state !== 'call') continue;
    const room = rooms.get(p.room) ?? { id: p.room, count: p.count || 1, friends: [], secs: 0 };
    room.friends.push(p);
    room.count = Math.max(room.count, p.count || 1);
    room.secs = Math.max(room.secs, p.secs || 0);
    rooms.set(p.room, room);
  }
  return [...rooms.values()].sort((a, b) => b.friends.length - a.friends.length || b.count - a.count);
}

const matches = (text) => !panelSearch || text.toLowerCase().includes(panelSearch);

function face(person, cls = '') {
  const node = el('span', `avatar ${cls}`.trim());
  node.setAttribute('aria-hidden', 'true');
  node.textContent = initials(person.name);
  node.style.background = colorFor(person.key);
  return node;
}

function whoIsThere(room) {
  const names = room.friends.map((f) => f.name);
  const others = room.count - names.length;
  if (!names.length) return `${room.count} ${room.count === 1 ? 'pessoa' : 'pessoas'}`;
  return others > 0 ? `${names.slice(0, 2).join(', ')} e mais ${others + Math.max(0, names.length - 2)}` : names.join(', ');
}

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

// An open group in the side, like a Discord server's channels: its name
// (opens "Salas e pessoas"), TEXTO › #geral, SALAS DE VOZ with who is in each.
function renderGroupSide(g) {
  const head = el('button', 'gs-head');
  head.type = 'button';
  head.title = 'Convidar, salas e pessoas';
  head.append(el('span', null, g.nome));
  head.insertAdjacentHTML('beforeend', PANEL_ICONS.chevron); // fixed markup
  head.onclick = () => openGroup(g.id);
  const text = el('div', 'gs-title', 'Texto');
  const general = el('div', 'gs-row current');
  general.append(el('span', 'hash', '#'), el('span', 'name', 'geral'));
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
        li.append(face({ name: p.nick || 'Alguém', key: `m${p.membro}` }), el('span', 'ellipsis', p.nick || 'Alguém'));
        return li;
      }));
      nodes.push(people);
    }
    return nodes;
  });
  $('panel-group-side').replaceChildren(head, text, general, voice, ...rooms);
}

// ---------- amigos ----------

let openMenu = null;
function closeMenu() {
  openMenu?.remove();
  openMenu = null;
}
document.addEventListener('pointerdown', (e) => {
  if (openMenu && !openMenu.contains(e.target) && !e.target.closest('.friend-more, #panel-me-menu')) closeMenu();
});

function friendMenu(person, anchor) {
  closeMenu();
  const menu = el('div', 'panel-menu card');
  const item = (text, run, cls = '') => {
    const b = el('button', `panel-menu-item ${cls}`.trim(), text);
    b.type = 'button';
    b.onclick = () => {
      closeMenu();
      run();
    };
    menu.append(b);
  };
  if (person.account) {
    item('Mensagem', () => openDm(person.account));
    item('Desfazer amizade', () => {
      if (window.confirm(`Desfazer a amizade com ${person.name} (${person.sub})?`)) friendAction('DELETE', `/api/amigos/${person.account.id}`);
    }, 'danger');
  } else {
    item('Copiar código', () => copyText(formatFriendCode(person.code.code), 'Código copiado.'));
    item('Tirar dos amigos', () => {
      if (window.confirm(`Tirar ${person.name} dos seus amigos?`)) removeFriend(person.code.code);
    }, 'danger');
  }
  document.body.append(menu);
  const rect = anchor.getBoundingClientRect();
  menu.style.top = `${rect.bottom + 4}px`;
  menu.style.left = `${Math.max(8, rect.right - menu.offsetWidth)}px`;
  openMenu = menu;
}

function friendRowWide(person) {
  const row = el('li', `panel-friend ${person.state}`);
  const avatar = el('span', 'panel-face-wrap');
  avatar.append(face(person), el('span', `presence-dot ${person.state}`));
  const text = el('span', 'panel-friend-text');
  const top = el('span', 'panel-friend-top');
  top.append(el('strong', 'ellipsis', person.name), el('span', 'sub', person.sub));
  const status = el('span', `panel-friend-status ellipsis${person.state === 'call' ? ' call' : ''}`);
  if (person.state === 'call') {
    const where = groupOfRoom(person.room)?.room.nome ?? displayRoomName(person.room);
    status.append(`na call em ${where}`);
    if (person.live) status.append(' · ', el('span', 'live', 'compartilhando a tela'));
  } else {
    status.textContent = person.state === 'online' ? 'online' : 'offline';
  }
  text.append(top, status);
  row.append(avatar, text);
  if (person.account && person.unread) {
    const msg = el('button', 'btn small ghost panel-unread', 'Mensagem');
    msg.type = 'button';
    msg.append(el('span', 'badge', String(person.unread)));
    msg.onclick = () => openDm(person.account);
    row.append(msg);
  }
  if (person.state === 'call' && canJoinRoom(person.room)) {
    const join = el('a', 'btn small primary', 'Entrar na call');
    join.href = `/room/${person.room}`;
    row.append(join);
  }
  const more = el('button', 'icon-btn friend-more');
  more.type = 'button';
  more.innerHTML = PANEL_ICONS.dots; // fixed markup
  more.setAttribute('aria-label', `Mais opções para ${person.name}`);
  more.onclick = () => (openMenu ? closeMenu() : friendMenu(person, more));
  row.append(more);
  if (person.account) {
    row.classList.add('clickable');
    row.ondblclick = () => openDm(person.account);
  }
  return row;
}

function requestRowWide(f) {
  const person = { key: `u${f.id}`, name: accountFriendName(f) };
  const row = el('li', 'panel-friend request');
  const text = el('span', 'panel-friend-text');
  text.append(el('strong', 'ellipsis', person.name), el('span', 'panel-friend-status ellipsis', `@${f.username} quer ser seu amigo`));
  const yes = el('button', 'btn small primary', 'Aceitar');
  yes.onclick = () => friendAction('POST', `/api/amigos/${f.id}/aceitar`, null, `Agora você e ${person.name} são amigos.`);
  const no = el('button', 'btn small ghost', 'Recusar');
  no.onclick = () => friendAction('DELETE', `/api/amigos/${f.id}`);
  row.append(face(person), text, yes, no);
  return row;
}

function group(title, items) {
  if (!items.length) return [];
  return [el('h3', 'panel-group', `${title} — ${items.length}`), el('ul', 'panel-list', null)].map((node, i) => {
    if (i === 1) node.append(...items);
    return node;
  });
}

function listSearch() {
  const box = el('label', 'panel-list-search');
  box.innerHTML = PANEL_ICONS.search; // fixed markup
  const input = el('input');
  input.placeholder = 'Buscar';
  input.autocomplete = 'off';
  input.setAttribute('aria-label', 'Buscar amigo');
  input.value = $('panel-search').value;
  input.oninput = () => {
    $('panel-search').value = input.value;
    panelSearch = input.value.trim().toLowerCase();
    renderFriendsView(panelFriends(), true);
  };
  box.append(input);
  return box;
}

function renderFriendsView(people, typing = false) {
  if (panelTab === 'adicionar') return renderAddView();
  const visible = people.filter((p) => matches(p.name) || matches(p.sub));
  const requests = (accountFriends?.recebidos ?? []).filter((f) => matches(accountFriendName(f)) || matches(f.username));
  const online = visible.filter((p) => p.state !== 'off');
  const offline = visible.filter((p) => p.state === 'off');
  const body = [
    ...group('Pedidos', requests.map(requestRowWide)),
    ...group('Online', online.map(friendRowWide)),
    ...(panelTab === 'todos' ? group('Offline', offline.map(friendRowWide)) : []),
  ];
  if (!body.length) {
    const empty = el('div', 'panel-empty');
    empty.append(el('p', null, people.length
      ? (panelTab === 'online' && !panelSearch ? 'Nenhum amigo online agora.' : 'Ninguém com esse nome.')
      : 'Ainda sem amigos por aqui. Adicione pelo @usuário ou mande o seu código.'));
    const add = el('button', 'btn small primary', 'Adicionar amigo');
    add.onclick = () => {
      panelTab = 'adicionar';
      queuePanel();
    };
    empty.append(add);
    body.push(empty);
  }
  // While typing in the list's own search, keep that field (and its focus).
  const search = typing ? $('panel-body').querySelector('.panel-list-search') : null;
  $('panel-body').replaceChildren(search ?? listSearch(), ...body);
  if (search) search.querySelector('input').focus();
}

// "Adicionar amigo": an @usuário (accounts) or a code (no account), and yours
// to pass on.
function copyCard(label, value, copy) {
  const card = el('div', 'add-card');
  const text = el('span');
  text.append(label, el('strong', 'mono', value));
  const button = el('button', 'btn small ghost', 'Copiar');
  button.type = 'button';
  button.onclick = copy;
  card.append(text, button);
  return card;
}

function renderAddView() {
  const view = el('div', 'add-view');
  const head = el('div');
  head.append(el('h2', null, 'Adicionar amigo'), el('p', null, account?.signedIn
    ? 'Digite o @usuário de quem tem conta, ou o código de quem usa sem conta.'
    : 'Cole o código do seu amigo (quem tem conta você adiciona pelo @usuário, entrando com o Google).'));
  const form = el('form', 'add-form');
  const input = el('input', 'mono');
  input.placeholder = account?.signedIn ? '@usuario ou XXXX-XXXX' : 'XXXX-XXXX';
  input.autocomplete = 'off';
  input.setAttribute('aria-label', 'Usuário ou código do amigo');
  const go = el('button', 'btn accent', 'Adicionar');
  form.append(input, go);
  form.onsubmit = async (e) => {
    e.preventDefault();
    const value = input.value.trim();
    if (!value) return;
    const code = parseFriendInput(value);
    if (code) {
      const result = await addFriend(code.code, code.name);
      toast({ self: 'Esse é o seu próprio código.', exists: 'Já está nos seus amigos.', full: 'Limite de amigos atingido.', added: 'Amigo adicionado.' }[result]);
      if (result === 'added' || result === 'exists') input.value = '';
      return;
    }
    if (!account?.signedIn) {
      toast('Esse código não parece certo. São 8 letras e números, como 7K3F-9X2A.');
      return;
    }
    const data = await friendAction('POST', '/api/amigos', { username: value.replace(/^@/, '') });
    if (data) {
      toast(data.relacao === 'amigo' ? 'Agora vocês são amigos.' : `Pedido enviado para ${value.startsWith('@') ? value : `@${value}`}.`);
      input.value = '';
    }
  };
  head.append(form);
  view.append(head, el('div', 'add-sep'));

  const share = el('div');
  share.append(el('h3', null, 'Passe o seu para a galera'), el('p', null, 'Quem tiver um dos dois consegue te adicionar.'));
  const cards = el('div', 'add-cards');
  if (account?.signedIn && account.username) {
    cards.append(copyCard('Seu @usuário', `@${account.username}`, () => copyText(friendLinkFor(account.username), 'Link copiado. Quem abrir pode te mandar um pedido.')));
  }
  if (friendsSupported) {
    const card = copyCard('Seu código', '…', async () => copyText(await friendLink(), 'Link do seu código copiado. Mande para os amigos.'));
    myFriendCode().then((c) => { card.querySelector('strong').textContent = formatFriendCode(c); });
    cards.append(card);
  }
  share.append(cards);
  view.append(share);

  if (friendsSupported) {
    const other = el('div', 'add-row');
    const text = el('div');
    text.append(el('h3', null, 'Usar em outro aparelho'), el('p', null, 'Leve o mesmo código e os mesmos amigos para o celular ou outro PC.'));
    const copy = el('button', 'btn small ghost', 'Copiar para outro aparelho');
    copy.type = 'button';
    copy.onclick = () => copyText(exportFriends(), 'Copiado. Cole no outro aparelho, em Amigos › Usar em outro aparelho.');
    other.append(text, copy);
    view.append(el('div', 'add-sep'), other);
  }
  $('panel-body').replaceChildren(view);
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
      li.append(face({ name: p.nick || 'Alguém', key: String(p.membro ?? p.nick) }, 'small'), el('span', 'ellipsis', p.nick || 'Alguém'));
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
    groupChat.open(one);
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
  const cards = calls.slice(0, 6).map((room) => {
    const card = el('div', 'now-card');
    const inGroup = groupOfRoom(room.id);
    if (inGroup) {
      const g = el('span', 'now-card-group');
      const icon = el('span', 'avatar');
      paintGroupIcon(icon, inGroup.group);
      g.append(icon, el('span', 'ellipsis', inGroup.group.nome));
      card.append(g);
    }
    const name = el('span', 'now-card-room');
    name.innerHTML = PANEL_ICONS.voice; // fixed markup
    name.append(el('span', 'ellipsis', inGroup?.room.nome ?? displayRoomName(room.id)));
    const who = el('span', 'now-card-who');
    const faces = el('span', 'panel-faces');
    faces.append(...room.friends.slice(0, 3).map((f) => face(f)));
    who.append(faces, el('span', 'ellipsis', whoIsThere(room)));
    card.append(name, who);
    const live = room.friends.find((f) => f.live);
    if (live) card.append(el('span', 'now-card-live', `${live.name} está compartilhando a tela`));
    if (canJoinRoom(room.id)) {
      const join = el('a', 'now-card-join', 'Entrar na call');
      join.href = `/room/${room.id}`;
      card.append(join);
    }
    return card;
  });
  if (!cards.length) {
    const empty = el('div', 'now-empty');
    empty.append(el('strong', null, 'Tudo quieto por enquanto'), el('p', null, 'Quando um amigo entrar numa call, ela aparece aqui.'));
    if (!groups.length) {
      const create = el('button', 'btn small', 'Novo grupo');
      create.onclick = () => $('rail-new').click();
      empty.append(create);
    }
    cards.push(empty);
  }
  $('now-rooms').replaceChildren(...cards);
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
  const people = panelFriends();
  const calls = panelCalls(people);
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
  $('panel-title').textContent = panelView === 'amigos' ? 'Amigos' : picked ? 'geral' : 'Grupos';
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
