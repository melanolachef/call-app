'use strict';

// Friends without accounts (#132): each browser keeps a random secret, and
// its friend code ("7K3F-9X2A") is derived from it by SHA-256, as the server
// does (src/presence.rs). You give your code to whoever may see where you
// are; you add theirs to see where they are. While you are in a room (and
// not invisible), the room tells the server "the owner of this secret is
// here"; the server keeps that in memory only, while you are connected.
//
// The code lives in this browser: the Windows app and the phone have their
// own storage, so "Levar para outro aparelho" copies the secret and the
// friend list as one text to paste there.

const FRIEND_ALPHABET = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
// SHA-256 in the page needs a secure context (https or localhost).
const friendsSupported = !!globalThis.crypto?.subtle;
const FRIENDS_MAX = 64;
const FRIEND_NAME_MAX = 24;

function friendSecret() {
  let secret = load('friendSecret');
  if (!/^[0-9a-f]{64}$/.test(secret)) {
    const bytes = crypto.getRandomValues(new Uint8Array(32));
    secret = [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
    save('friendSecret', secret);
  }
  return secret;
}

// The first 40 bits of SHA-256(secret) in base32: same as the server.
async function codeOfSecret(secret) {
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(secret)));
  let bits = 0n;
  for (const byte of hash.slice(0, 5)) bits = (bits << 8n) | BigInt(byte);
  let code = '';
  for (let i = 7; i >= 0; i--) code += FRIEND_ALPHABET[Number((bits >> BigInt(i * 5)) & 31n)];
  return code;
}

const myFriendCode = () => codeOfSecret(friendSecret());

function normalizeFriendCode(text) {
  const code = String(text).toUpperCase().replace(/[^0-9A-Z]/g, '');
  return code.length === 8 && [...code].every((c) => FRIEND_ALPHABET.includes(c)) ? code : null;
}

const formatFriendCode = (code) => `${code.slice(0, 4)}-${code.slice(4)}`;

// A pasted code, or a friend link (".../?amigo=7K3F9X2A&nome=Rafa").
function parseFriendInput(text) {
  const value = String(text).trim();
  try {
    const url = new URL(value);
    const code = normalizeFriendCode(url.searchParams.get('amigo') || '');
    if (code) return { code, name: url.searchParams.get('nome') || '' };
  } catch { /* not a link */ }
  const code = normalizeFriendCode(value);
  return code ? { code, name: '' } : null;
}

function cleanFriendName(name) {
  return String(name || '').replace(/\s+/g, ' ').trim().slice(0, FRIEND_NAME_MAX);
}

function loadFriends() {
  try {
    const list = JSON.parse(load('friends') || '[]');
    return Array.isArray(list)
      ? list.filter((f) => f && normalizeFriendCode(f.code)).map((f) => ({ code: f.code, name: cleanFriendName(f.name), at: Number(f.at) || 0 }))
      : [];
  } catch {
    return [];
  }
}

function saveFriends(list) {
  save('friends', list.length ? JSON.stringify(list.slice(0, FRIENDS_MAX)) : '');
  window.dispatchEvent(new Event('friends-changed'));
}

async function addFriend(code, name) {
  if (code === await myFriendCode()) return 'self';
  const list = loadFriends();
  const existing = list.find((f) => f.code === code);
  if (existing) {
    if (name && !existing.name) existing.name = cleanFriendName(name);
    saveFriends(list);
    return 'exists';
  }
  if (list.length >= FRIENDS_MAX) return 'full';
  saveFriends([...list, { code, name: cleanFriendName(name), at: Date.now() }]);
  return 'added';
}

function removeFriend(code) {
  saveFriends(loadFriends().filter((f) => f.code !== code));
}

const isInvisible = () => load('invisible') === '1';
function setInvisible(on) {
  save('invisible', on ? '1' : '');
  window.dispatchEvent(new Event('friends-changed'));
}

// { CODE: { nick, room, count, secs } | null }, or null when offline.
async function fetchFriendPresence(codes) {
  if (!codes.length) return {};
  try {
    const res = await fetch(`/api/friends?codes=${codes.join(',')}`, { cache: 'no-store' });
    return res.ok ? await res.json() : null;
  } catch {
    return null;
  }
}

async function friendLink() {
  const params = new URLSearchParams({ amigo: await myFriendCode() });
  const nick = cleanFriendName(load('nick'));
  if (nick) params.set('nome', nick);
  return `${location.origin}/?${params}`;
}

