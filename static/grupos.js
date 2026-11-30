'use strict';

// Group actions (#189), shared by the home and the room: send the invite,
// and one dialog to see a group. The owner manages rooms and people there;
// everyone else can leave. The list itself lives in common.js (`groups`).

const GD_X = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg>';
document.body.insertAdjacentHTML('beforeend', `
  <dialog id="group-dialog" class="group-dialog" aria-labelledby="gd-title">
    <div class="dialog-body">
      <div class="gd-head">
        <span class="gd-icon" id="gd-icon" aria-hidden="true"></span>
        <h2 id="gd-title" class="ellipsis"></h2>
        <button type="button" class="icon-btn" id="gd-close" aria-label="Fechar">${GD_X}</button>
      </div>
      <p class="muted" id="gd-sub"></p>
      <div class="gd-icon-actions" id="gd-icon-actions" hidden>
        <button type="button" class="btn small ghost" id="gd-icon-pick">Trocar ícone</button>
        <button type="button" class="btn small ghost" id="gd-icon-remove">Remover ícone</button>
        <input type="file" id="gd-icon-input" accept="image/*" hidden>
      </div>
      <div class="gd-invite">
        <input class="input mono" id="gd-link" readonly aria-label="Link do convite">
        <button type="button" class="btn small primary" id="gd-copy">Convidar</button>
      </div>
      <h3 class="gd-section">Canais de texto</h3>
      <ul class="gd-list" id="gd-channels"></ul>
      <form class="gd-add" id="gd-add-channel">
        <input class="input" id="gd-channel-name" maxlength="32" placeholder="Nome do canal novo" aria-label="Nome do canal de texto novo" required autocomplete="off">
        <button class="btn small">Criar canal</button>
      </form>
      <h3 class="gd-section">Salas de voz</h3>
      <ul class="gd-list" id="gd-rooms"></ul>
      <form class="gd-add" id="gd-add-room">
        <input class="input" id="gd-room-name" maxlength="32" placeholder="Nome da sala nova" aria-label="Nome da sala nova" required autocomplete="off">
        <button class="btn small">Criar sala</button>
      </form>
      <h3 class="gd-section" id="gd-people-title">Pessoas</h3>
      <ul class="gd-list" id="gd-people"></ul>
      <div class="gd-foot" id="gd-foot"></div>
    </div>
  </dialog>`); // fixed markup

let gdGroup = null; // the group on screen, with its members

// Leaving a room while sharing asks first (room/lateral.js); the home just goes.
function okToGo() {
  return typeof okToLeave !== 'function' || okToLeave();
}

async function inviteToGroup(group) {
  const url = inviteUrl(group.convite);
  const text = `Bora? Entra no grupo ${group.nome} do CPX Call:`;
  if (navigator.share && matchMedia('(pointer: coarse)').matches) {
    try {
      await navigator.share({ title: 'CPX Call', text, url });
      return;
    } catch (err) {
      if (err.name === 'AbortError') return;
    }
  }
  copyText(`${text} ${url}`, 'Convite copiado. É só colar na conversa.');
}

// Runs a group request; the answer (the group again) redraws everything.
async function groupChange(method, path, body, done) {
  const res = await groupRequest(method, path, body);
  if (!res.ok) {
    toast(res.data.error || 'Não deu certo. Tente de novo.', 4000);
    return null;
  }
  if (res.data.id) {
    putGroup(res.data);
    gdGroup = res.data;
    renderGroupDialog();
  }
  if (done) toast(done);
  return res.data;
}

function gdButton(text, run, cls = 'ghost') {
  const button = el('button', `btn small ${cls}`, text);
  button.type = 'button';
  button.onclick = run;
  return button;
}

// Left the group, or it is gone: out of its room too.
function leftGroup(id) {
  const inside = typeof roomId === 'string' && groupOfRoom(roomId)?.group.id === id;
  dropGroup(id);
  $('group-dialog').close();
  if (inside) location.assign('/');
}

