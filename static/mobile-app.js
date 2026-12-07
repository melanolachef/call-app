'use strict';

// Dedicated mobile app shell (mobile-design.html — "Mobile como app").
// Runs on both index.html (lobby, no active call) and room.html (active call
// that can be minimized to a green bar above the 3 bottom tabs).
// On screens wider than 760px this stays completely dormant so desktop layouts
// are untouched.

(() => {
  const mq = matchMedia('(max-width: 760px), (max-height: 500px) and (pointer: coarse)');
  const IS_ROOM = typeof roomId === 'string';
  const SHOW_MOBILE_SHARE = IS_ROOM;

  const ICONS = {
    groups: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="12" rx="1.5"/><path d="M8 20h8M12 16v4"/></svg>',
    shareScreen: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="12" rx="1.5"/><path d="M8 20h8M12 16v4M12 12V7M9.5 9.5L12 7l2.5 2.5"/></svg>',
    messages: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/></svg>',
    plus: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>',
    dots: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="19" cy="12" r="1.2"/></svg>',
    invite: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v12M7 8l5-5 5 5"/><path d="M5 13v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6"/></svg>',
    people: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="9" cy="8" r="3.5"/><path d="M3 20a6 6 0 0 1 12 0M16 4.5a3.5 3.5 0 0 1 0 7M21 20a6 6 0 0 0-4-5.6"/></svg>',
    voice: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16 9a4 4 0 0 1 0 6M19 6a8 8 0 0 1 0 12"/></svg>',
    mic: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/></svg>',
    micOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3M4 4l16 16"/></svg>',
    headphones: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 15v-3a8 8 0 0 1 16 0v3"/><rect x="3" y="14" width="4" height="6" rx="1"/><rect x="17" y="14" width="4" height="6" rx="1"/></svg>',
    headphonesOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 15v-3a8 8 0 0 1 16 0v3"/><rect x="3" y="14" width="4" height="6" rx="1"/><rect x="17" y="14" width="4" height="6" rx="1"/><path d="M3 3l18 18"/></svg>',
    camera: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="6" width="13" height="12" rx="2"/><path d="M16 10l5-3v10l-5-3"/></svg>',
    cameraOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="6" width="13" height="12" rx="2"/><path d="M16 10l5-3v10l-5-3M3 3l18 18"/></svg>',
    react: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M8 14a5 5 0 0 0 8 0M9 9h.01M15 9h.01"/></svg>',
    hangup: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 15c5-5 13-5 18 0l-2 3-4-2v-3a9 9 0 0 0-6 0v3l-4 2z"/></svg>',
    back: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M15 5l-7 7 7 7"/></svg>',
    chevronRight: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 6l6 6-6 6"/></svg>',
    search: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/></svg>',
    link: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 14a4 4 0 0 0 5.66 0l3-3a4 4 0 0 0-5.66-5.66l-1 1"/><path d="M14 10a4 4 0 0 0-5.66 0l-3 3a4 4 0 0 0 5.66 5.66l1-1"/></svg>',
    gear: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg>',
    close: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6L6 18M6 6l12 12"/></svg>',
  };

  const QUICK_REACTIONS = ['🔥', '😂', '👏', '😮', '💀', '❤️'];
  const NOISE_LABELS = { forte: 'IA forte', leve: 'IA leve', browser: 'Do aparelho', off: 'Desligada' };
  const THEME_LABELS = { escuro: 'Escuro', grafite: 'Grafite', 'meia-noite': 'Meia-noite' };

  const state = {
    tab: 'grupos', // 'grupos' | 'mensagens' | 'voce'
    groupId: null,
    groupNow: {}, // groupId -> /agora
    groupDetail: {}, // groupId -> /api/grupos/{id}
    openChannel: null, // { groupId, channelId }
    callOpen: IS_ROOM, // true while Call aberta overlay is open
    dmSearch: '',
    sheet: null, // { kind, onClose }
    stageBorrowed: false,
    stageHome: [], // [node, parent, nextSibling]
    queued: false,
    callPeople: [],
    callStartedAt: Date.now(),
  };

  // ---------- Build root markup ----------
  const root = el('div', 'm-app');
  root.id = 'mobile-app';
  root.innerHTML = `
    <div class="m-tabs-body">
      <section class="m-view m-view-grupos active" id="m-view-grupos" aria-label="Grupos">
        <nav class="m-rail" aria-label="Seus grupos">
          <button type="button" class="m-rail-logo" id="m-rail-dm" aria-label="Mensagens"><img src="/favicon.svg" alt=""></button>
          <span class="m-rail-sep" aria-hidden="true"></span>
          <div class="m-rail-list" id="m-rail-list"></div>
          <button type="button" class="m-rail-add" id="m-rail-add" aria-label="Criar ou entrar num grupo">${ICONS.plus}</button>
        </nav>
        <div class="m-group-col" id="m-group-col"></div>
      </section>

      <section class="m-view m-view-mensagens" id="m-view-mensagens" aria-label="Mensagens">
        <header class="m-msg-head">
          <h1>Mensagens</h1>
          <button type="button" class="m-pill-btn" id="m-msg-friends">${ICONS.people}<span>Amigos</span><span class="m-inline-badge" id="m-msg-req-badge" hidden></span></button>
          <button type="button" class="m-sq-btn" id="m-msg-add" aria-label="Adicionar amigo" title="Adicionar amigo">${ICONS.plus}</button>
        </header>
        <div class="m-search-wrap">
          <label class="m-search-box">
            ${ICONS.search}
            <input id="m-msg-search" placeholder="Buscar conversa ou amigo" autocomplete="off" aria-label="Buscar conversa ou amigo">
          </label>
        </div>
        <div class="m-scroll" id="m-msg-scroll">
          <section class="m-online-strip" id="m-online-strip" aria-label="Amigos online" hidden></section>
          <div class="m-dm-list" id="m-dm-list"></div>
        </div>
      </section>

      <section class="m-view m-view-voce" id="m-view-voce" aria-label="Você">
        <div class="m-scroll" id="m-voce-scroll"></div>
      </section>
    </div>

    <div class="m-call-bar" id="m-call-bar" hidden>
      <button type="button" class="m-call-bar-open" id="m-cb-open" aria-label="Abrir a call">
        <span class="m-cb-faces" id="m-cb-faces"></span>
        <span class="m-cb-text">
          <span class="m-cb-title" id="m-cb-title"></span>
          <span class="m-cb-sub" id="m-cb-sub"></span>
        </span>
      </button>
      <button type="button" class="m-cb-btn mic" id="m-cb-mic" aria-label="Microfone">${ICONS.mic}</button>
      <button type="button" class="m-cb-btn hangup" id="m-cb-leave" aria-label="Desconectar">${ICONS.hangup}</button>
    </div>

    <nav class="m-tabbar" id="m-tabbar" aria-label="Navegação principal">
      <button type="button" class="m-tab" data-mtab="grupos" aria-current="page">${ICONS.groups}<span>Grupos</span></button>
      <button type="button" class="m-tab" data-mtab="mensagens" aria-current="false">${ICONS.messages}<span>Mensagens</span><span class="m-tab-badge" id="m-tab-badge" hidden></span></button>
      <button type="button" class="m-tab" data-mtab="voce" aria-current="false"><span class="m-tab-avatar-wrap"><span class="avatar m-tab-avatar" id="m-tab-avatar"></span><span class="m-status-dot" id="m-tab-dot"></span></span><span>Você</span></button>
    </nav>

    <section class="m-channel-screen" id="m-channel-screen" aria-label="Canal de texto" hidden>
      <header class="m-ch-header">
        <button type="button" class="m-head-btn" id="m-ch-back" aria-label="Voltar para o grupo">${ICONS.back}</button>
        <span class="m-ch-header-hash" aria-hidden="true">#</span>
        <span class="m-ch-header-title">
          <strong id="m-ch-name"></strong>
          <span id="m-ch-group"></span>
        </span>
        <button type="button" class="m-head-btn" id="m-ch-people" aria-label="Pessoas do grupo">${ICONS.people}</button>
      </header>
      <button type="button" class="m-call-strip" id="m-ch-call-strip" hidden>
        <span class="m-call-strip-dot" aria-hidden="true"></span>
        <span class="m-call-strip-text" id="m-ch-call-text"></span>
        <span class="m-call-strip-open">Abrir${ICONS.chevronRight}</span>
      </button>
      <div class="m-ch-body" id="m-ch-body"></div>
    </section>

    <section class="m-call-screen" id="m-call-screen" aria-label="Call aberta" hidden>
      <header class="m-call-head">
        <button type="button" class="m-head-btn m-call-min" id="m-call-min" aria-label="Minimizar a call">${ICONS.chevronRight}</button>
        <span class="m-call-title">
          <span class="m-call-name">${ICONS.voice}<span id="m-call-room-name"></span></span>
          <span class="m-call-sub" id="m-call-sub"></span>
        </span>
        <button type="button" class="m-head-btn" id="m-call-share" aria-label="Compartilhar tela" title="Compartilhar tela" hidden>${ICONS.shareScreen}</button>
        <button type="button" class="m-head-btn" id="m-call-chat" aria-label="Chat do grupo" title="Chat do grupo" hidden>${ICONS.messages}</button>
        <button type="button" class="m-head-btn" id="m-call-invite" aria-label="Convidar para a call" title="Convidar para a call">${ICONS.invite}</button>
      </header>
      <div class="m-call-stage" id="m-call-stage"></div>
      <div class="m-call-dock">
        <div class="m-call-controls">
          <button type="button" class="m-call-btn" id="m-btn-mic" aria-label="Microfone"><span class="m-call-btn-ico">${ICONS.mic}</span><span class="m-call-btn-lbl">Microfone</span></button>
          <button type="button" class="m-call-btn" id="m-btn-deafen" aria-label="Fone"><span class="m-call-btn-ico">${ICONS.headphones}</span><span class="m-call-btn-lbl">Fone</span></button>
          <button type="button" class="m-call-btn" id="m-btn-cam" aria-label="Câmera"><span class="m-call-btn-ico">${ICONS.camera}</span><span class="m-call-btn-lbl">Câmera</span></button>
          <button type="button" class="m-call-btn" id="m-btn-react" aria-label="Reagir"><span class="m-call-btn-ico">${ICONS.react}</span><span class="m-call-btn-lbl">Reagir</span></button>
          <button type="button" class="m-call-btn danger" id="m-btn-leave" aria-label="Sair"><span class="m-call-btn-ico">${ICONS.hangup}</span><span class="m-call-btn-lbl">Sair</span></button>
        </div>
      </div>
    </section>

    <div class="m-sheet-wrap" id="m-sheet-wrap" hidden>
      <div class="m-sheet" role="dialog" aria-modal="true" aria-labelledby="m-sheet-title">
        <div class="m-sheet-handle" aria-hidden="true"></div>
        <div class="m-sheet-head">
          <h2 id="m-sheet-title"></h2>
          <button type="button" class="m-head-btn" id="m-sheet-close" aria-label="Fechar">${ICONS.close}</button>
        </div>
        <div class="m-sheet-body" id="m-sheet-body"></div>
      </div>
    </div>
  `;
  document.body.append(root);

  // ---------- Helpers ----------
  function roomCountsMap() {
    if (IS_ROOM && typeof hudCounts === 'object' && hudCounts) return hudCounts;
    if (typeof counts === 'object' && counts) return counts;
    return {};
  }

  function paintMobileAvatar(node, name, colorKey, photo) {
    paintAvatar(node, name, 1, photo);
    node.style.backgroundColor = photo ? '' : colorFor(String(colorKey || name || '?'));
    if (!photo) node.style.backgroundImage = 'none';
  }

  function currentNick() {
    if (IS_ROOM && typeof myNick === 'string' && myNick) return myNick;
    return load('nick') || account?.nick || '';
  }

  function currentPhoto() {
    if (IS_ROOM && typeof myPhoto === 'string') return myPhoto;
    return validPhoto(load('photo'));
  }

  function currentGroup() {
    if (!groups.length) return null;
    if (state.groupId) {
      const found = groups.find((g) => g.id === state.groupId);
      if (found) return found;
    }
    if (IS_ROOM) {
      const here = groupOfRoom(roomId);
      if (here) {
        state.groupId = here.group.id;
        return here.group;
      }
    }
    state.groupId = groups[0].id;
    return groups[0];
  }

  function roomShortName() {
    if (!IS_ROOM) return '';
    const here = groupOfRoom(roomId);
    return here ? here.room.nome : displayRoomName(roomId);
  }

  function callDurationText() {
    const secs = Math.max(0, Math.floor((Date.now() - state.callStartedAt) / 1000));
    const mins = Math.floor(secs / 60);
    if (mins < 1) return 'agora';
    if (mins < 60) return `${mins} min`;
    const h = Math.floor(mins / 60);
    const rem = mins % 60;
    return rem ? `${h} h ${rem} min` : `${h} h`;
  }

  function liveSharerName() {
    if (!IS_ROOM) return '';
    if (typeof isSharing === 'function' && isSharing()) return 'você ao vivo';
    if (typeof peers !== 'undefined') {
      for (const peer of peers.values()) {
        if (peer.sharing) return `${displayName(peer)} ao vivo`;
      }
    }
    return '';
  }

  function formatShortTime(seconds) {
    if (!seconds) return '';
    const d = new Date(seconds * 1000);
    const now = new Date();
    if (d.toDateString() === now.toDateString()) {
      return d.toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit' });
    }
    const yest = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
    if (d.toDateString() === yest.toDateString()) return 'ontem';
    const diffDays = (now - d) / 86_400_000;
    if (diffDays < 7) {
      return d.toLocaleDateString('pt-BR', { weekday: 'short' }).replace('.', '');
    }
    return d.toLocaleDateString('pt-BR', { day: '2-digit', month: '2-digit' });
  }

  function openProfileEditor() {
    if (IS_ROOM && typeof openProfile === 'function') {
      openProfile();
    } else if ($('edit')) {
      $('edit').click();
    }
  }

  function savedNoiseLabel() {
    const mode = IS_ROOM && typeof voice === 'object' ? voice.noise : (load('noiseMode') || (load('noiseSuppression') === 'off' ? 'off' : 'browser'));
    return NOISE_LABELS[mode] || 'Do aparelho';
  }

  function currentThemeLabel() {
    const t = typeof loadAppearance === 'function' ? loadAppearance().theme : 'escuro';
    return THEME_LABELS[t] || 'Escuro';
  }

  // ---------- Borrow room stage nodes into mobile Call aberta ----------
  function syncStageMount() {
    if (!IS_ROOM) return;
    const want = mq.matches;
    const host = $('m-call-stage');
    if (want && !state.stageBorrowed) {
      const nodes = [$('reconnect'), $('screens'), $('screens-dots'), $('tiles'), $('empty')].filter(Boolean);
      state.stageHome = nodes.map((n) => [n, n.parentNode, n.nextSibling]);
      nodes.forEach((n) => host.append(n));
      state.stageBorrowed = true;
    } else if (!want && state.stageBorrowed) {
      for (const [n, parent, next] of state.stageHome.reverse()) {
        if (parent) parent.insertBefore(n, next);
      }
      state.stageHome = [];
      state.stageBorrowed = false;
    }
  }

  // ---------- Group details & /agora polling ----------
  async function loadGroupMeta(id, force = false) {
    if (!id || !mq.matches || document.hidden) return;
    const [now, detail] = await Promise.all([
      fetchGroupNow(id),
      !force && state.groupDetail[id]
        ? state.groupDetail[id]
        : groupRequest('GET', `/api/grupos/${id}`).then((r) => (r.ok ? r.data : null)),
    ]);
    if (now) state.groupNow[id] = now;
    if (detail) state.groupDetail[id] = detail;
    queueRender();
  }

  setInterval(() => {
    if (!mq.matches || document.hidden) return;
    const g = currentGroup();
    if (g) loadGroupMeta(g.id, false);
    if (IS_ROOM && state.callOpen) renderCallChrome();
  }, 8_000);

  // Keep call timer fresh every 30s when in a room
  if (IS_ROOM) {
    setInterval(() => {
      if (mq.matches && state.callOpen) renderCallChrome();
    }, 30_000);
  }

  // ---------- Navigation ----------
  function setTab(tab) {
    state.tab = tab;
    state.openChannel = null;
    if (IS_ROOM) state.callOpen = false;
    groupChat.close();
    queueRender();
  }

  function openChannelScreen(groupId, channelId = null) {
    const g = groups.find((x) => x.id === groupId);
    if (!g) return;
    const ch = pickGroupChannel(g, channelId);
    state.groupId = g.id;
    state.tab = 'grupos';
    state.openChannel = { groupId: g.id, channelId: ch.id };
    if (IS_ROOM) state.callOpen = false;
    loadGroupMeta(g.id);
    queueRender();
  }

  function closeChannelScreen() {
    state.openChannel = null;
    groupChat.close();
    queueRender();
  }

  function setCallOpen(open) {
    if (!IS_ROOM) return;
    if (!open && typeof exitFullscreen === 'function') exitFullscreen();
    state.callOpen = open;
    if (!open) {
      const g = currentGroup();
      if (g) loadGroupMeta(g.id);
    }
    queueRender();
  }

  function minimizeToGroupChat() {
    if (!IS_ROOM) return;
    const here = groupOfRoom(roomId);
    if (here) {
      openChannelScreen(here.group.id, null);
    } else {
      setCallOpen(false);
    }
  }

  // ---------- Bottom sheet framework ----------
  function openSheet(kind, title, renderBody, onClose = null) {
    closeSheet();
    state.sheet = { kind, onClose };
    $('m-sheet-title').textContent = title;
    const body = $('m-sheet-body');
    body.replaceChildren();
    renderBody(body);
    $('m-sheet-wrap').hidden = false;
  }

  function closeSheet() {
    if (!state.sheet) return;
    const fn = state.sheet.onClose;
    state.sheet = null;
    $('m-sheet-wrap').hidden = true;
    $('m-sheet-body').replaceChildren();
    fn?.();
  }

  $('m-sheet-close').onclick = closeSheet;
  $('m-sheet-wrap').onclick = (e) => {
    if (e.target === $('m-sheet-wrap')) closeSheet();
  };

  // ---------- Sheet: Pessoas do grupo ----------
  function openGroupPeopleSheet(group) {
    if (!group) return;
    const render = (body) => {
      const detail = state.groupDetail[group.id];
      const now = state.groupNow[group.id] || (IS_ROOM && groupOfRoom(roomId)?.group.id === group.id ? groupNow : null);
      if (!detail) {
        body.append(el('p', 'muted', 'Carregando pessoas…'));
        loadGroupMeta(group.id, true).then(() => {
          if (state.sheet?.kind === 'people') {
            body.replaceChildren();
            render(body);
          }
        });
        return;
      }
      const nodes = groupMemberNodes(detail, now);
      if (!nodes.length) {
        body.append(el('p', 'muted', 'Nenhuma pessoa encontrada neste grupo.'));
        return;
      }
      body.append(...nodes);
    };
    openSheet('people', `Pessoas · ${group.nome}`, render);
  }

  // ---------- Sheet: Criar ou entrar num grupo ----------
  function openGroupAddSheet() {
    openSheet('group-add', 'Grupos', (body) => {
      const createForm = el('form', 'm-sheet-form');
      const nameInput = el('input', 'input');
      nameInput.maxLength = 32;
      nameInput.required = true;
      nameInput.placeholder = 'Nome do grupo novo';
      nameInput.autocomplete = 'off';
      createForm.append(el('strong', null, 'Criar grupo novo'), nameInput, el('button', 'btn primary', 'Criar grupo'));
      createForm.onsubmit = async (e) => {
        e.preventDefault();
        const g = await createGroup(nameInput.value);
        if (!g) return;
        state.groupId = g.id;
        closeSheet();
        queueRender();
        openGroup(g.id);
      };

      const sep = el('div', 'sep');

      const joinForm = el('form', 'm-sheet-form');
      const linkInput = el('input', 'input');
      linkInput.placeholder = 'Cole o link do convite';
      linkInput.autocomplete = 'off';
      joinForm.append(el('strong', null, 'Entrar com convite'), linkInput, el('button', 'btn', 'Entrar no grupo'));
      joinForm.onsubmit = async (e) => {
        e.preventDefault();
        const raw = linkInput.value.trim();
        const code = parseInvite(raw);
        if (!code) {
          const old = raw.match(/\/room\/([A-Za-z0-9_-]{1,64})/)?.[1];
          if (old && validRoomId(old)) {
            if (!IS_ROOM || okToLeave()) location.assign(`/room/${old}`);
            return;
          }
          toast('Esse link não parece um convite do CPX Call.');
          return;
        }
        const g = await acceptInvite(code);
        if (!g) return;
        state.groupId = g.id;
        closeSheet();
        queueRender();
      };

      body.append(createForm, sep, joinForm);
    });
  }

  // ---------- Sheet: Reagir + Soundpad (play-only on mobile) ----------
  function openReactSheet() {
    if (!IS_ROOM) return;
    const render = (body) => {
      body.append(el('p', 'm-sheet-sec-title', 'Reagir na tela'));
      const grid = el('div', 'm-react-grid');
      for (const emoji of QUICK_REACTIONS) {
        const b = el('button', 'm-react-btn', emoji);
        b.type = 'button';
        b.setAttribute('aria-label', `Reagir com ${emoji}`);
        b.onclick = () => {
          sendReaction(emoji);
          closeSheet();
        };
        grid.append(b);
      }
      body.append(grid);

      const soundHead = el('div', 'm-sheet-sec-title');
      soundHead.append(el('span', null, 'Soundpad'));
      if (typeof soundpad === 'object' && soundpad.playing) {
        const stopBtn = el('button', 'btn small danger', 'Parar');
        stopBtn.type = 'button';
        stopBtn.onclick = () => {
          stopSound();
          if (state.sheet?.kind === 'react') {
            body.replaceChildren();
            render(body);
          }
        };
        soundHead.append(stopBtn);
      }
      body.append(soundHead);

      const list = typeof soundpad === 'object' && Array.isArray(soundpad.list) ? soundpad.list : [];
      if (!list.length) {
        body.append(el('p', 'muted', 'Nenhum som salvo aqui. Crie, edite e configure atalhos no computador.'));
        return;
      }
      const sgrid = el('div', 'm-sound-grid');
      for (const s of list) {
        const playing = soundpad.playing?.id === s.id;
        const btn = el('button', `m-sound-btn${playing ? ' playing' : ''}`);
        btn.type = 'button';
        const dur = s.duration ? `${s.duration.toFixed(1)}s` : '';
        btn.append(el('span', 'ellipsis', s.name), el('small', null, playing ? 'tocando…' : dur));
        btn.onclick = () => {
          playSound(s);
          if (state.sheet?.kind === 'react') {
            body.replaceChildren();
            render(body);
          }
        };
        sgrid.append(btn);
      }
      body.append(sgrid);
      body.append(el('p', 'muted', 'Para criar, editar ou pôr atalhos nos sons, use o computador.'));
    };
    openSheet('react', 'Reagir e sons', render);
  }

  // ---------- Sheet: Amigos ----------
  function openFriendsSheet() {
    const render = (body) => {
      const requests = accountFriends?.recebidos ?? [];
      if (requests.length) {
        body.append(el('p', 'm-sheet-sec-title', `Pedidos recebidos (${requests.length})`));
        for (const f of requests) {
          const row = el('div', 'm-sheet-row');
          const av = el('span', 'avatar');
          av.textContent = initials(accountFriendName(f));
          av.style.background = colorFor(`u${f.id}`);
          const text = el('span', 'm-sheet-row-text');
          text.append(el('strong', null, accountFriendName(f)), el('span', null, `@${f.username}`));
          const yes = el('button', 'btn small primary', 'Aceitar');
          yes.type = 'button';
          yes.onclick = async () => {
            await friendAction('POST', `/api/amigos/${f.id}/aceitar`, null, `Agora você e ${accountFriendName(f)} são amigos.`);
            if (state.sheet?.kind === 'friends') {
              body.replaceChildren();
              render(body);
            }
          };
          const no = el('button', 'btn small ghost', 'Recusar');
          no.type = 'button';
          no.onclick = async () => {
            await friendAction('DELETE', `/api/amigos/${f.id}`);
            if (state.sheet?.kind === 'friends') {
              body.replaceChildren();
              render(body);
            }
          };
          row.append(av, text, yes, no);
          body.append(row);
        }
      }

      const people = collectFriends();
      body.append(el('p', 'm-sheet-sec-title', `Seus amigos (${people.length})`));
      if (!people.length) {
        body.append(el('p', 'muted', 'Nenhum amigo ainda. Toque em "+" para adicionar por @usuário ou código.'));
        return;
      }
      for (const p of people) {
        const row = el('div', 'm-sheet-row');
        const av = el('span', 'avatar');
        av.textContent = initials(p.name);
        av.style.background = colorFor(p.key);
        const text = el('span', 'm-sheet-row-text');
        const where = p.state === 'call'
          ? `em ${groupOfRoom(p.room)?.room.nome ?? displayRoomName(p.room)}`
          : p.state === 'online' ? 'online' : 'offline';
        text.append(el('strong', null, p.name), el('span', p.state !== 'off' ? 'online' : '', where));
        row.append(av, text);
        if (p.state === 'call' && canJoinRoom(p.room)) {
          const here = IS_ROOM && p.room === roomId;
          const go = el('button', `btn small ${here ? 'ghost' : 'primary'}`, here ? 'Abrir call' : 'Entrar');
          go.type = 'button';
          go.onclick = () => {
            closeSheet();
            if (here) setCallOpen(true);
            else if (!IS_ROOM || okToSwitchRoom()) location.assign(`/room/${p.room}`);
          };
          row.append(go);
        } else if (p.account) {
          const dm = el('button', 'btn small ghost', 'Mensagem');
          dm.type = 'button';
          dm.onclick = () => {
            closeSheet();
            openDm(p.account);
          };
          row.append(dm);
        }
        body.append(row);
      }
    };
    openSheet('friends', 'Amigos', render);
  }

  // ---------- Sheet: Adicionar amigo ----------
  function openAddFriendSheet() {
    openSheet('add-friend', 'Adicionar amigo', (body) => {
      const form = el('form', 'm-sheet-form');
      const hint = el('p', 'muted', account?.signedIn
        ? 'Digite o @usuário de quem tem conta, ou o código XXXX-XXXX.'
        : 'Cole o código de amigo (XXXX-XXXX) ou o link dele.');
      const input = el('input', 'input mono');
      input.placeholder = account?.signedIn ? '@usuario ou XXXX-XXXX' : 'XXXX-XXXX';
      input.autocomplete = 'off';
      const btn = el('button', 'btn primary', 'Adicionar');
      form.append(hint, input, btn);
      form.onsubmit = async (e) => {
        e.preventDefault();
        const value = input.value.trim();
        if (!value) return;
        const parsed = parseFriendInput(value);
        if (parsed) {
          const res = await addFriend(parsed.code, parsed.name);
          toast({ self: 'Esse é o seu próprio código.', exists: 'Já está nos seus amigos.', full: 'Limite de amigos atingido.', added: 'Amigo adicionado.' }[res]);
          if (res === 'added' || res === 'exists') {
            input.value = '';
            closeSheet();
          }
          return;
        }
        if (!account?.signedIn) {
          toast('Esse código não parece certo. Exemplo: 7K3F-9X2A.');
          return;
        }
        const data = await friendAction('POST', '/api/amigos', { username: value.replace(/^@/, '') });
        if (data) {
          toast(data.relacao === 'amigo' ? 'Agora vocês são amigos.' : `Pedido enviado para @${value.replace(/^@/, '')}.`);
          input.value = '';
          closeSheet();
        }
      };
      body.append(form);

      if (account?.signedIn && account.username) {
        const row = el('div', 'm-sheet-row');
        const text = el('span', 'm-sheet-row-text');
        text.append(el('strong', null, 'Seu @usuário'), el('span', 'mono', `@${account.username}`));
        const cp = el('button', 'btn small ghost', 'Copiar link');
        cp.type = 'button';
        cp.onclick = () => copyText(friendLinkFor(account.username), 'Link de amizade copiado.');
        row.append(text, cp);
        body.append(el('div', 'sep'), row);
      }

      if (friendsSupported) {
        const row = el('div', 'm-sheet-row');
        const text = el('span', 'm-sheet-row-text');
        const codeEl = el('span', 'mono', '…');
        text.append(el('strong', null, 'Seu código de amigo'), codeEl);
        myFriendCode().then((c) => { codeEl.textContent = formatFriendCode(c); });
        const cp = el('button', 'btn small ghost', 'Copiar link');
        cp.type = 'button';
        cp.onclick = async () => copyText(await friendLink(), 'Link do seu código copiado.');
        row.append(text, cp);
        body.append(row);
      }
    });
  }

  // ---------- Sheet: Voz e áudio (sem tecla para falar no celular) ----------
  function openVoiceSheet() {
    openSheet('voice', 'Voz e áudio', (body) => {
      const form = el('div', 'm-sheet-form');

      // Noise suppression
      const nsLabel = el('label', 'field');
      nsLabel.append(el('span', 'muted', 'Supressão de ruído'));
      const ns = el('select', 'select');
      for (const [val, lbl] of [['browser', 'Do aparelho (recomendado)'], ['leve', 'Leve (IA)'], ['forte', 'Forte (IA)'], ['off', 'Desligada']]) {
        const opt = el('option', null, lbl);
        opt.value = val;
        ns.append(opt);
      }
      ns.value = IS_ROOM && typeof voice === 'object' ? voice.noise : (load('noiseMode') || (load('noiseSuppression') === 'off' ? 'off' : 'browser'));
      ns.onchange = () => {
        save('noiseMode', ns.value);
        save('noiseModeExplicit', '1');
        save('noiseSuppression', '');
        if (IS_ROOM && typeof voice === 'object') {
          voice.noise = ns.value;
          if (typeof switchMic === 'function') switchMic();
        }
        queueRender();
      };
      nsLabel.append(ns);
      form.append(nsLabel);

      // Voice volume
      const volLabel = el('label', 'field');
      const volVal = IS_ROOM && typeof voice === 'object' ? voice.volume : Math.min(1, Math.max(0, Number(load('voiceVolume') || 1)));
      const volTitle = el('span', 'muted', `Volume das vozes (${Math.round(volVal * 100)}%)`);
      const vol = el('input');
      vol.type = 'range';
      vol.min = '0';
      vol.max = '1';
      vol.step = '0.05';
      vol.value = String(volVal);
      vol.oninput = () => {
        const v = Number(vol.value);
        volTitle.textContent = `Volume das vozes (${Math.round(v * 100)}%)`;
        save('voiceVolume', String(v));
        if (IS_ROOM && typeof voice === 'object') {
          voice.volume = v;
          if (typeof applyVoiceOutput === 'function') applyVoiceOutput();
        }
      };
      volLabel.append(volTitle, vol);
      form.append(volLabel);

      // Microphone list when mediaDevices available
      if (navigator.mediaDevices?.enumerateDevices) {
        const micLabel = el('label', 'field');
        micLabel.append(el('span', 'muted', 'Microfone'));
        const micSel = el('select', 'select');
        micSel.append(el('option', null, 'Padrão do aparelho'));
        micLabel.append(micSel);
        form.append(micLabel);
        navigator.mediaDevices.enumerateDevices().then((devices) => {
          const mics = devices.filter((d) => d.kind === 'audioinput');
          if (!mics.length) return;
          const saved = load('micId') || 'default';
          micSel.replaceChildren(...mics.map((d, i) => {
            const opt = el('option', null, d.label || `Microfone ${i + 1}`);
            opt.value = d.deviceId;
            opt.selected = d.deviceId === saved;
            return opt;
          }));
        }).catch(() => {});
        micSel.onchange = () => {
          save('micId', micSel.value);
          if (IS_ROOM && typeof voice === 'object') {
            voice.deviceId = micSel.value;
            if (typeof switchMic === 'function') switchMic();
          }
        };
      }

      form.append(el('p', 'muted', 'No celular a qualidade do vídeo ajusta sozinha e a tecla para falar fica escondida.'));
      body.append(form);
    });
  }

  // ---------- Sheet: Notificações ----------
  function openNotifySheet() {
    openSheet('notify', 'Notificações', (body) => {
      const soundRow = el('label', 'switch-row');
      const soundOn = IS_ROOM && typeof shareSoundOn === 'boolean' ? shareSoundOn : load('shareSound') !== 'off';
      const sw = el('input');
      sw.type = 'checkbox';
      sw.setAttribute('role', 'switch');
      sw.checked = soundOn;
      sw.onchange = () => {
        if (IS_ROOM && typeof setShareSound === 'function') setShareSound(sw.checked);
        else save('shareSound', sw.checked ? '' : 'off');
      };
      soundRow.append(el('span', null, 'Som quando alguém compartilha tela'), sw);
      body.append(soundRow);

      if (typeof Notification !== 'undefined') {
        const nRow = el('label', 'switch-row');
        const nSw = el('input');
        nSw.type = 'checkbox';
        nSw.setAttribute('role', 'switch');
        nSw.checked = Notification.permission === 'granted' && load('notify') !== 'off';
        nSw.onchange = async () => {
          if (nSw.checked && Notification.permission !== 'granted') {
            const perm = await Notification.requestPermission().catch(() => 'denied');
            if (perm !== 'granted') {
              nSw.checked = false;
              toast('O navegador bloqueou notificações para este site.');
              return;
            }
          }
          save('notify', nSw.checked ? 'on' : 'off');
        };
        nRow.append(el('span', null, 'Avisos de mensagens e telas'), nSw);
        body.append(nRow);
      } else {
        body.append(el('p', 'muted', 'Este navegador não suporta notificações em segundo plano.'));
      }
    });
  }

  // ---------- Sheet: Aparência ----------
  function openAppearanceSheet() {
    let putBack = null;
    openSheet('appearance', 'Aparência', (body) => {
      if (typeof renderAppearance === 'function') renderAppearance();
      const dlg = $('appearance');
      if (!dlg) return;
      const parts = [...dlg.querySelectorAll('.ap-section'), $('ap-reset')].filter(Boolean);
      const places = parts.map((n) => [n, n.parentNode, n.nextSibling]);
      const holder = el('div', 'settings-appearance');
      parts.forEach((n) => holder.append(n));
      body.append(holder);
      putBack = () => {
        for (const [n, parent, next] of places.reverse()) {
          if (parent) parent.insertBefore(n, next);
        }
        queueRender();
      };
    }, () => putBack?.());
  }

  // ---------- Sheet: Usar em outro aparelho ----------
  function openTransferSheet() {
    openSheet('transfer', 'Usar em outro aparelho', (body) => {
      body.append(el('p', 'muted', 'Leve seu código de amigo e sua lista de amigos para outro aparelho. Não mande esse texto para ninguém.'));
      const copyBtn = el('button', 'btn primary', 'Copiar para outro aparelho');
      copyBtn.type = 'button';
      copyBtn.onclick = () => copyText(exportFriends(), 'Copiado. Cole no outro aparelho em Você › Usar em outro aparelho.');
      body.append(copyBtn, el('div', 'sep'));

      const form = el('form', 'm-sheet-form');
      const input = el('input', 'input');
      input.placeholder = 'Colar o texto do outro aparelho';
      input.autocomplete = 'off';
      const applyBtn = el('button', 'btn', 'Usar este código e amigos');
      form.append(input, applyBtn);
      form.onsubmit = async (e) => {
        e.preventDefault();
        if (!input.value.trim()) return;
        if (!window.confirm('Usar o código e os amigos do outro aparelho neste aqui?')) return;
        if (await importFriends(input.value)) {
          toast('Pronto! Código e amigos importados.');
          closeSheet();
          queueRender();
        } else {
          toast('Esse texto não parece válido.');
        }
      };
      body.append(form);
    });
  }

  // ---------- Sheet: Privacidade e termos ----------
  function openLegalSheet() {
    openSheet('legal', 'Privacidade e termos', (body) => {
      body.append(el('p', 'muted', 'O CPX Call guarda o mínimo necessário. Sem anúncio, código aberto.'));
      const card = el('div', 'm-card-group');
      card.style.margin = '0';
      const linkRow = (label, href) => {
        const a = el('a', 'm-card-row');
        a.href = href;
        a.target = '_blank';
        a.rel = 'noopener';
        const val = el('span', 'm-card-row-val');
        val.innerHTML = ICONS.chevronRight;
        a.append(el('span', null, label), val);
        return a;
      };
      card.append(
        linkRow('Política de privacidade', '/privacidade'),
        el('div', 'm-card-sep'),
        linkRow('Termos de uso', '/termos'),
        el('div', 'm-card-sep'),
        linkRow('Apoiar o CPX Call', '/apoiar'),
        el('div', 'm-card-sep'),
        linkRow('Contato (e-mail)', 'mailto:cpxcallcontato@gmail.com'),
      );
      body.append(card);
    });
  }

  // ---------- Sheet: Online friend quick action ----------
  function openFriendActionSheet(person) {
    if (person.state === 'call' && canJoinRoom(person.room) && !person.account) {
      if (IS_ROOM && person.room === roomId) setCallOpen(true);
      else if (!IS_ROOM || okToSwitchRoom()) location.assign(`/room/${person.room}`);
      return;
    }
    if (person.state !== 'call' && person.account) {
      openDm(person.account);
      return;
    }
    openSheet('friend-action', person.name, (body) => {
      const where = groupOfRoom(person.room)?.room.nome ?? displayRoomName(person.room);
      if (person.state === 'call' && canJoinRoom(person.room)) {
        const here = IS_ROOM && person.room === roomId;
        const joinBtn = el('button', 'btn primary', here ? `Abrir a call (${where})` : `Entrar em ${where}`);
        joinBtn.type = 'button';
        joinBtn.onclick = () => {
          closeSheet();
          if (here) setCallOpen(true);
          else if (!IS_ROOM || okToSwitchRoom()) location.assign(`/room/${person.room}`);
        };
        body.append(joinBtn);
      }
      if (person.account) {
        const dmBtn = el('button', 'btn', 'Enviar mensagem');
        dmBtn.type = 'button';
        dmBtn.onclick = () => {
          closeSheet();
          openDm(person.account);
        };
        body.append(dmBtn);
      }
    });
  }

  // ---------- Render Screen 1: Grupos ----------
  function renderGrupos() {
    const countsMap = roomCountsMap();
    const selected = currentGroup();

    // Rail
    $('m-rail-list').replaceChildren(...groups.map((g) => {
      const active = selected?.id === g.id;
      const inCallGroup = IS_ROOM && groupOfRoom(roomId)?.group.id === g.id;
      const total = g.salas.reduce((sum, s) => {
        if (IS_ROOM && s.id === roomId && typeof peers !== 'undefined') {
          return sum + peers.size + (myId === null ? 0 : 1);
        }
        return sum + (countsMap[s.id] || 0);
      }, 0);
      const btn = el('button', `m-rail-item${active ? ' active' : ''}${total > 0 || inCallGroup ? ' has-activity' : ''}`);
      btn.type = 'button';
      paintGroupIcon(btn, g);
      if (!btn.classList.contains('has-icon')) {
        btn.style.backgroundColor = colorFor(`g${g.id}`);
        if (btn.firstChild?.nodeType === Node.TEXT_NODE) {
          btn.firstChild.textContent = initials(g.nome);
        }
      }
      btn.setAttribute('aria-label', g.nome);
      if (active) btn.setAttribute('aria-current', 'true');
      if (total > 0) btn.append(el('span', 'm-rail-badge', String(total)));
      btn.onclick = () => {
        state.groupId = g.id;
        loadGroupMeta(g.id);
        queueRender();
      };
      return btn;
    }));

    // Right column
    const col = $('m-group-col');
    if (!selected) {
      const box = el('div', 'm-empty-box');
      box.append(
        el('h2', null, 'Seus grupos'),
        el('p', null, groupsOn
          ? 'Crie um grupo para reunir os canais de texto e as salas de voz da galera, ou cole um convite.'
          : 'Grupos estão desligados neste servidor.'),
      );
      if (groupsOn) {
        const actions = el('div', 'm-empty-actions');
        const cBtn = el('button', 'btn primary', 'Criar grupo');
        cBtn.type = 'button';
        cBtn.onclick = openGroupAddSheet;
        actions.append(cBtn);
        box.append(actions);
      }
      col.replaceChildren(box);
      return;
    }

    const now = state.groupNow[selected.id] || (IS_ROOM && groupOfRoom(roomId)?.group.id === selected.id ? groupNow : null);
    const totalInCall = selected.salas.reduce((sum, s) => {
      if (IS_ROOM && s.id === roomId && typeof peers !== 'undefined') {
        return sum + peers.size + (myId === null ? 0 : 1);
      }
      const list = now?.salas?.[s.id];
      return sum + (Array.isArray(list) ? list.length : (countsMap[s.id] || 0));
    }, 0);

    // Header
    const head = el('div', 'm-group-head');
    const row1 = el('div', 'm-group-head-row');
    const optBtn = el('button', 'm-icon-ghost');
    optBtn.type = 'button';
    optBtn.setAttribute('aria-label', 'Opções do grupo');
    optBtn.innerHTML = ICONS.dots;
    optBtn.onclick = () => openGroup(selected.id);
    row1.append(el('h1', null, selected.nome), optBtn);

    const memberCount = Array.isArray(selected.membros) ? selected.membros.length : (Number(selected.membros) || 1);
    const subParts = [`${memberCount} ${memberCount === 1 ? 'pessoa' : 'pessoas'}`];
    if (totalInCall > 0) subParts.push(`${totalInCall} na call`);
    const sub = el('span', 'm-group-sub', subParts.join(' · '));

    const btns = el('div', 'm-group-btns');
    const invBtn = el('button', 'm-group-btn');
    invBtn.type = 'button';
    invBtn.innerHTML = `${ICONS.invite}<span>Convidar</span>`;
    invBtn.onclick = () => inviteToGroup(selected);
    const pplBtn = el('button', 'm-group-btn');
    pplBtn.type = 'button';
    pplBtn.innerHTML = `${ICONS.people}<span>Pessoas</span>`;
    pplBtn.onclick = () => openGroupPeopleSheet(selected);
    btns.append(invBtn, pplBtn);

    head.append(row1, sub, btns);

    // Channels scroll
    const scroll = el('div', 'm-scroll');
    const chBox = el('div', 'm-channels');

    // TEXTO category
    const textCat = el('div', 'm-cat');
    textCat.append(el('span', null, 'TEXTO'));
    if (selected.dono) {
      const addCh = el('button', 'm-cat-add');
      addCh.type = 'button';
      addCh.setAttribute('aria-label', 'Criar canal de texto');
      addCh.innerHTML = ICONS.plus;
      addCh.onclick = async () => {
        const name = window.prompt('Nome do canal de texto novo:');
        if (!name?.trim()) return;
        const res = await groupRequest('POST', `/api/grupos/${selected.id}/canais`, { nome: name.trim() });
        if (!res.ok) return toast(res.data.error || 'Não deu para criar o canal.', 4000);
        const newest = res.data.canais?.[res.data.canais.length - 1];
        putGroup(res.data);
        if (newest) openChannelScreen(selected.id, newest.id);
      };
      textCat.append(addCh);
    }
    chBox.append(textCat);

    for (const ch of groupChannels(selected)) {
      const btn = el('button', 'm-ch-row active');
      btn.type = 'button';
      btn.append(el('span', 'm-ch-hash', '#'), el('span', 'm-ch-name', ch.nome));
      btn.onclick = () => openChannelScreen(selected.id, ch.id);
      chBox.append(btn);
    }

    // SALAS DE VOZ category
    const voiceCat = el('div', 'm-cat');
    voiceCat.append(el('span', null, 'SALAS DE VOZ'));
    if (selected.dono) {
      const addRoom = el('button', 'm-cat-add');
      addRoom.type = 'button';
      addRoom.setAttribute('aria-label', 'Criar sala de voz');
      addRoom.innerHTML = ICONS.plus;
      addRoom.onclick = async () => {
        const name = window.prompt('Nome da sala de voz nova:');
        if (!name?.trim()) return;
        const res = await groupRequest('POST', `/api/grupos/${selected.id}/salas`, { nome: name.trim() });
        if (!res.ok) return toast(res.data.error || 'Não deu para criar a sala.', 4000);
        putGroup(res.data);
      };
      voiceCat.append(addRoom);
    }
    chBox.append(voiceCat);

    for (const room of selected.salas) {
      const here = IS_ROOM && room.id === roomId;
      let people = [];
      if (here && state.callPeople.length) {
        people = state.callPeople.map((p) => ({
          pid: p.id,
          name: p.self ? 'você' : p.name,
          avatarName: p.name,
          photo: p.photo,
          key: p.id,
          live: p.self ? (typeof isSharing === 'function' && isSharing()) : p.status?.[1] === 'live',
          muted: !!p.voiceIn && !!p.voiceMuted,
          speaking: !!p.speaking,
        }));
      } else {
        const remote = now?.salas?.[room.id] ?? [];
        people = remote.map((p) => ({
          pid: null,
          name: p.nick || 'Alguém',
          avatarName: p.nick || 'Alguém',
          photo: '',
          key: `m${p.membro ?? p.nick}`,
          live: false,
          muted: false,
          speaking: false,
        }));
      }
      const n = people.length || (countsMap[room.id] || 0);
      const row = el(here ? 'button' : 'a', `m-ch-row${here ? ' current-room' : n > 0 ? ' busy' : ''}`);
      if (here) {
        row.type = 'button';
        row.onclick = () => setCallOpen(true);
      } else {
        row.href = `/room/${room.id}`;
        row.onclick = (e) => {
          if (IS_ROOM && !okToSwitchRoom()) e.preventDefault();
        };
      }
      const ico = el('span', 'm-ch-voice-icon');
      ico.innerHTML = ICONS.voice;
      row.append(ico, el('span', 'm-ch-name', room.nome));
      if (n > 0) row.append(el('span', 'm-ch-count', String(n)));
      chBox.append(row);

      for (const p of people) {
        const pRow = el('div', 'm-ch-person');
        const av = el('span', `avatar${p.speaking ? ' speaking' : ''}`);
        av.setAttribute('aria-hidden', 'true');
        if (p.pid !== null) av.dataset.pid = String(p.pid);
        paintMobileAvatar(av, p.avatarName, p.avatarName, p.photo);
        const meta = el('span', 'm-ch-person-meta');
        if (p.live) meta.append(el('span', 'm-live-pill', 'AO VIVO'));
        if (p.muted) {
          const m = el('span', 'm-muted-ico');
          m.innerHTML = ICONS.micOff;
          meta.append(m);
        }
        pRow.append(av, el('span', 'm-ch-person-name', p.name), meta);
        chBox.append(pRow);
      }
    }

    scroll.append(chBox);
    col.replaceChildren(head, scroll);
  }

  // ---------- Render Screen 2: #geral ----------
  function renderChannelScreen() {
    const screen = $('m-channel-screen');
    if (!state.openChannel || state.callOpen) {
      screen.hidden = true;
      return;
    }
    const g = groups.find((x) => x.id === state.openChannel.groupId);
    if (!g) {
      state.openChannel = null;
      screen.hidden = true;
      return;
    }
    const ch = pickGroupChannel(g, state.openChannel.channelId);
    state.openChannel.channelId = ch.id;
    $('m-ch-name').textContent = ch.nome;
    $('m-ch-group').textContent = g.nome;
    screen.hidden = false;

    // Active call strip inside #geral
    const strip = $('m-ch-call-strip');
    if (IS_ROOM) {
      strip.hidden = false;
      const live = liveSharerName();
      const text = $('m-ch-call-text');
      text.replaceChildren('Na call em ', el('b', null, roomShortName()), live ? ` · ${live}` : '');
    } else {
      strip.hidden = true;
    }

    groupChat.mount($('m-ch-body'));
    groupChat.open(g, ch.id);
  }

  // ---------- Render Screen 3: Call aberta + Minimized Green Bar ----------
  function renderCallChrome() {
    const callScreen = $('m-call-screen');
    const callBar = $('m-call-bar');
    if (!IS_ROOM) {
      callScreen.hidden = true;
      callBar.hidden = true;
      root.classList.remove('has-call-bar');
      return;
    }

    const here = groupOfRoom(roomId);
    const rName = roomShortName();
    const live = liveSharerName();
    const count = state.callPeople.length || (typeof peers !== 'undefined' ? peers.size + (myId === null ? 0 : 1) : 1);

    // Full-screen Call aberta
    callScreen.hidden = !state.callOpen;
    if (state.callOpen) {
      $('m-call-room-name').textContent = rName;
      const subPrefix = here ? here.group.nome : `${count}/${typeof maxPeers === 'number' ? maxPeers : 12}`;
      $('m-call-sub').textContent = `${subPrefix} · ${callDurationText()}`;

      // Chat button -> #geral (only when room belongs to a group)
      $('m-call-chat').hidden = !here;

      // Screen share button on mobile (Android + iOS)
      const shareBtn = $('m-call-share');
      shareBtn.hidden = !SHOW_MOBILE_SHARE;
      if (SHOW_MOBILE_SHARE) {
        const sharing = typeof isSharing === 'function' && isSharing();
        shareBtn.disabled = myId === null;
        shareBtn.classList.toggle('sharing', sharing);
        shareBtn.setAttribute('aria-pressed', String(sharing));
        shareBtn.setAttribute('aria-label', sharing ? 'Parar compartilhamento' : 'Compartilhar tela');
        shareBtn.title = sharing ? 'Parar compartilhamento' : 'Compartilhar tela';
      }

      // 5 big bottom buttons
      const joined = typeof voice === 'object' && voice.joined;
      const muted = typeof voice === 'object' && (voice.muted || voice.deafened);
      const deaf = typeof voice === 'object' && voice.deafened;
      const camOn = typeof cam === 'object' && !!cam.track;

      const bMic = $('m-btn-mic');
      bMic.className = `m-call-btn${joined ? (muted ? ' danger' : ' on') : ''}`;
      bMic.querySelector('.m-call-btn-ico').innerHTML = joined && muted ? ICONS.micOff : ICONS.mic;
      bMic.querySelector('.m-call-btn-lbl').textContent = !joined ? 'Falar' : muted ? 'Mudo' : 'Microfone';

      const bDeaf = $('m-btn-deafen');
      bDeaf.className = `m-call-btn${deaf ? ' danger' : ''}`;
      bDeaf.disabled = !joined;
      bDeaf.querySelector('.m-call-btn-ico').innerHTML = deaf ? ICONS.headphonesOff : ICONS.headphones;
      bDeaf.querySelector('.m-call-btn-lbl').textContent = deaf ? 'Sem som' : 'Fone';

      const bCam = $('m-btn-cam');
      bCam.className = `m-call-btn${camOn ? ' on' : ''}`;
      bCam.disabled = myId === null || !navigator.mediaDevices?.getUserMedia;
      bCam.querySelector('.m-call-btn-ico').innerHTML = camOn ? ICONS.camera : ICONS.cameraOff;
    }

    // Minimized green call bar above the 3 tabs
    const showBar = !state.callOpen && !state.openChannel;
    callBar.hidden = !showBar;
    root.classList.toggle('has-call-bar', showBar);
    if (showBar) {
      $('m-cb-title').textContent = rName;
      $('m-cb-sub').textContent = live ? `${count} na call · ${live}` : `${count} na call`;

      // Up to 3 avatars
      const faces = state.callPeople.slice(0, 3).map((p) => {
        const av = el('span', `avatar${p.speaking ? ' speaking' : ''}`);
        av.setAttribute('aria-hidden', 'true');
        if (p.id !== null && p.id !== undefined) av.dataset.pid = String(p.id);
        paintMobileAvatar(av, p.name, p.name, p.photo);
        return av;
      });
      $('m-cb-faces').replaceChildren(...faces);

      const joined = typeof voice === 'object' && voice.joined;
      const muted = typeof voice === 'object' && (voice.muted || voice.deafened);
      const cbMic = $('m-cb-mic');
      cbMic.className = `m-cb-btn mic${!joined ? ' idle' : muted ? ' muted' : ''}`;
      cbMic.innerHTML = joined && muted ? ICONS.micOff : ICONS.mic;
      cbMic.setAttribute('aria-label', !joined ? 'Entrar na voz' : muted ? 'Ligar microfone' : 'Desligar microfone');
    }
  }

  // ---------- Render Screen 4: Mensagens ----------
  function renderMensagens() {
    const people = collectFriends();
    const reqCount = accountFriends?.recebidos?.length || 0;
    const reqBadge = $('m-msg-req-badge');
    reqBadge.hidden = reqCount === 0;
    reqBadge.textContent = String(reqCount);

    const needle = state.dmSearch.trim().toLowerCase();
    const hit = (p) => !needle || p.name.toLowerCase().includes(needle) || p.sub.toLowerCase().includes(needle);

    // Online strip
    const online = people.filter((p) => p.state !== 'off' && hit(p));
    const strip = $('m-online-strip');
    strip.hidden = online.length === 0;
    strip.replaceChildren(...online.map((p) => {
      const btn = el('button', 'm-online-item');
      btn.type = 'button';
      const av = el('span', `avatar m-online-avatar${p.live ? ' ring-live' : p.state === 'call' ? ' ring-call' : ''}`);
      av.textContent = initials(p.name);
      av.style.background = colorFor(p.key);
      const where = p.state === 'call'
        ? `em ${groupOfRoom(p.room)?.room.nome ?? displayRoomName(p.room)}`
        : 'online';
      const subCls = p.live ? 'live' : p.state === 'call' ? 'call' : '';
      btn.append(av, el('span', 'm-online-name', p.name), el('span', `m-online-sub ${subCls}`.trim(), where));
      btn.onclick = () => openFriendActionSheet(p);
      return btn;
    }));

    // DM list (account friends sorted by unread + most recent DM + online)
    const dmList = $('m-dm-list');
    const dmFriends = people.filter((p) => p.account && hit(p)).sort((a, b) => {
      const aAt = a.account.ultima_em || 0;
      const bAt = b.account.ultima_em || 0;
      if (a.unread !== b.unread) return b.unread - a.unread;
      if (aAt !== bAt) return bAt - aAt;
      const rank = { call: 0, online: 1, off: 2 };
      return rank[a.state] - rank[b.state] || a.name.localeCompare(b.name, 'pt-BR');
    });

    if (!dmFriends.length) {
      const empty = el('div', 'm-empty-box');
      if (account && !account.signedIn) {
        empty.append(
          el('h2', null, 'Mensagens diretas'),
          el('p', null, 'Entre com o Google para conversar por mensagem direta com seus amigos.'),
        );
        const btn = el('a', 'btn primary', 'Entrar com Google');
        btn.href = signInUrl();
        empty.append(btn);
      } else {
        empty.append(
          el('p', null, needle
            ? 'Nenhuma conversa com esse nome.'
            : 'Nenhuma conversa ainda. Adicione um amigo no botão "+" lá em cima para mandar mensagem.'),
        );
      }
      dmList.replaceChildren(empty);
      return;
    }

    dmList.replaceChildren(...dmFriends.map((p) => {
      const f = p.account;
      const row = el('button', `m-dm-row${p.unread ? ' unread' : ''}`);
      row.type = 'button';

      const avWrap = el('span', 'm-dm-avatar-wrap');
      const av = el('span', 'avatar m-dm-avatar');
      av.textContent = initials(p.name);
      av.style.background = colorFor(p.key);
      avWrap.append(av, el('span', `m-status-dot${p.state === 'off' ? ' off' : ''}`));

      const body = el('span', 'm-dm-body');
      const top = el('span', 'm-dm-top');
      top.append(el('span', 'm-dm-name', p.name));
      if (f.ultima_em) top.append(el('span', 'm-dm-time', formatShortTime(f.ultima_em)));

      const bottom = el('span', 'm-dm-bottom');
      const previewText = f.ultima_msg
        ? `${f.ultima_minha ? 'Você: ' : ''}${f.ultima_msg}`
        : (p.state === 'call' ? `em ${groupOfRoom(p.room)?.room.nome ?? displayRoomName(p.room)}` : p.sub);
      bottom.append(el('span', 'm-dm-preview', previewText));
      if (p.unread) bottom.append(el('span', 'm-dm-unread', String(p.unread)));

      body.append(top, bottom);
      row.append(avWrap, body);
      row.onclick = () => openDm(f);
      return row;
    }));
  }

  // ---------- Render Screen 5: Você ----------
  function renderVoce() {
    const scroll = $('m-voce-scroll');
    const name = currentNick() || 'Escolher nick';
    const inv = isInvisible();

    const banner = el('div', 'm-me-banner');
    paintBanner(banner, validBannerColor(load('bannerColor')) || '#2F4A3A', validBannerImage(load('bannerImage')));

    const head = el('div', 'm-me-head');
    const avRow = el('div', 'm-me-avatar-row');
    const avFrame = el('span', 'm-me-avatar-frame');
    const av = el('span', 'avatar m-me-avatar');
    paintMobileAvatar(av, name, name, currentPhoto());
    avFrame.append(av);
    const editBtn = el('button', 'm-me-edit', 'Editar perfil');
    editBtn.type = 'button';
    editBtn.onclick = openProfileEditor;
    avRow.append(avFrame, editBtn);

    const names = el('div', 'm-me-names');
    names.append(
      el('strong', null, name),
      el('span', null, account?.signedIn && account.username ? `@${account.username}` : 'sem conta'),
    );

    const statusBtn = el('button', 'm-me-status-btn');
    statusBtn.type = 'button';
    statusBtn.append(
      el('span', `m-me-status-sq${inv ? ' inv' : ''}`),
      el('span', null, inv ? 'Invisível' : 'Online'),
      el('span', 'm-me-status-hint', inv ? 'trocar para online' : 'trocar para invisível'),
    );
    statusBtn.onclick = () => {
      setInvisible(!isInvisible());
      queueRender();
    };
    head.append(avRow, names, statusBtn);

    const makeRow = (iconSvg, label, valueText, mono, onClick) => {
      const btn = el('button', 'm-card-row');
      btn.type = 'button';
      const ico = el('span', 'm-card-row-ico');
      ico.innerHTML = iconSvg;
      const val = el('span', 'm-card-row-val');
      if (valueText !== null) val.append(el('span', mono ? 'mono' : '', valueText));
      val.insertAdjacentHTML('beforeend', ICONS.chevronRight);
      btn.append(ico, el('span', null, label), val);
      btn.onclick = onClick;
      return btn;
    };

    const card1 = el('div', 'm-card-group');
    if (friendsSupported) {
      const codeRow = makeRow(ICONS.people, 'Seu código de amigo', '…', true, async () => {
        copyText(await friendLink(), 'Link do seu código copiado. Mande para os amigos.');
      });
      myFriendCode().then((c) => {
        const span = codeRow.querySelector('.mono');
        if (span) span.textContent = formatFriendCode(c);
      });
      card1.append(codeRow, el('div', 'm-card-sep'));
    }
    card1.append(
      makeRow(ICONS.mic, 'Voz e áudio', savedNoiseLabel(), false, openVoiceSheet),
      el('div', 'm-card-sep'),
      makeRow(ICONS.messages, 'Notificações', null, false, openNotifySheet),
      el('div', 'm-card-sep'),
      makeRow(ICONS.react, 'Aparência', currentThemeLabel(), false, openAppearanceSheet),
    );

    const card2 = el('div', 'm-card-group');
    if (friendsSupported) {
      card2.append(
        makeRow(ICONS.link, 'Usar em outro aparelho', null, false, openTransferSheet),
        el('div', 'm-card-sep'),
      );
    }
    card2.append(makeRow(ICONS.gear, 'Privacidade e termos', null, false, openLegalSheet));

    const nodes = [banner, head, card1, card2];

    if (account?.signedIn) {
      const out = el('button', 'm-logout-btn', 'Sair da conta');
      out.type = 'button';
      out.onclick = async () => {
        if (!window.confirm('Sair da sua conta neste aparelho?')) return;
        await accountRequest('POST', '/auth/sair');
        if (typeof loadAccount === 'function') await loadAccount();
        toast('Você saiu da conta neste aparelho.');
        queueRender();
      };
      nodes.push(out);
    } else if (account) {
      const signIn = el('button', 'm-logout-btn signin', 'Entrar com Google');
      signIn.type = 'button';
      signIn.onclick = () => location.assign(signInUrl());
      nodes.push(signIn);
    }

    scroll.replaceChildren(...nodes);
  }

  // ---------- Render Tab Bar + Badges ----------
  function renderTabbar() {
    const hideTabbar = state.callOpen || !!state.openChannel;
    $('m-tabbar').hidden = hideTabbar;
    for (const btn of root.querySelectorAll('.m-tab')) {
      const on = btn.dataset.mtab === state.tab;
      btn.setAttribute('aria-current', on ? 'page' : 'false');
    }
    for (const name of ['grupos', 'mensagens', 'voce']) {
      $(`m-view-${name}`).classList.toggle('active', state.tab === name);
    }

    // Unread DM + friend requests badge on Mensagens tab
    const dmUnread = (accountFriends?.amigos ?? []).reduce((s, f) => s + (f.nao_lidas || 0), 0);
    const reqs = accountFriends?.recebidos?.length || 0;
    const total = dmUnread + reqs;
    const badge = $('m-tab-badge');
    badge.hidden = total === 0;
    badge.textContent = total > 99 ? '99+' : String(total);

    // User avatar & status dot on Você tab
    paintMobileAvatar($('m-tab-avatar'), currentNick() || '?', currentNick() || '?', currentPhoto());
    $('m-tab-dot').className = `m-status-dot${isInvisible() ? ' inv' : ''}`;
  }

  // ---------- Main render loop ----------
  function renderAll() {
    state.queued = false;
    syncStageMount();
    if (!mq.matches) {
      if (state.openChannel) {
        state.openChannel = null;
        groupChat.close();
      }
      return;
    }
    renderTabbar();
    renderCallChrome();
    renderChannelScreen();
    if (state.tab === 'grupos') renderGrupos();
    else if (state.tab === 'mensagens') renderMensagens();
    else if (state.tab === 'voce') renderVoce();
  }

  function queueRender() {
    if (state.queued) return;
    state.queued = true;
    requestAnimationFrame(renderAll);
  }

  // ---------- Wire UI events ----------
  for (const btn of root.querySelectorAll('.m-tab')) {
    btn.onclick = () => setTab(btn.dataset.mtab);
  }
  $('m-rail-dm').onclick = () => setTab('mensagens');
  $('m-rail-add').onclick = openGroupAddSheet;

  $('m-ch-back').onclick = closeChannelScreen;
  $('m-ch-people').onclick = () => {
    const g = groups.find((x) => x.id === state.openChannel?.groupId);
    openGroupPeopleSheet(g);
  };
  $('m-ch-call-strip').onclick = () => setCallOpen(true);

  $('m-msg-friends').onclick = openFriendsSheet;
  $('m-msg-add').onclick = openAddFriendSheet;
  $('m-msg-search').oninput = () => {
    state.dmSearch = $('m-msg-search').value;
    renderMensagens();
  };

  // Call controls (when on room.html)
  $('m-call-min').onclick = () => setCallOpen(false);
  $('m-call-chat').onclick = minimizeToGroupChat;
  $('m-call-invite').onclick = () => {
    if (IS_ROOM && typeof invite === 'function') invite();
  };
  $('m-call-share').onclick = () => {
    if (!SHOW_MOBILE_SHARE) return;
    if (typeof isSharing === 'function' && isSharing()) {
      stopShare();
      return;
    }
    if (typeof canShare !== 'boolean' || !canShare) {
      if (typeof toast === 'function') {
        toast('Este navegador no celular não libera compartilhamento de tela. Tente no Chrome atualizado ou Safari (iOS).', 6000);
      }
      return;
    }
    if (typeof startShare === 'function') startShare();
  };

  const handleMicToggle = () => {
    if (!IS_ROOM) return;
    if (typeof voice === 'object' && !voice.joined) joinVoice();
    else if (typeof micClick === 'function') micClick();
  };
  const handleLeaveCall = () => {
    if (!IS_ROOM) return;
    if (typeof okToLeave === 'function' && !okToLeave()) return;
    if (typeof goToLobby === 'function') goToLobby();
  };

  $('m-btn-mic').onclick = handleMicToggle;
  $('m-btn-deafen').onclick = () => {
    if (IS_ROOM && typeof setDeafened === 'function') setDeafened(!voice.deafened);
  };
  $('m-btn-cam').onclick = () => {
    if (!IS_ROOM) return;
    if (typeof cam === 'object' && cam.track) stopCamera();
    else if (typeof startCamera === 'function') startCamera();
  };
  $('m-btn-react').onclick = openReactSheet;
  $('m-btn-leave').onclick = handleLeaveCall;

  $('m-cb-open').onclick = () => setCallOpen(true);
  $('m-cb-mic').onclick = handleMicToggle;
  $('m-cb-leave').onclick = handleLeaveCall;

  // ---------- Subscribe to app data events ----------
  window.addEventListener('groups-changed', () => {
    const g = currentGroup();
    if (g && mq.matches) loadGroupMeta(g.id, false);
    queueRender();
  });
  window.addEventListener('lobby-changed', queueRender);
  window.addEventListener('friends-changed', queueRender);
  window.addEventListener('account-friends-changed', queueRender);
  window.addEventListener('friends-presence-changed', queueRender);
  onAccountChange(queueRender);
  if (IS_ROOM && typeof syncOnline === 'function') {
    onAccountChange(syncOnline);
    window.addEventListener('friends-changed', syncOnline);
  }
  mq.addEventListener('change', () => {
    syncStageMount();
    queueRender();
  });

  // Expose hook for room/interface.js + room/sessao.js
  window.mobileApp = {
    syncCall(people) {
      state.callPeople = Array.isArray(people) ? people : [];
      if (mq.matches) queueRender();
    },
    setCallStart(ts) {
      state.callStartedAt = ts;
      if (mq.matches) queueRender();
    },
    isActive() {
      return mq.matches;
    },
    openChannel: openChannelScreen,
  };

  // Initial load of active group details on mobile
  if (mq.matches) {
    const g = currentGroup();
    if (g) loadGroupMeta(g.id, true);
  }
  queueRender();
})();