// "há 12 min", "há 1 h" for how long a friend has been in their room.
function friendSince(secs) {
  const minutes = Math.floor(secs / 60);
  if (minutes < 1) return 'agora';
  if (minutes < 60) return `há ${minutes} min`;
  return `há ${Math.floor(minutes / 60)} h`;
}

// Carrying your code and friends to another device (app, phone): one text.
function exportFriends() {
  const data = JSON.stringify({ s: friendSecret(), f: loadFriends() });
  return `CPX-AMIGOS:${btoa(unescape(encodeURIComponent(data)))}`;
}

async function importFriends(text) {
  const value = String(text).trim();
  if (!value.startsWith('CPX-AMIGOS:')) return false;
  let data;
  try {
    data = JSON.parse(decodeURIComponent(escape(atob(value.slice('CPX-AMIGOS:'.length)))));
  } catch {
    return false;
  }
  if (!/^[0-9a-f]{64}$/.test(data?.s)) return false;
  save('friendSecret', data.s);
  const mine = await myFriendCode();
  const merged = loadFriends();
  for (const f of Array.isArray(data.f) ? data.f : []) {
    const code = normalizeFriendCode(f?.code);
    if (code && code !== mine && !merged.some((m) => m.code === code)) merged.push({ code, name: cleanFriendName(f.name), at: Number(f.at) || Date.now() });
  }
  saveFriends(merged);
  return true;
}

// ---------- caixa "Amigos": seu código, adicionar, invisível, outro aparelho ----------

document.body.insertAdjacentHTML('beforeend', `
  <dialog id="friends-dialog" aria-labelledby="fd-title">
    <form method="dialog" class="dialog-body">
      <div class="heading">
        <h2 id="fd-title">Amigos</h2>
        <span class="muted">Seus amigos veem em que sala você está. Ninguém mais.</span>
      </div>
      <div class="fd-account" id="fd-account" hidden>
        <div id="fd-acc-out">
          <p class="muted fd-note">Com uma conta, seus amigos te acham pelo @usuário em qualquer aparelho.</p>
          <a class="btn small" id="fd-signin" href="/auth/google">Entrar com Google</a>
        </div>
        <div id="fd-acc-noname" hidden>
          <p class="muted fd-note">Escolha seu @usuário para adicionar amigos.</p>
          <button type="button" class="btn small" id="fd-pick">Escolher @usuário</button>
        </div>
        <div class="fd-acc-in" id="fd-acc-in" hidden>
          <label class="field"><span class="muted">Adicionar por @usuário</span>
            <span class="fd-search"><span aria-hidden="true">@</span><input id="fd-user" autocomplete="off" autocapitalize="none" spellcheck="false" maxlength="21" placeholder="usuario" aria-label="@usuário do amigo"></span></label>
          <div class="fd-found" id="fd-found" role="status" hidden></div>
          <div class="field">
            <span class="muted">Seu link de amizade</span>
            <div class="fd-code"><span class="mono ellipsis" id="fd-mylink"></span><button type="button" class="btn small ghost" id="fd-copy-user">Copiar</button></div>
          </div>
          <div class="fd-list" id="fd-friends"></div>
          <div class="fd-list" id="fd-received"></div>
          <div class="fd-list" id="fd-sent"></div>
        </div>
      </div>
      <label class="switch-row">Invisível (amigos não veem onde você está)<input type="checkbox" role="switch" id="fd-invisible"></label>
      <details class="fd-codes" id="fd-codes" open>
        <summary>Código de amigo (sem conta)</summary>
      <div class="field">
        <span class="muted">Seu código</span>
        <div class="fd-code"><strong class="mono" id="fd-code"></strong><button type="button" class="btn small ghost" id="fd-copy">Copiar link</button></div>
      </div>
      <label class="field"><span class="muted">Adicionar amigo (código ou link)</span>
        <input id="fd-add-code" autocomplete="off" placeholder="7K3F-9X2A" maxlength="200"></label>
      <label class="field"><span class="muted">Nome (opcional)</span>
        <input id="fd-add-name" autocomplete="off" maxlength="24" placeholder="Como ele aparece para você"></label>
      <button type="button" class="btn" id="fd-add">Adicionar</button>
      <details class="fd-transfer">
        <summary>Usar em outro aparelho (app, celular)</summary>
        <p class="muted">O app e cada navegador guardam o código separado. Copie aqui e cole no outro aparelho para usar o mesmo código e a mesma lista de amigos. Não mande para ninguém: quem tiver isso aparece como você.</p>
        <div class="actions">
          <button type="button" class="btn small ghost" id="fd-export">Copiar para outro aparelho</button>
        </div>
        <input id="fd-import" autocomplete="off" placeholder="Colar o texto do outro aparelho">
        <button type="button" class="btn small" id="fd-import-btn">Usar este</button>
      </details>
      </details>
      <button class="btn primary">Pronto</button>
    </form>
  </dialog>`);