function renderGroupDialog() {
  const g = gdGroup;
  const base = `/api/grupos/${g.id}`;
  $('gd-title').textContent = g.nome;
  $('gd-icon').replaceChildren();
  paintGroupIcon($('gd-icon'), g);
  $('gd-icon-actions').hidden = !g.dono;
  $('gd-icon-remove').hidden = !validGroupIcon(g.icone);
  $('gd-sub').textContent = `${g.membros.length} ${g.membros.length === 1 ? 'pessoa' : 'pessoas'}${g.dono ? ' · você é o dono' : ''}`;
  $('gd-link').value = inviteUrl(g.convite);
  $('gd-add-channel').hidden = !g.dono;
  $('gd-add-room').hidden = !g.dono;

  const channels = groupChannels(g);
  $('gd-channels').replaceChildren(...channels.map((ch) => {
    const li = el('li', 'gd-row');
    li.append(el('span', 'gd-name ellipsis', `# ${ch.nome}`));
    if (g.dono && ch.id != null) {
      li.append(gdButton('Renomear', () => {
        const name = window.prompt('Novo nome do canal de texto:', ch.nome);
        if (name?.trim()) groupChange('PUT', `${base}/canais/${ch.id}`, { nome: name });
      }));
      if (channels.length > 1) {
        li.append(gdButton('Apagar', () => {
          if (window.confirm(`Apagar o canal "#${ch.nome}"? As mensagens dele somem para todo mundo.`)) groupChange('DELETE', `${base}/canais/${ch.id}`);
        }, 'ghost danger'));
      }
    }
    return li;
  }));

  $('gd-rooms').replaceChildren(...g.salas.map((room) => {
    const li = el('li', 'gd-row');
    const here = typeof roomId === 'string' && roomId === room.id;
    const link = el(here ? 'span' : 'a', 'gd-name ellipsis', room.nome);
    if (here) {
      link.append(el('span', 'tag', 'você está aqui'));
    } else {
      link.href = `/room/${room.id}`;
      link.onclick = (e) => {
        // Another room of the group you are in: a channel switch (#198).
        const sameGroup = typeof okToSwitchRoom === 'function' && groupOfRoom(roomId)?.group.id === g.id;
        if (!(sameGroup ? okToSwitchRoom() : okToGo())) e.preventDefault();
      };
    }
    li.append(link);
    if (g.dono) {
      li.append(gdButton('Renomear', () => {
        const name = window.prompt('Novo nome da sala:', room.nome);
        if (name?.trim()) groupChange('PUT', `${base}/salas/${room.id}`, { nome: name });
      }));
      if (g.salas.length > 1) {
        li.append(gdButton('Apagar', () => {
          if (window.confirm(`Apagar a sala "${room.nome}"? Quem estiver nela sai da call.`)) groupChange('DELETE', `${base}/salas/${room.id}`);
        }, 'ghost danger'));
      }
    }
    return li;
  }));

  $('gd-people').replaceChildren(...g.membros.map((m) => {
    const li = el('li', 'gd-row');
    const face = el('span', 'avatar');
    face.setAttribute('aria-hidden', 'true');
    face.textContent = initials(m.nick || '?');
    face.style.background = colorFor(`m${m.id}`);
    const text = el('span', 'gd-name ellipsis', m.nick || 'Sem nome');
    if (m.usuario) text.append(el('span', 'muted', ` @${m.usuario}`));
    if (m.dono) text.append(el('span', 'tag', 'dono'));
    if (m.voce) text.append(el('span', 'tag', 'você'));
    li.append(face, text);
    if (g.dono && !m.voce) {
      li.append(gdButton('Tirar', () => {
        if (window.confirm(`Tirar ${m.nick || 'esta pessoa'} do grupo? Sai da call na hora e só volta com um convite novo.`)) {
          groupChange('DELETE', `${base}/membros/${m.id}`, null, 'Pessoa tirada do grupo.');
        }
      }, 'ghost danger'));
    }
    return li;
  }));

  const foot = [];
  if (g.dono) {
    foot.push(gdButton('Renomear grupo', () => {
      const name = window.prompt('Novo nome do grupo:', g.nome);
      if (name?.trim()) groupChange('PUT', base, { nome: name });
    }));
    foot.push(gdButton('Novo link', async () => {
      if (!window.confirm('Fazer um link de convite novo? O antigo para de funcionar (quem já entrou continua).')) return;
      const res = await groupChange('POST', `${base}/convite`, null, 'Link novo pronto.');
      if (res?.convite) {
        gdGroup.convite = res.convite;
        putGroup({ ...groups.find((x) => x.id === g.id), convite: res.convite });
        renderGroupDialog();
      }
    }));
    foot.push(gdButton('Apagar grupo', async () => {
      if (!window.confirm(`Apagar o grupo "${g.nome}"? As salas somem e todo mundo sai dele. Não dá para desfazer.`)) return;
      if (await groupChange('DELETE', base)) leftGroup(g.id);
    }, 'ghost danger'));
  } else {
    foot.push(gdButton('Sair do grupo', async () => {
      if (!window.confirm(`Sair do grupo "${g.nome}"? Para voltar, só com um convite novo.`)) return;
      if (await groupChange('POST', `${base}/sair`)) leftGroup(g.id);
    }, 'ghost danger'));
  }
  $('gd-foot').replaceChildren(...foot);
}

async function openGroup(id) {
  const res = await groupRequest('GET', `/api/grupos/${id}`);
  if (!res.ok) {
    if (res.status === 404) dropGroup(id); // gone, or you were taken out
    toast(res.data.error || 'Não deu para abrir o grupo.', 4000);
    return;
  }
  putGroup(res.data);
  gdGroup = res.data;
  renderGroupDialog();
  if (!$('group-dialog').open) $('group-dialog').showModal();
}

$('gd-close').onclick = () => $('group-dialog').close();

