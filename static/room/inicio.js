// ---------- início ----------

// "churrasco-k3f9x2": the name in bold, the random suffix (what keeps the
// room private) dimmed. A group room shows "Grupo · sala".
function paintRoomTag() {
  const tag = $('room-tag');
  const match = /^(.+)-([a-z0-9]{6})$/.exec(roomId);
  if (isGroupRoom(roomId) || !match) {
    tag.replaceChildren(el('b', null, displayRoomName(roomId)));
  } else {
    tag.replaceChildren(el('b', null, match[1]), el('span', null, `-${match[2]}`));
  }
  tag.title = displayRoomName(roomId);
  // On phones the box is narrow: the room's name would be cut ("Mensagem para c…").
  chatInput.placeholder = mobile.matches ? 'Mensagem' : `Mensagem para ${displayRoomName(roomId)}`;
}
paintRoomTag();
window.addEventListener('groups-changed', () => {
  paintRoomTag();
  refresh();
});
const touchScreen = matchMedia('(pointer: coarse)').matches;
if (touchScreen) {
  $('empty-hint').textContent = 'Ninguém está compartilhando. Toque em Compartilhar tela para mostrar a sua; toque duas vezes numa tela para abrir em tela cheia.';
}
if (!canShare) {
  document.body.classList.add('no-share');
  if (!window.isSecureContext) {
    shareBtn.title = 'Compartilhar tela exige HTTPS ou localhost';
    $('empty-hint').textContent = 'Neste endereço o navegador não deixa compartilhar a tela (precisa de HTTPS ou localhost), mas você pode assistir.';
  } else {
    // A phone (or an old browser): the page is fine, the device can't.
    const iphone = /iPhone|iPad|iPod/.test(navigator.userAgent) || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
    const why = iphone
      ? 'No iPhone, compartilhar a tela pelo navegador precisa do iOS 27 ou mais novo.'
      : /Android/.test(navigator.userAgent)
        ? 'No Android, o navegador não compartilha a tela.'
        : 'Este navegador não compartilha a tela.';
    shareBtn.title = why;
    $('empty-hint').textContent = `Ninguém está compartilhando. ${why} Você pode assistir, falar e mandar mensagem normalmente.`;
  }
}
refresh();
let takeover = false;
try {
  takeover = sessionStorage.getItem('takeover') === '1';
  sessionStorage.removeItem('takeover');
} catch { /* storage blocked: no takeover */ }
whenAgeOk(() => (myNick ? enterRoom(takeover) : openProfile()));