async function copyText(text, done) {
  try {
    await navigator.clipboard.writeText(text);
    toast(done);
  } catch {
    window.prompt('Copie:', text); // clipboard needs HTTPS
  }
}

async function openFriendsDialog(prefill) {
  renderAccountFriendsDialog();
  $('fd-user').value = prefill?.username || '';
  $('fd-found').hidden = true;
  if (prefill?.username) lookupUser();
  $('fd-code').textContent = formatFriendCode(await myFriendCode());
  $('fd-invisible').checked = isInvisible();
  $('fd-add-code').value = prefill?.code ? formatFriendCode(prefill.code) : '';
  $('fd-add-name').value = prefill?.name || '';
  $('fd-import').value = '';
  $('friends-dialog').showModal();
}

$('fd-copy').onclick = async () => copyText(await friendLink(), 'Link do seu código copiado. Mande para os amigos.');
$('fd-invisible').onchange = () => setInvisible($('fd-invisible').checked);
$('fd-add').onclick = async () => {
  const parsed = parseFriendInput($('fd-add-code').value);
  if (!parsed) {
    toast('Esse código não parece certo. São 8 letras e números, como 7K3F-9X2A.');
    return;
  }
  const result = await addFriend(parsed.code, $('fd-add-name').value || parsed.name);
  toast({ self: 'Esse é o seu próprio código.', exists: 'Já está nos seus amigos.', full: 'Limite de amigos atingido.', added: 'Amigo adicionado.' }[result]);
  if (result === 'added' || result === 'exists') {
    $('fd-add-code').value = '';
    $('fd-add-name').value = '';
  }
};
$('fd-export').onclick = () => copyText(exportFriends(), 'Copiado. Cole no outro aparelho, em Amigos › Usar em outro aparelho.');
$('fd-import-btn').onclick = async () => {
  if (!window.confirm('Usar o código e os amigos do outro aparelho neste aqui? O código atual deste aparelho deixa de valer.')) return;
  if (await importFriends($('fd-import').value)) {
    $('fd-code').textContent = formatFriendCode(await myFriendCode());
    $('fd-import').value = '';
    toast('Pronto: este aparelho usa o mesmo código e amigos.');
  } else {
    toast('Esse texto não veio de "Copiar para outro aparelho".');
  }
};

// ---------- amigos com conta (@usuário, #157) ----------

// { amigos: [{ id, username, nick, sala?, pessoas?, desde? }], recebidos, enviados },
// or null while signed out / accounts off.
let accountFriends = null;

const accountFriendName = (f) => f.nick || `@${f.username}`;

async function loadAccountFriends() {
  if (!account?.signedIn) {
    accountFriends = null;
  } else {
    try {
      const res = await fetch('/api/amigos', { cache: 'no-store' });
      if (res.ok) accountFriends = await res.json();
      else if (res.status === 401) accountFriends = null;
    } catch { /* offline: keep the last list */ }
  }
  renderAccountFriendsDialog();
  window.dispatchEvent(new Event('account-friends-changed'));
  return accountFriends;
}
onAccountChange(() => loadAccountFriends());

function friendLinkFor(username) {
  return `${location.origin}/?u=${username}`;
}

function friendRow(f, ...buttons) {
  const row = el('div', 'fd-person');
  const face = el('span', 'avatar');
  face.textContent = initials(accountFriendName(f));
  face.style.background = colorFor(`u${f.id}`);
  const text = el('span', 'fd-person-text');
  text.append(el('strong', 'ellipsis', accountFriendName(f)), el('span', 'muted ellipsis', `@${f.username}`));
  row.append(face, text, ...buttons);
  return row;
}

function actionButton(label, cls, onClick) {
  const button = el('button', `btn small ${cls}`, label);
  button.type = 'button';
  if (onClick) button.onclick = onClick;
  else button.disabled = true;
  return button;
}