// The group's icon (#199): the owner picks a picture, cuts a square of it.
$('gd-icon-pick').onclick = () => $('gd-icon-input').click();
$('gd-icon-input').onchange = async () => {
  const file = $('gd-icon-input').files[0];
  $('gd-icon-input').value = '';
  if (!file || !gdGroup) return;
  let url = null;
  try {
    url = await cropImage(file, { title: 'Ícone do grupo', aspect: 1, round: false, width: 128, height: 128, max: 60_000 });
  } catch {
    toast('Não deu para usar essa imagem.');
    return;
  }
  if (url) groupChange('PUT', `/api/grupos/${gdGroup.id}/icone`, { icone: url }, 'Ícone trocado.');
};
$('gd-icon-remove').onclick = () => {
  if (gdGroup) groupChange('PUT', `/api/grupos/${gdGroup.id}/icone`, { icone: '' }, 'Ícone removido.');
};
$('gd-copy').onclick = () => gdGroup && inviteToGroup(gdGroup);
$('gd-add-channel').onsubmit = async (e) => {
  e.preventDefault();
  const name = $('gd-channel-name').value;
  if (await groupChange('POST', `/api/grupos/${gdGroup.id}/canais`, { nome: name }, 'Canal criado.')) $('gd-channel-name').value = '';
};
$('gd-add-room').onsubmit = async (e) => {
  e.preventDefault();
  const name = $('gd-room-name').value;
  if (await groupChange('POST', `/api/grupos/${gdGroup.id}/salas`, { nome: name }, 'Sala criada.')) $('gd-room-name').value = '';
};

function groupChannels(g) {
  return Array.isArray(g?.canais) && g.canais.length ? g.canais : [{ id: null, nome: 'geral' }];
}

function pickGroupChannel(g, preferredId) {
  const list = groupChannels(g);
  return list.find((c) => c.id === preferredId) ?? list[0];
}

// ---------- canal de texto do grupo (#223) ----------

// The group's #geral, like a Discord text channel: kept 30 days on the
// server, readable from anywhere (the home, or a call in another group).
// While it is on screen it asks for what is new every few seconds.
const GC_POLL_MS = 4000;
const GC_GROUP_GAP = 5 * 60; // same author within 5 min: no new header

function gcTime(seconds) {
  const at = new Date(seconds * 1000);
  const time = at.toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit' });
  if (at.toDateString() === new Date().toDateString()) return `hoje às ${time}`;
  return `${at.toLocaleDateString('pt-BR', { day: '2-digit', month: '2-digit' })} às ${time}`;
}

// Pictures (a print of the game): pasted (Ctrl+V), dropped or picked with
// the button. Redrawn here first (at most 1600 px, JPEG): smaller, and without
// the metadata phones put in them; a GIF goes as is, to keep its animation.
// The server keeps them with the message for 30 days (src/contas/conversa.rs).
const GC_IMAGE_MAX = 512 * 1024;
const GC_IMAGE_SIDE = 1600;
const gcImageUrls = new Map(); // message id -> blob: URL, fetched once

async function gcPrepareImage(file) {
  if (file.type === 'image/gif') {
    if (file.size > GC_IMAGE_MAX) throw new Error('GIF grande demais (até 512 KB).');
    return file;
  }
  let bitmap;
  try {
    bitmap = await createImageBitmap(file, { imageOrientation: 'from-image' });
  } catch {
    throw new Error('Não deu para abrir essa imagem. Tente PNG, JPG ou WebP.');
  }
  for (const side of [GC_IMAGE_SIDE, 1280, 960]) {
    const scale = Math.min(1, side / Math.max(bitmap.width, bitmap.height));
    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.round(bitmap.width * scale));
    canvas.height = Math.max(1, Math.round(bitmap.height * scale));
    canvas.getContext('2d').drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    for (const quality of [0.85, 0.72, 0.6]) {
      const blob = await new Promise((resolve) => canvas.toBlob(resolve, 'image/jpeg', quality));
      if (blob && blob.size <= GC_IMAGE_MAX) {
        bitmap.close();
        return blob;
      }
    }
  }
  bitmap.close();
  throw new Error('Imagem grande demais.');
}

// The picture needs the member header, so it comes as a blob, not a plain <img src>.
async function gcImageUrl(groupId, messageId) {
  if (gcImageUrls.has(messageId)) return gcImageUrls.get(messageId);
  const promise = fetch(`/api/grupos/${groupId}/imagens/${messageId}`, { headers: { 'X-Cpx-Aparelho': deviceKey() } })
    .then((res) => (res.ok ? res.blob() : Promise.reject(new Error(String(res.status)))))
    .then((blob) => URL.createObjectURL(blob))
    .catch((err) => {
      gcImageUrls.delete(messageId); // try again next time it shows
      throw err;
    });
  gcImageUrls.set(messageId, promise);
  return promise;
}

// Big, over everything; a click or Esc closes it. Never a new page (in the
// app that would end the call).
function gcViewImage(url) {
  let view = document.getElementById('gchat-view');
  if (!view) {
    view = el('dialog', 'gchat-view');
    view.id = 'gchat-view';
    view.append(el('img'));
    view.onclick = () => view.close();
    document.body.append(view);
  }
  view.querySelector('img').src = url;
  view.showModal();
}

