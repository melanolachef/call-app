// The overlay window's page (overlay.html). The app calls cpxOverlay.update()
// with what the room page sent: { kind: 'show', corner }, { kind: 'people',
// people: [{ id, name, photo, muted }] } or { kind: 'speaking', ids }.
(() => {
  const list = document.getElementById('list');
  const MIC_OFF = '<svg class="muted-icon" viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3M4 4l16 16"/></svg>';
  let speaking = new Set();
  // Only our own data: URLs or https photos (the room already checked them).
  const safePhoto = (p) => typeof p === 'string' && /^(data:image\/(png|jpe?g|gif|webp);base64,[A-Za-z0-9+/=]+|https:\/\/[^\s"'()\\]+)$/.test(p);

  function initials(name) {
    const words = String(name || '?').trim().split(/\s+/);
    const chars = words.length > 1 ? [Array.from(words[0])[0], Array.from(words[1])[0]] : Array.from(words[0] || '?').slice(0, 1);
    return chars.join('').toUpperCase();
  }

  function paintSpeaking() {
    for (const li of list.children) li.classList.toggle('speaking', speaking.has(Number(li.dataset.id)));
  }

  function setPeople(people) {
    list.replaceChildren(...people.slice(0, 12).map((p) => {
      const li = document.createElement('li');
      li.dataset.id = String(p.id);
      const face = document.createElement('span');
      face.className = 'face';
      if (safePhoto(p.photo)) face.style.backgroundImage = `url("${p.photo}")`;
      else face.textContent = initials(p.name);
      const name = document.createElement('span');
      name.className = 'name';
      name.textContent = String(p.name || 'Alguém').slice(0, 40);
      li.append(face, name);
      if (p.muted) li.insertAdjacentHTML('beforeend', MIC_OFF); // fixed markup
      return li;
    }));
    paintSpeaking();
  }

  window.cpxOverlay = {
    update(message) {
      if (!message || typeof message !== 'object') return;
      if (message.kind === 'show') {
        const corner = ['tl', 'tr', 'bl', 'br', 'mid'].includes(message.corner) ? message.corner : 'tl';
        document.body.classList.toggle('mid', corner === 'mid');
        document.body.classList.toggle('right', corner !== 'mid' && corner[1] === 'r');
        document.body.classList.toggle('bottom', corner !== 'mid' && corner[0] === 'b');
      } else if (message.kind === 'people' && Array.isArray(message.people)) {
        setPeople(message.people);
      } else if (message.kind === 'speaking' && Array.isArray(message.ids)) {
        speaking = new Set(message.ids.map(Number));
        paintSpeaking();
      }
    },
  };
})();