async function friendAction(method, path, body, done) {
  const { ok, data } = await accountRequest(method, path, body);
  if (!ok) {
    toast(data.error || 'Não deu agora. Tente de novo.');
    return false;
  }
  if (done) toast(done);
  await loadAccountFriends();
  return data;
}

function renderAccountFriendsDialog() {
  const box = $('fd-account');
  if (!box) return;
  box.hidden = !account;
  if (!account) return;
  const named = account.signedIn && !!account.username;
  $('fd-acc-out').hidden = account.signedIn;
  $('fd-acc-noname').hidden = !account.signedIn || named;
  $('fd-acc-in').hidden = !named;
  // With an account, the codes are the old way: tucked away but still there.
  $('fd-codes').open = !named;
  if (!named) return;
  $('fd-mylink').textContent = friendLinkFor(account.username).replace(/^https?:\/\//, '');
  const friends = accountFriends?.amigos ?? [];
  $('fd-friends').replaceChildren(...(friends.length ? [el('span', 'muted fd-list-title', 'Seus amigos')] : []),
    ...friends.map((f) => {
      const button = actionButton('Mensagem', 'ghost', () => {
        $('friends-dialog').close();
        openDm(f);
      });
      if (f.nao_lidas) button.append(el('span', 'badge dm-badge', String(f.nao_lidas)));
      return friendRow(f, button);
    }));
  const received = accountFriends?.recebidos ?? [];
  const sent = accountFriends?.enviados ?? [];
  $('fd-received').replaceChildren(...(received.length ? [el('span', 'muted fd-list-title', 'Pedidos recebidos')] : []),
    ...received.map((f) => friendRow(f,
      actionButton('Aceitar', 'primary', () => friendAction('POST', `/api/amigos/${f.id}/aceitar`, null, `Agora você e ${accountFriendName(f)} são amigos.`)),
      actionButton('Recusar', 'ghost', () => friendAction('DELETE', `/api/amigos/${f.id}`)))));
  $('fd-sent').replaceChildren(...(sent.length ? [el('span', 'muted fd-list-title', 'Pedidos enviados')] : []),
    ...sent.map((f) => friendRow(f, actionButton('Cancelar', 'ghost', () => friendAction('DELETE', `/api/amigos/${f.id}`)))));
}

// Exact @username only: the server never lists or completes names.
let lookupTimer = null;
let lookupSeq = 0;
async function lookupUser() {
  const name = $('fd-user').value.trim().replace(/^@/, '').toLowerCase();
  const found = $('fd-found');
  if (!/^[a-z][a-z0-9_]{2,19}$/.test(name)) {
    found.hidden = true;
    return;
  }
  const seq = ++lookupSeq;
  let res;
  try {
    res = await fetch(`/api/usuarios/${name}`, { cache: 'no-store' });
  } catch {
    return;
  }
  if (seq !== lookupSeq) return; // typed more meanwhile
  found.hidden = false;
  if (!res.ok) {
    found.replaceChildren(el('span', 'muted', res.status === 404 ? 'Ninguém com esse @usuário.' : 'Não deu para procurar agora.'));
    return;
  }
  const user = await res.json();
  const ask = async () => {
    const data = await friendAction('POST', '/api/amigos', { username: user.username });
    if (data) toast(data.relacao === 'amigo' ? `Agora você e ${accountFriendName(user)} são amigos.` : `Pedido enviado para @${user.username}.`);
    lookupUser();
  };
  const button = {
    nenhuma: actionButton('Mandar pedido', 'primary', ask),
    recebido: actionButton('Aceitar', 'primary', ask),
    enviado: actionButton('Pedido enviado', 'ghost'),
    amigo: actionButton('Já são amigos', 'ghost'),
    voce: actionButton('É você', 'ghost'),
  }[user.relacao] ?? actionButton('Mandar pedido', 'primary', ask);
  found.replaceChildren(friendRow(user, button));
}
$('fd-user').oninput = () => {
  clearTimeout(lookupTimer);
  lookupTimer = setTimeout(lookupUser, 350);
};
$('fd-user').onkeydown = (e) => {
  if (e.key === 'Enter') {
    e.preventDefault(); // the dialog's form would close
    clearTimeout(lookupTimer);
    lookupUser();
  }
};
$('fd-copy-user').onclick = () => copyText(friendLinkFor(account.username), 'Link copiado. Quem abrir pode te mandar um pedido.');
$('fd-signin').onclick = (e) => {
  e.preventDefault();
  location.assign(signInUrl());
};
$('fd-pick').onclick = () => {
  $('friends-dialog').close();
  openUsernameDialog();
};

// ---------- online (#158) ----------

// While this page is open (lobby, the Windows app) and you're signed in and
// not invisible, a quiet connection tells the server you're around, so
// friends see "online". It carries nothing; closing it is going away.
let onlineSocket = null;
let onlineRetry = 0;
let onlineTimer = null;

function syncOnline() {
  const want = !!account?.signedIn && !isInvisible();
  if (want && !onlineSocket) {
    const socket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws/presenca`);
    onlineSocket = socket;
    socket.onopen = () => (onlineRetry = 0);
    socket.onmessage = (e) => {
      let msg;
      try {
        msg = JSON.parse(e.data);
      } catch {
        return;
      }
      if (msg?.type === 'dm') receiveDm(msg);
    };
    socket.onclose = () => {
      if (onlineSocket !== socket) return; // closed on purpose
      onlineSocket = null;
      clearTimeout(onlineTimer);
      onlineRetry = Math.min(onlineRetry + 1, 6);
      onlineTimer = setTimeout(syncOnline, 1000 * 2 ** onlineRetry); // 2 s up to ~1 min
    };
  } else if (!want && onlineSocket) {
    const socket = onlineSocket;
    onlineSocket = null;
    socket.close();
  }
}

// ---------- mensagens diretas (#180) ----------

// Between friends with an account, kept on the server for 30 days. They
// arrive right away while a page holds /ws/presenca (the lobby); otherwise
// the 15 s refresh of the friends list brings the unread count.

document.body.insertAdjacentHTML('beforeend', `
  <dialog id="dm-dialog" class="dm-dialog" aria-labelledby="dm-name">
    <div class="dm-head">
      <span class="avatar" id="dm-face" aria-hidden="true"></span>
      <span class="dm-who"><strong class="ellipsis" id="dm-name"></strong><span class="muted ellipsis" id="dm-user"></span></span>
      <button type="button" class="btn small ghost" id="dm-report">Denunciar</button>
      <button type="button" class="btn small ghost" id="dm-delete">Apagar conversa</button>
      <button type="button" class="icon-btn" id="dm-close" aria-label="Fechar"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6L6 18M6 6l12 12"/></svg></button>
    </div>
    <ol class="dm-list" id="dm-list" aria-live="polite"></ol>
    <form class="dm-form" id="dm-form">
      <input id="dm-input" maxlength="2000" autocomplete="off" placeholder="Mensagem" aria-label="Mensagem">
      <button class="btn small primary">Enviar</button>
    </form>
    <p class="muted dm-note">As mensagens ficam guardadas por 30 dias. "Apagar conversa" apaga para os dois.</p>
  </dialog>`);

let dmWith = null; // the friend whose conversation is open
let lastUnread = null;

const DM_GROUP_GAP = 5 * 60; // same person within 5 min: no new photo and name

function dmTime(seconds) {
  return new Date(seconds * 1000).toLocaleString('pt-BR', { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' });
}

// "Hoje", "Ontem" or "27 de novembro" (with the year when it isn't this one).
function dmDay(seconds) {
  const at = new Date(seconds * 1000);
  const today = new Date();
  const yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1);
  if (at.toDateString() === today.toDateString()) return 'Hoje';
  if (at.toDateString() === yesterday.toDateString()) return 'Ontem';
  return at.toLocaleDateString('pt-BR', { day: 'numeric', month: 'long', ...(at.getFullYear() === today.getFullYear() ? {} : { year: 'numeric' }) });
}

// Like the room's chat: the first message of a run has the photo, the name and
// the time; the next ones from the same person only the text (time on hover),
// and a line marks each new day. `prev` is the message just above, if any.
function dmItems(m, prev) {
  const mine = m.de === account?.id;
  const who = mine ? (account?.nick || 'Você') : accountFriendName(dmWith);
  const nodes = [];
  const newDay = !prev || new Date(prev.em * 1000).toDateString() !== new Date(m.em * 1000).toDateString();
  if (newDay) nodes.push(el('li', 'dm-day', dmDay(m.em)));
  const cont = !newDay && prev.de === m.de && m.em - prev.em < DM_GROUP_GAP;
  const li = el('li', `dm-msg${mine ? ' mine' : ''}${cont ? ' cont' : ''}`);
  const face = el('span', 'avatar');
  face.setAttribute('aria-hidden', 'true');
  face.textContent = initials(who);
  face.style.background = colorFor(`u${m.de}`);
  const time = new Date(m.em * 1000).toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit' });
  const head = el('span', 'dm-msg-head'); // kept while "cont" (hidden): the report reads it
  head.append(el('strong', null, who), el('span', 'dm-msg-time', time));
  const side = el('span', 'dm-side-time', time);
  side.setAttribute('aria-hidden', 'true');
  const text = el('p', 'dm-msg-text');
  text.append(linkify(m.texto));
  li.append(face, side, head, text);
  li.title = dmTime(m.em);
  li.dataset.id = String(m.id);
  li.dataset.de = String(m.de);
  li.dataset.em = String(m.em);
  nodes.push(li);
  return nodes;
}

function dmItemsFor(messages) {
  return messages.flatMap((m, i) => dmItems(m, messages[i - 1]));
}

function appendDm(m) {
  const list = $('dm-list');
  if (list.querySelector(`[data-id="${m.id}"]`)) return; // sent here and echoed back
  const last = [...list.querySelectorAll('.dm-msg')].pop();
  list.append(...dmItems(m, last && { de: Number(last.dataset.de), em: Number(last.dataset.em) }));
  list.scrollTop = list.scrollHeight;
}

async function openDm(friend) {
  dmWith = friend;
  const face = $('dm-face');
  face.textContent = initials(accountFriendName(friend));
  face.style.background = colorFor(`u${friend.id}`);
  $('dm-name').textContent = accountFriendName(friend);
  $('dm-user').textContent = `@${friend.username}`;
  $('dm-list').replaceChildren(el('li', 'muted dm-empty', 'Carregando…'));
  if (!$('dm-dialog').open) $('dm-dialog').showModal();
  const { ok, data } = await accountRequest('GET', `/api/mensagens/${friend.id}`);
  if (dmWith !== friend) return;
  const list = ok ? data.mensagens : [];
  $('dm-list').replaceChildren(...(list.length ? dmItemsFor(list) : [el('li', 'muted dm-empty', ok ? 'Nenhuma mensagem ainda. Diga oi!' : 'Não deu para carregar agora.')]));
  $('dm-list').scrollTop = $('dm-list').scrollHeight;
  $('dm-input').focus();
  loadAccountFriends(); // the unread count went to zero
}

function receiveDm(msg) {
  const other = msg.de === account?.id ? msg.para : msg.de;
  if (msg.de !== account?.id) {
    const from = accountFriends?.amigos?.find((f) => f.id === msg.de);
    desktopNotify(`Mensagem de ${from ? accountFriendName(from) : 'um amigo'}`, msg.texto); // the app, while you look elsewhere
  }
  if ($('dm-dialog').open && dmWith?.id === other) {
    $('dm-list').querySelector('.dm-empty')?.remove();
    appendDm({ id: msg.id, de: msg.de, texto: msg.texto, em: msg.em });
    if (msg.de !== account?.id) accountRequest('GET', `/api/mensagens/${other}`); // marks it read
    return;
  }
  if (msg.de === account?.id) return;
  const friend = accountFriends?.amigos?.find((f) => f.id === msg.de);
  toast(`Mensagem de ${friend ? accountFriendName(friend) : 'um amigo'}: ${msg.texto.slice(0, 60)}`, 5000);
  loadAccountFriends();
}

// The 15 s refresh brings unread counts: say so when something new arrives
// (pages without the live connection, like a room).
window.addEventListener('account-friends-changed', () => {
  const total = (accountFriends?.amigos ?? []).reduce((sum, f) => sum + (f.nao_lidas || 0), 0);
  if (lastUnread !== null && total > lastUnread && !$('dm-dialog').open && !onlineSocket) {
    const from = accountFriends.amigos.find((f) => f.nao_lidas);
    toast(`Nova mensagem de ${from ? accountFriendName(from) : 'um amigo'}. Abra em Amigos.`, 5000);
  }
  lastUnread = total;
});

$('dm-form').onsubmit = async (e) => {
  e.preventDefault();
  const text = $('dm-input').value.trim();
  if (!text || !dmWith) return;
  $('dm-input').value = '';
  const { ok, data } = await accountRequest('POST', `/api/mensagens/${dmWith.id}`, { texto: text });
  if (!ok) {
    $('dm-input').value = text;
    toast(data.error || 'Não deu para mandar agora.');
    return;
  }
  $('dm-list').querySelector('.dm-empty')?.remove();
  appendDm(data);
  loadAccountFriends();
};
$('dm-close').onclick = () => $('dm-dialog').close();
$('dm-dialog').onclose = () => (dmWith = null);
$('dm-delete').onclick = async () => {
  if (!dmWith || !window.confirm(`Apagar a conversa com ${accountFriendName(dmWith)}? Some para os dois e não dá para desfazer.`)) return;
  const { ok } = await accountRequest('DELETE', `/api/mensagens/${dmWith.id}`);
  if (!ok) return toast('Não deu para apagar agora.');
  $('dm-list').replaceChildren(el('li', 'muted dm-empty', 'Conversa apagada.'));
};
$('dm-report').onclick = () => {
  if (!dmWith) return;
  const lines = [...$('dm-list').querySelectorAll('.dm-msg')].slice(-15).map((li) =>
    `[${dmTime(Number(li.dataset.em))}] ${li.querySelector('strong').textContent}: ${li.querySelector('.dm-msg-text').textContent}`);
  const body = [
    `Denúncia de conversa com ${accountFriendName(dmWith)} (@${dmWith.username})`,
    `Quem denuncia: @${account?.username || '?'}`,
    '',
    'Últimas mensagens:',
    ...lines,
    '',
    'O que aconteceu:',
  ].join('\n');
  location.href = `mailto:cpxcallcontato@gmail.com?subject=${encodeURIComponent(`Denúncia de mensagem: @${dmWith.username}`)}&body=${encodeURIComponent(body)}`;
  toast('Abrimos o seu e-mail com a denúncia. Você também pode desfazer a amizade: aí ele não manda mais mensagens.', 7000);
};

// ---------- painel de amigos e "Ativo agora" (painel.js e sala-larga.js) ----------

let friendPresence = {}; // code -> { nick, room, count, secs } | null

// Name shown for a code friend: what you called them, else the code.
function friendLabel(friend) {
  return friend.name || formatFriendCode(friend.code);
}

const FRIENDS_ICONS = {
  dots: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="19" cy="12" r="1.2"/></svg>',
  search: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.2-4.2"/></svg>',
  voice: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/></svg>',
};

// Everyone you follow, by account or by code, in one sorted list.
function collectFriends() {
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

// Rooms with people now: yours (roomCounts) and wherever friends are.
function collectCalls(people, roomCounts) {
  const rooms = new Map();
  for (const r of orderedRooms()) if (roomCounts[r.id] > 0) rooms.set(r.id, { id: r.id, count: roomCounts[r.id], friends: [], secs: 0 });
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

function friendFaceNode(person, cls = '') {
  const node = el('span', `avatar ${cls}`.trim());
  node.setAttribute('aria-hidden', 'true');
  node.textContent = initials(person.name);
  node.style.background = colorFor(person.key);
  return node;
}

function whoIsInCall(room) {
  const names = room.friends.map((f) => f.name);
  const others = room.count - names.length;
  if (!names.length) return `${room.count} ${room.count === 1 ? 'pessoa' : 'pessoas'}`;
  return others > 0 ? `${names.slice(0, 2).join(', ')} e mais ${others + Math.max(0, names.length - 2)}` : names.join(', ');
}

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

function friendRowWide(person, opts = {}) {
  const row = el('li', `panel-friend ${person.state}`);
  const avatar = el('span', 'panel-face-wrap');
  avatar.append(friendFaceNode(person), el('span', `presence-dot ${person.state}`));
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
    if (opts.currentRoomId && person.room === opts.currentRoomId) {
      const back = el('button', 'btn small ghost', 'Ver call');
      back.type = 'button';
      back.onclick = () => opts.onBackToCall?.();
      row.append(back);
    } else {
      const join = el('a', 'btn small primary', 'Entrar na call');
      join.href = `/room/${person.room}`;
      if (opts.onSwitchRoom) {
        join.onclick = (e) => {
          if (!opts.onSwitchRoom()) e.preventDefault();
        };
      }
      row.append(join);
    }
  }
  const more = el('button', 'icon-btn friend-more');
  more.type = 'button';
  more.innerHTML = FRIENDS_ICONS.dots; // fixed markup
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
  row.append(friendFaceNode(person), text, yes, no);
  return row;
}

function friendSection(title, items) {
  if (!items.length) return [];
  const ul = el('ul', 'panel-list');
  ul.append(...items);
  return [el('h3', 'panel-group', `${title} — ${items.length}`), ul];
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

function buildAddFriendView(key) {
  const view = el('div', 'add-view');
  view.dataset.key = key;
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
  return view;
}

// Draws the Friends panel body (Online / Todos / Adicionar amigo) without
// resetting search input focus or an in-progress "Adicionar" form on polls.
function renderFriendsPanelBody(container, { people, tab, search, onSearch, onTab, opts = {} }) {
  if (tab === 'adicionar') {
    const key = `${account?.signedIn ? account.username || '1' : '0'}:${friendsSupported ? '1' : '0'}`;
    if (container.querySelector(':scope > .add-view')?.dataset.key === key) return;
    container.replaceChildren(buildAddFriendView(key));
    return;
  }
  const needle = (search || '').trim().toLowerCase();
  const hit = (text) => !needle || text.toLowerCase().includes(needle);
  const visible = people.filter((p) => hit(p.name) || hit(p.sub));
  const requests = (accountFriends?.recebidos ?? []).filter((f) => hit(accountFriendName(f)) || hit(f.username));
  const online = visible.filter((p) => p.state !== 'off');
  const offline = visible.filter((p) => p.state === 'off');
  const body = [
    ...friendSection('Pedidos', requests.map(requestRowWide)),
    ...friendSection('Online', online.map((p) => friendRowWide(p, opts))),
    ...(tab === 'todos' ? friendSection('Offline', offline.map((p) => friendRowWide(p, opts))) : []),
  ];
  if (!body.length) {
    const empty = el('div', 'panel-empty');
    empty.append(el('p', null, people.length
      ? (tab === 'online' && !needle ? 'Nenhum amigo online agora.' : 'Ninguém com esse nome.')
      : 'Ainda sem amigos por aqui. Adicione pelo @usuário ou mande o seu código.'));
    const add = el('button', 'btn small primary', 'Adicionar amigo');
    add.type = 'button';
    add.onclick = () => onTab('adicionar');
    empty.append(add);
    body.push(empty);
  }
  let searchBox = container.querySelector(':scope > .panel-list-search');
  let results = container.querySelector(':scope > .panel-list-results');
  if (!searchBox || !results) {
    searchBox = el('label', 'panel-list-search');
    searchBox.innerHTML = FRIENDS_ICONS.search; // fixed markup
    const input = el('input');
    input.placeholder = 'Buscar';
    input.autocomplete = 'off';
    input.setAttribute('aria-label', 'Buscar amigo');
    input.oninput = () => onSearch(input.value);
    searchBox.append(input);
    results = el('div', 'panel-list-results');
    container.replaceChildren(searchBox, results);
  }
  const input = searchBox.querySelector('input');
  if (document.activeElement !== input) input.value = search || '';
  results.replaceChildren(...body);
}

// Draws the "Ativo agora" column (active calls, or empty state).
function renderActiveNow(container, calls, opts = {}) {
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
    name.innerHTML = FRIENDS_ICONS.voice; // fixed markup
    name.append(el('span', 'ellipsis', inGroup?.room.nome ?? displayRoomName(room.id)));
    const who = el('span', 'now-card-who');
    const faces = el('span', 'panel-faces');
    faces.append(...room.friends.slice(0, 3).map((f) => friendFaceNode(f)));
    who.append(faces, el('span', 'ellipsis', whoIsInCall(room)));
    card.append(name, who);
    const live = room.friends.find((f) => f.live);
    if (live) card.append(el('span', 'now-card-live', `${live.name} está compartilhando a tela`));
    if (canJoinRoom(room.id)) {
      if (opts.currentRoomId && room.id === opts.currentRoomId) {
        const back = el('button', 'now-card-join', 'Voltar para a call');
        back.type = 'button';
        back.onclick = () => opts.onBackToCall?.();
        card.append(back);
      } else {
        const join = el('a', 'now-card-join', 'Entrar na call');
        join.href = `/room/${room.id}`;
        if (opts.onSwitchRoom) {
          join.onclick = (e) => {
            if (!opts.onSwitchRoom()) e.preventDefault();
          };
        }
        card.append(join);
      }
    }
    return card;
  });
  if (!cards.length) {
    const empty = el('div', 'now-empty');
    empty.append(el('strong', null, 'Tudo quieto por enquanto'), el('p', null, 'Quando um amigo entrar numa call, ela aparece aqui.'));
    if (!groups.length) {
      const create = el('button', 'btn small', 'Novo grupo');
      create.type = 'button';
      create.onclick = () => $('rail-new')?.click();
      empty.append(create);
    }
    cards.push(empty);
  }
  container.replaceChildren(...cards);
}