// Built-in emoji categories for the group chat (#259), sharing `emoji-recent`
// in localStorage with the room chat so recent emojis follow you everywhere.
const GC_EMOJI_TABS = [
  { label: 'Rostos', icon: '😀', list: '😀 😃 😄 😁 😆 😅 🤣 😂 🙂 🙃 😉 😊 😇 🥰 😍 🤩 😘 😋 😛 😜 🤪 😝 🤑 🤗 🤭 🤫 🤔 🤐 🤨 😐 😑 😶 😏 😒 🙄 😬 😮‍💨 😌 😔 😪 😴 😷 🤒 🤢 🤮 🥵 🥶 🥴 😵 🤯 🤠 🥳 😎 🤓 🧐 😕 😟 🙁 😮 😯 😲 😳 🥺 😦 😧 😨 😰 😥 😢 😭 😱 😖 😣 😞 😓 😩 😫 🥱 😤 😡 😠 🤬 😈 💀 🤡 👻 👽 🤖 💩' },
  { label: 'Gestos', icon: '👍', list: '👍 👎 👌 🤌 ✌️ 🤞 🤟 🤘 🤙 👈 👉 👆 👇 ☝️ 👋 🤚 ✋ 🖖 👏 🙌 🫶 👐 🤲 🤝 🙏 💪 🫡 🤷 🤦 🙋 🙇 👀 🧠 🫠' },
  { label: 'Corações', icon: '❤️', list: '❤️ 🧡 💛 💚 💙 💜 🖤 🤍 🤎 💔 ❤️‍🔥 💕 💞 💓 💗 💖 💘 💝 💯 💢 💥 💫 💦 💤 🔥 ✨ ⭐ 🌟 ⚡ 🎉 🎊 🎁 🏆 🥇 🥈 🥉' },
  { label: 'Jogos', icon: '🎮', list: '🎮 🕹️ 👾 🎲 🃏 ♟️ 🎯 🎳 ⚽ 🏀 🏈 ⚾ 🎾 🏐 🏓 🥊 🏎️ 🚗 🚀 ✈️ 🗡️ ⚔️ 🛡️ 🏹 🔫 💣 🧨 🪙 💰 💎 🎧 🎤 🎵 🎶 📺 💻 🖥️ ⌨️ 🖱️ 📱 📸 🍿' },
  { label: 'Comida', icon: '🍕', list: '🍕 🍔 🍟 🌭 🥪 🌮 🌯 🍝 🍜 🍣 🍱 🥟 🍗 🥩 🥓 🍳 🧀 🥗 🍿 🍩 🍪 🎂 🍰 🍫 🍬 🍭 🍦 🍉 🍓 🍌 🍎 🥑 🌶️ ☕ 🍺 🍻 🥂 🍷 🥃 🧃 🥤 🧉' },
];
const GC_ONLY_EMOJI = /^(?:\p{Extended_Pictographic}|\p{Emoji_Modifier}|\p{Regional_Indicator}|[\u200d\ufe0f]|\s)+$/u;
function gcIsJumbo(text) {
  if (!GC_ONLY_EMOJI.test(text) || !/\p{Extended_Pictographic}|\p{Regional_Indicator}/u.test(text)) return false;
  const visible = text.replace(/\s/g, '');
  const count = typeof Intl.Segmenter === 'function' ? [...new Intl.Segmenter().segment(visible)].length : Array.from(visible).length;
  return count <= 10;
}
function gcRecentEmojis() {
  try {
    const list = JSON.parse(load('emoji-recent') || '[]');
    return Array.isArray(list) ? list.filter((e) => typeof e === 'string').slice(0, 18) : [];
  } catch {
    return [];
  }
}
function gcRememberEmoji(emoji) {
  const list = [emoji, ...gcRecentEmojis().filter((e) => e !== emoji)].slice(0, 18);
  save('emoji-recent', JSON.stringify(list));
}

// One per page; `mount(node)` puts it where it should show.
const groupChat = (() => {
  const root = el('section', 'gchat');
  root.setAttribute('aria-label', 'Chat do grupo');
  const head = el('header', 'gchat-head');
  const title = el('strong', 'ellipsis', 'geral');
  const where = el('span', 'gchat-group ellipsis');
  head.append(el('span', 'gchat-hash', '#'), title, where, el('span', 'gchat-note', 'fica guardado por 30 dias'));
  const list = el('ol', 'gchat-list');
  list.setAttribute('aria-live', 'polite');
  const form = el('form', 'gchat-form');
  const input = el('input', 'gchat-input');
  input.maxLength = 2000;
  input.autocomplete = 'off';
  input.setAttribute('aria-label', 'Mensagem para o grupo');
  const send = el('button', 'btn small primary', 'Enviar');
  const pick = el('button', 'gchat-pick');
  pick.type = 'button';
  pick.title = 'Mandar uma imagem (ou cole um print com Ctrl+V)';
  pick.setAttribute('aria-label', 'Mandar uma imagem');
  pick.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="2"/><path d="M21 16l-5-5-9 9"/></svg>'; // fixed markup
  const emojiBtn = el('button', 'gchat-pick gchat-emoji-btn', '😊');
  emojiBtn.type = 'button';
  emojiBtn.title = 'Escolher emoji';
  emojiBtn.setAttribute('aria-label', 'Escolher emoji');
  emojiBtn.setAttribute('aria-expanded', 'false');
  const gifBtn = el('button', 'gchat-pick gchat-gif-btn mono', 'GIF');
  gifBtn.type = 'button';
  gifBtn.title = 'Mandar um GIF';
  gifBtn.setAttribute('aria-label', 'Mandar um GIF');
  gifBtn.hidden = !gifsEnabled;
  gifsOn.then((on) => { gifBtn.hidden = !on; });
  const file = el('input');
  file.type = 'file';
  file.accept = 'image/png,image/jpeg,image/webp,image/gif';
  file.hidden = true;
  form.append(pick, input, emojiBtn, gifBtn, send, file);
  root.append(head, list, form);

  // Emoji popover anchored over the group chat input (#259).
  const emojiPop = el('div', 'gchat-emoji-pop card');
  emojiPop.id = 'gchat-emoji-pop';
  emojiPop.setAttribute('role', 'group');
  emojiPop.setAttribute('aria-label', 'Emojis');
  emojiPop.hidden = true;
  const emojiTabs = el('div', 'gchat-emoji-tabs');
  const emojiGrid = el('div', 'gchat-emoji-grid');
  emojiPop.append(emojiTabs, emojiGrid);
  document.body.append(emojiPop);
  let emojiTab = 0;

  function renderEmojiTab(index) {
    const recent = gcRecentEmojis();
    emojiTab = index === -1 && !recent.length ? 0 : index;
    const emojis = emojiTab === -1 ? recent : GC_EMOJI_TABS[emojiTab].list.split(' ');
    emojiGrid.replaceChildren(...emojis.map((emoji) => {
      const btn = el('button', 'gchat-emoji-choice', emoji);
      btn.type = 'button';
      btn.setAttribute('aria-label', emoji);
      return btn;
    }));
    const tabs = [
      ...(recent.length ? [{ label: 'Recentes', icon: '🕘', index: -1 }] : []),
      ...GC_EMOJI_TABS.map((t, i) => ({ ...t, index: i })),
    ];
    emojiTabs.replaceChildren(...tabs.map((tab) => {
      const btn = el('button', 'gchat-emoji-tab', tab.icon);
      btn.type = 'button';
      btn.title = tab.label;
      btn.setAttribute('aria-label', tab.label);
      btn.setAttribute('aria-pressed', String(tab.index === emojiTab));
      btn.onclick = () => renderEmojiTab(tab.index);
      return btn;
    }));
  }

  function setEmojiPop(open) {
    emojiPop.hidden = !open;
    emojiBtn.setAttribute('aria-expanded', String(open));
    if (!open) return;
    renderEmojiTab(gcRecentEmojis().length ? -1 : emojiTab);
    const rect = emojiBtn.getBoundingClientRect();
    const width = emojiPop.offsetWidth;
    const left = Math.min(Math.max(8, rect.right - width), innerWidth - width - 8);
    emojiPop.style.left = `${left}px`;
    emojiPop.style.bottom = `${innerHeight - rect.top + 8}px`;
  }

  emojiGrid.onclick = (e) => {
    const btn = e.target.closest('.gchat-emoji-choice');
    if (!btn) return;
    const emoji = btn.textContent;
    const start = input.selectionStart ?? input.value.length;
    const end = input.selectionEnd ?? start;
    const value = input.value.slice(0, start) + emoji + input.value.slice(end);
    if (value.length > input.maxLength) return;
    input.value = value;
    const caret = start + emoji.length;
    input.setSelectionRange(caret, caret);
    gcRememberEmoji(emoji);
    if (!matchMedia('(pointer: coarse)').matches) input.focus();
  };
  emojiBtn.onclick = () => setEmojiPop(emojiPop.hidden);
  document.addEventListener('pointerdown', (e) => {
    if (!emojiPop.hidden && !emojiPop.contains(e.target) && !emojiBtn.contains(e.target)) setEmojiPop(false);
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !emojiPop.hidden) {
      setEmojiPop(false);
      input.focus();
    }
  });

  let group = null; // { id, nome, dono, canais }
  let channel = null; // { id, nome }
  let firstId = null;
  let lastId = 0;
  let olderDone = false;
  let loadingOlder = false;
  let polling = null;
  let generation = 0; // a reply for a group/channel we already left is ignored

  function channelQuery(extra = '') {
    const parts = [];
    if (channel?.id != null) parts.push(`canal=${channel.id}`);
    if (extra) parts.push(extra);
    return parts.length ? `?${parts.join('&')}` : '';
  }

  function shown() {
    return root.isConnected && root.offsetParent !== null && !document.hidden;
  }

  function face(m) {
    const node = el('span', 'avatar');
    node.setAttribute('aria-hidden', 'true');
    node.textContent = initials(m.nick || '?');
    node.style.background = colorFor(`m${m.membro}`);
    return node;
  }

  function item(m, prev) {
    const li = el('li', 'gchat-msg');
    li.msg = m;
    li.dataset.id = String(m.id);
    li.dataset.membro = String(m.membro);
    li.dataset.em = String(m.em);
    const together = prev && Number(prev.dataset.membro) === m.membro && m.em - Number(prev.dataset.em) < GC_GROUP_GAP;
    if (together) {
      li.classList.add('cont');
    } else {
      const top = el('span', 'gchat-msg-head');
      top.append(el('strong', 'ellipsis', m.nick || 'Alguém'), el('span', 'gchat-time', gcTime(m.em)));
      li.append(face(m), top);
    }
    if (m.texto) {
      const text = el('p', gcIsJumbo(m.texto) ? 'gchat-text jumbo' : 'gchat-text');
      text.append(linkify(m.texto));
      li.append(text);
    }
    if (m.gif && gifUrlOk(m.gif)) {
      const img = el('img', 'gchat-image gchat-gif');
      img.src = m.gif;
      img.alt = 'GIF';
      img.title = 'Ver grande';
      img.loading = 'lazy';
      img.referrerPolicy = 'no-referrer';
      img.onclick = () => gcViewImage(m.gif);
      li.append(img);
    }
    if (m.imagem && group) {
      const img = el('img', 'gchat-image');
      img.alt = 'Imagem';
      img.title = 'Ver grande';
      const groupId = group.id;
      gcImageUrl(groupId, m.id).then((url) => {
        const stick = nearBottom();
        img.src = url;
        img.onload = () => { if (stick) list.scrollTop = list.scrollHeight; };
      }, () => { img.alt = 'A imagem não carregou.'; });
      img.onclick = () => img.src && gcViewImage(img.src);
      li.append(img);
    }
    if (m.voce || group?.dono) {
      const drop = el('button', 'gchat-delete', 'Apagar');
      drop.type = 'button';
      drop.title = m.voce ? 'Apagar sua mensagem' : 'Apagar mensagem (você é o dono)';
      drop.onclick = () => remove(m, li);
      li.append(drop);
    }
    return li;
  }

  function empty(text) {
    list.replaceChildren(el('li', 'gchat-empty muted', text));
  }

  function nearBottom() {
    return list.scrollHeight - list.scrollTop - list.clientHeight < 80;
  }

  function append(messages) {
    const fresh = messages.filter((m) => !list.querySelector(`[data-id="${m.id}"]`));
    if (!fresh.length) return;
    const stick = nearBottom();
    list.querySelector('.gchat-empty')?.remove();
    for (const m of fresh) {
      // Usually at the end; a sent message whose answer came after a newer
      // poll goes back to its place.
      const after = m.id < lastId ? [...list.children].find((n) => n.msg && n.msg.id > m.id) : null;
      const prev = after ? after.previousElementSibling : list.lastElementChild;
      const node = item(m, prev?.msg ? prev : null);
      if (after) {
        after.before(node);
        after.replaceWith(item(after.msg, node));
      } else {
        list.append(node);
      }
      lastId = Math.max(lastId, m.id);
      firstId = firstId === null ? m.id : Math.min(firstId, m.id);
    }
    if (stick) list.scrollTop = list.scrollHeight;
  }

  async function poll() {
    if (!group || !shown()) return;
    const asked = generation;
    const res = await groupRequest('GET', `/api/grupos/${group.id}/mensagens${channelQuery(`depois=${lastId}`)}`);
    if (asked !== generation || !res.ok) return;
    append(res.data.mensagens ?? []);
  }

  async function older() {
    if (!group || olderDone || loadingOlder || firstId === null) return;
    loadingOlder = true;
    const asked = generation;
    const res = await groupRequest('GET', `/api/grupos/${group.id}/mensagens${channelQuery(`antes=${firstId}`)}`);
    loadingOlder = false;
    if (asked !== generation || !res.ok) return;
    const page = res.data.mensagens ?? [];
    if (page.length < 50) olderDone = true;
    if (!page.length) return;
    const before = list.scrollHeight;
    const nodes = [];
    for (const m of page) nodes.push(item(m, nodes[nodes.length - 1] ?? null));
    // The first message already here may now continue the last old one.
    const next = list.firstElementChild;
    list.prepend(...nodes);
    if (next?.msg) next.replaceWith(item(next.msg, nodes[nodes.length - 1]));
    firstId = page[0].id;
    list.scrollTop += list.scrollHeight - before;
  }

  async function remove(m, li) {
    if (!window.confirm('Apagar esta mensagem para todo mundo?')) return;
    const res = await groupRequest('DELETE', `/api/grupos/${group.id}/mensagens/${m.id}`);
    if (!res.ok) return toast(res.data.error || 'Não deu para apagar.', 4000);
    // The next one may need its own name again (or now join the one before).
    const next = li.nextElementSibling;
    const prev = li.previousElementSibling;
    li.remove();
    if (next?.msg) next.replaceWith(item(next.msg, prev?.msg ? prev : null));
    if (!list.querySelector('.gchat-msg')) empty('Nenhuma mensagem ainda. Comece a conversa!');
  }

  // Pages that redraw (the home) move this node around, which resets the
  // scroll: remember where it was.
  let kept = { top: 0, bottom: true };
  list.addEventListener('scroll', () => {
    if (!list.isConnected) return;
    kept = { top: list.scrollTop, bottom: nearBottom() };
    if (list.scrollTop < 60) older();
  });

  // Sent in order, one after the other; the field is free right away, and a
  // message that didn't go comes back to it.
  let sending = Promise.resolve();
  form.onsubmit = (e) => {
    e.preventDefault();
    const text = input.value.trim();
    const to = group;
    const ch = channel;
    if (!text || !to) return;
    input.value = '';
    sending = sending.then(async () => {
      const payload = ch?.id != null ? { texto: text, canal: ch.id } : { texto: text };
      const res = await groupRequest('POST', `/api/grupos/${to.id}/mensagens`, payload);
      if (!res.ok) {
        toast(res.data.error || 'Não deu para mandar. Tente de novo.', 4000);
        if (!input.value) input.value = text;
        return;
      }
      if (group?.id !== to.id || channel?.id !== ch?.id) return; // switched meanwhile
      list.scrollTop = list.scrollHeight;
      append([res.data]);
      list.scrollTop = list.scrollHeight;
    });
  };

  // Pictures: the button, a paste in the field, or a drop on the chat.
  async function sendImage(blobOrFile) {
    const to = group;
    const ch = channel;
    if (!to) return;
    let body;
    try {
      body = await gcPrepareImage(blobOrFile);
    } catch (err) {
      toast(err.message, 4000);
      return;
    }
    sending = sending.then(async () => {
      let res;
      try {
        const qs = ch?.id != null ? `?canal=${ch.id}` : '';
        res = await fetch(`/api/grupos/${to.id}/imagens${qs}`, { method: 'POST', headers: { 'X-Cpx-Aparelho': deviceKey() }, body });
      } catch {
        toast('Sem conexão. Tente de novo.', 4000);
        return;
      }
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        toast(data.error || 'Não deu para mandar a imagem.', 4000);
        return;
      }
      if (group?.id !== to.id || channel?.id !== ch?.id) return;
      gcImageUrls.set(data.id, Promise.resolve(URL.createObjectURL(body))); // no download of what we just sent
      append([data]);
      list.scrollTop = list.scrollHeight;
    });
  }
  gifBtn.onclick = async () => {
    setEmojiPop(false);
    const to = group;
    const ch = channel;
    if (!to) return;
    const url = await openGifPicker('chat');
    if (!url) return;
    sending = sending.then(async () => {
      const payload = ch?.id != null ? { gif: url, canal: ch.id } : { gif: url };
      const res = await groupRequest('POST', `/api/grupos/${to.id}/mensagens`, payload);
      if (!res.ok) {
        toast(res.data.error || 'Não deu para mandar o GIF.', 4000);
        return;
      }
      if (group?.id !== to.id || channel?.id !== ch?.id) return;
      append([res.data]);
      list.scrollTop = list.scrollHeight;
    });
  };
  pick.onclick = () => file.click();
  file.onchange = () => {
    if (file.files[0]) sendImage(file.files[0]);
    file.value = '';
  };
  input.addEventListener('paste', (e) => {
    const item = [...(e.clipboardData?.items ?? [])].find((i) => i.kind === 'file' && i.type.startsWith('image/'));
    if (!item) return; // text: pasted as usual
    e.preventDefault();
    sendImage(item.getAsFile());
  });
  root.addEventListener('dragover', (e) => {
    if ([...(e.dataTransfer?.items ?? [])].some((i) => i.kind === 'file')) e.preventDefault();
  });
  root.addEventListener('drop', (e) => {
    const picture = [...(e.dataTransfer?.files ?? [])].find((f) => f.type.startsWith('image/'));
    if (!picture) return;
    e.preventDefault();
    sendImage(picture);
  });

  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) poll();
  });

  return {
    root,
    mount(node) {
      if (root.parentNode === node) return;
      node.append(root);
      list.scrollTop = kept.bottom ? list.scrollHeight : kept.top;
    },
    // Shows one of group `g`'s text channels (same group & channel: just catches up).
    async open(g, channelId = null) {
      const ch = pickGroupChannel(g, channelId ?? (group?.id === g.id ? channel?.id : null));
      title.textContent = ch.nome;
      where.textContent = g.nome;
      input.placeholder = `Conversar em #${ch.nome}`;
      if (group?.id === g.id && channel?.id === ch.id) {
        group = g;
        channel = ch;
        poll();
        return;
      }
      group = g;
      channel = ch;
      generation += 1;
      firstId = null;
      lastId = 0;
      olderDone = false;
      empty('Carregando…');
      clearInterval(polling);
      polling = setInterval(poll, GC_POLL_MS);
      const asked = generation;
      const res = await groupRequest('GET', `/api/grupos/${g.id}/mensagens${channelQuery()}`);
      if (asked !== generation) return;
      if (!res.ok) return empty(res.data.error || 'Não deu para carregar agora.');
      const page = res.data.mensagens ?? [];
      olderDone = page.length < 50;
      if (!page.length) return empty('Nenhuma mensagem ainda. Comece a conversa!');
      list.replaceChildren();
      append(page);
      list.scrollTop = list.scrollHeight;
    },
    close() {
      group = null;
      channel = null;
      generation += 1;
      clearInterval(polling);
      polling = null;
    },
    get groupId() {
      return group?.id ?? null;
    },
    get channelId() {
      return channel?.id ?? null;
    },
  };
})();

// ---------- membros do grupo (#198, #223) ----------

// Like Discord's member list: on top, "Atividade" with one card per room
// with people in it, then "Na call" and "Offline" with a round photo,
// a status dot, the name in the person's color and what they are doing.
// `detail` is GET /api/grupos/{id}, `now` its /agora.
const GM_VOICE_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/></svg>';

function gmFace(name, id, size = '') {
  const face = el('span', `avatar gm-avatar${size ? ` ${size}` : ''}`);
  face.setAttribute('aria-hidden', 'true');
  face.textContent = initials(name || '?');
  face.style.background = colorFor(`m${id}`);
  return face;
}

// The room's card links to it; in a room page, the room you are in doesn't.
function gmRoomCard(id, roomName, people) {
  // roomId only exists on the room page (estado.js); typeof is safe elsewhere.
  const here = typeof roomId === 'string' && roomId === id;
  const card = el(here ? 'div' : 'a', `gm-card${here ? ' here' : ''}`);
  if (!here) {
    card.href = `/room/${id}`;
    card.title = `Entrar em ${roomName}`;
    card.onclick = (e) => {
      if (typeof okToSwitchRoom === 'function' && !okToSwitchRoom()) e.preventDefault();
    };
  }
  const first = people[0];
  const who = el('span', 'gm-card-who');
  const name = el('span', 'gm-name ellipsis', people.length > 1 ? `${first.nick || 'Alguém'} e mais ${people.length - 1}` : first.nick || 'Alguém');
  name.style.setProperty('--c', colorFor(`m${first.membro}`));
  who.append(gmFace(first.nick, first.membro, 'tiny'), name);
  const line = el('span', 'gm-card-line');
  line.innerHTML = GM_VOICE_ICON; // fixed markup
  line.append(`${people.length} na call`);
  const text = el('span', 'gm-card-text');
  text.append(who, el('strong', 'gm-card-room ellipsis', roomName), line);
  // Up to four faces in a square, where Discord puts the album art.
  const art = el('span', `gm-card-art n${Math.min(people.length, 4)}`);
  art.setAttribute('aria-hidden', 'true');
  art.append(...people.slice(0, 4).map((p) => gmFace(p.nick, p.membro)));
  card.append(text, art);
  return card;
}

function groupMemberNodes(detail, now) {
  if (!detail?.membros) return [];
  const online = new Set(now?.online ?? []);
  const roomNames = new Map((detail.salas ?? []).map((r) => [r.id, r.nome]));
  const whereIs = new Map(); // member id → room id
  const active = [];
  for (const [id, people] of Object.entries(now?.salas ?? {})) {
    if (!people.length) continue;
    active.push([id, people]);
    for (const p of people) if (p.membro !== undefined && p.membro !== null) whereIs.set(p.membro, id);
  }
  const nodes = [];
  if (active.length) {
    nodes.push(el('h3', 'gm-title', `Atividade — ${active.length}`));
    const cards = el('div', 'gm-cards');
    cards.append(...active.map(([id, people]) => gmRoomCard(id, roomNames.get(id) ?? 'sala', people)));
    nodes.push(cards);
  }
  const row = (m, on) => {
    const li = el('li', `gm-row${on ? ' on' : ' offline'}`);
    const face = el('span', 'gm-face');
    face.append(gmFace(m.nick, m.id));
    if (on) face.append(el('span', 'gm-dot'));
    const text = el('span', 'gm-text');
    const top = el('span', 'gm-top');
    const name = el('span', 'gm-name ellipsis', m.nick || 'Sem nome');
    name.style.setProperty('--c', colorFor(`m${m.id}`));
    top.append(name);
    if (m.dono) top.append(el('span', 'gm-badge', 'dono'));
    if (m.voce) top.append(el('span', 'gm-you', 'você'));
    text.append(top);
    const room = on ? roomNames.get(whereIs.get(m.id)) : null;
    if (room) {
      const status = el('span', 'gm-status ellipsis');
      status.innerHTML = GM_VOICE_ICON; // fixed markup
      status.append(`em ${room}`);
      text.append(status);
    }
    li.append(face, text);
    li.title = m.usuario ? `${m.nick} · @${m.usuario}` : m.nick || '';
    return li;
  };
  const part = (title, people, on) => {
    if (!people.length) return [];
    const list = el('ul', 'gm-list');
    list.append(...people.map((m) => row(m, on)));
    return [el('h3', 'gm-title', `${title} — ${people.length}`), list];
  };
  // The owner first, then by name, like roles sort people in Discord.
  const sorted = [...detail.membros].sort((a, b) => (b.dono - a.dono) || (a.nick || '').localeCompare(b.nick || '', 'pt-BR'));
  nodes.push(
    ...part('Na call', sorted.filter((m) => online.has(m.id)), true),
    ...part('Offline', sorted.filter((m) => !online.has(m.id)), false),
  );
  return nodes;
}
