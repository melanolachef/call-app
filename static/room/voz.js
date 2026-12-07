// ---------- voz ----------

// A voice channel inside the room, optional like Discord's: only people who
// joined it send and hear voice. Each pair has its own voice transceiver
// (negotiated once with the others) that replaceTrack() fills or empties, so
// joining, leaving and muting never renegotiate.
// (ICONS lives in estado.js so buildScreen() can use it during boot.)
const SPEAKING_LEVEL = 0.02; // RMS above this counts as talking
const SPEAKING_HOLD_MS = 300; // keeps the ring steady between words
const voice = {
  joined: false, muted: false, deafened: false, direct: false,
  track: null, mix: null, ctx: null, analyser: null, speaking: false, lastLoud: 0,
  deviceId: load('micId'),
  noise: savedNoiseMode(), // 'forte' | 'leve' | 'browser' | 'off' (ruido.js)
  volume: Math.min(1, Math.max(0, Number(load('voiceVolume') || 1))),
  ptt: load('ptt') === 'on', // push-to-talk: the mic only sends while the key is held
  pttKey: load('pttKey') || 'KeyV', // KeyboardEvent.code
  pttHeld: false,
  keys: { mute: '', deafen: '' }, // mute/deafen shortcuts, loaded by atalhos.js
};

function isMobileAudio() {
  return matchMedia('(pointer: coarse)').matches || /android|iphone|ipad|ipod|mobile/i.test(navigator.userAgent);
}

// On phones, 'playback' latencyHint gives the audio thread a safer buffer
// margin against underruns (popping/crackling) while decoding live video.
function createVoiceContext() {
  return new AudioContext(isMobileAudio() ? { latencyHint: 'playback' } : undefined);
}

// On phones, keeping an AudioContext running alongside WebRTC voice causes
// Android AudioFlinger / iOS CoreAudio to run two competing pipelines (and
// often mismatch sample rates), producing audible pops/crackles. Whenever
// nothing actively needs Web Audio (direct mic, no boost, no preview), suspend
// the context once short chimes finish.
let idleCtxTimer = null;
function hasActiveVoiceBoost() {
  for (const peer of peers.values()) {
    if (peer.voiceBoost) return true;
  }
  return false;
}
function voiceContextBusy() {
  return !!(voice.mix || previewAnalyser || hasActiveVoiceBoost() || (typeof soundpad === 'object' && soundpad.playing));
}
function wakeVoiceContext() {
  clearTimeout(idleCtxTimer);
  idleCtxTimer = null;
  voice.ctx ??= createVoiceContext();
  if (voice.ctx.state === 'suspended') voice.ctx.resume().catch(() => {});
  return voice.ctx;
}
function scheduleSuspendIdleVoiceCtx(delayMs = 650) {
  if (!isMobileAudio() || !voice.ctx) return;
  clearTimeout(idleCtxTimer);
  idleCtxTimer = setTimeout(() => {
    idleCtxTimer = null;
    if (voice.ctx && voice.ctx.state === 'running' && !voiceContextBusy()) {
      voice.ctx.suspend().catch(() => {});
    }
  }, delayMs);
}

// On phones without neural denoising or active soundpad, send the raw hardware
// mic track straight into WebRTC instead of routing through Web Audio. That
// preserves OS hardware AEC/AGC and avoids AudioContext resampling/underruns.
function wantsDirectMic() {
  return isMobileAudio() && !denoiserReady() && !(typeof soundpad === 'object' && soundpad.playing);
}

// The mic sends unless muted or deafened; with push-to-talk, only while held.
function micOpen() {
  return !(voice.muted || voice.deafened) && (!voice.ptt || voice.pttHeld);
}

// Mute, deafen and push-to-talk never disable `voice.track.enabled`: on iPhones
// (WebKit) a disabled capture track counts as "muted capture", pausing remote
// voices until you unmute. In direct mode we swap the sender track to null
// (zero renegotiation, capture stays live); in mix mode we ramp micGain to 0.
function applyTrackEnabled() {
  if (voice.direct) {
    peers.forEach(sendVoiceTo);
    return;
  }
  if (!voice.mix) return;
  const gain = voice.mix.micGain.gain;
  gain.setTargetAtTime(micOpen() ? 1 : 0, voice.ctx.currentTime, 0.005); // no click
}

// Voice wants the opposite of the screen's sound: echo cancellation, noise
// suppression (the browser's or RNNoise, ruido.js) and automatic gain.
function micConstraints() {
  return {
    deviceId: voice.deviceId ? { exact: voice.deviceId } : undefined,
    echoCancellation: true,
    noiseSuppression: browserNoiseSuppression(),
    autoGainControl: true,
  };
}

async function openMic() {
  try {
    return (await navigator.mediaDevices.getUserMedia({ audio: micConstraints() })).getAudioTracks()[0];
  } catch (err) {
    if (voice.deviceId && err.name === 'OverconstrainedError') { // the saved mic is gone
      voice.deviceId = '';
      save('micId', '');
      return openMic();
    }
    throw err;
  }
}

function voiceState() {
  return { in: voice.joined, muted: voice.muted || voice.deafened };
}

function broadcastVoice() {
  peers.forEach((peer) => send(peer.id, { voice: voiceState() }));
}

// What goes out to the others: the mic plus the soundpad (soundpad.js),
// mixed in Web Audio into one track through a soft limiter so peaks never clip.
function buildVoiceMix(micTrack) {
  const out = voice.ctx.createMediaStreamDestination();
  const limiter = voice.ctx.createDynamicsCompressor();
  limiter.threshold.value = -1;
  limiter.knee.value = 4;
  limiter.ratio.value = 12;
  limiter.attack.value = 0.003;
  limiter.release.value = 0.08;
  limiter.connect(out);
  const sounds = voice.ctx.createGain();
  sounds.connect(limiter);
  const micGain = voice.ctx.createGain();
  micGain.gain.value = 0; // opened by applyTrackEnabled
  micGain.connect(limiter);
  const track = out.stream.getAudioTracks()[0];
  track.contentHint = 'speech';
  voice.mix = { out, limiter, sounds, mic: null, micGain, track };
  plugMic(micTrack);
}

// The mic goes through the noise suppression (micChain, ruido.js) on its way
// to the mix; voice.mix.mic.out is what the others hear before mute.
function plugMic(micTrack) {
  voice.mix.mic?.drop();
  voice.mix.mic = micChain(micTrack);
  voice.mix.mic.out.connect(voice.mix.micGain);
}

function dropVoiceMix() {
  if (!voice.mix) return;
  voice.mix.mic?.drop();
  voice.mix.micGain.disconnect();
  voice.mix.sounds.disconnect();
  voice.mix.limiter?.disconnect();
  voice.mix.track.stop();
  voice.mix = null;
}

// Routes the mic either directly to WebRTC (phones without neural denoising or
// soundpad) or through the Web Audio mix graph.
function configureVoicePath(micTrack) {
  voice.analyser = dropAnalyser(voice.analyser);
  if (wantsDirectMic()) {
    dropVoiceMix();
    voice.direct = true;
    micTrack.enabled = true;
    scheduleSuspendIdleVoiceCtx(650);
  } else {
    voice.direct = false;
    wakeVoiceContext();
    dropVoiceMix();
    buildVoiceMix(micTrack);
    voice.analyser = analyserFor(voice.mix.mic.out);
    applyTrackEnabled();
  }
  peers.forEach(sendVoiceTo);
}

// Soundpad on mobile lazily switches from direct mic to Web Audio mix while
// playing a clip, then returns to direct mic once finished.
function ensureVoiceMix() {
  if (!voice.joined || !voice.direct || !voice.track) return;
  wakeVoiceContext();
  voice.direct = false;
  dropVoiceMix();
  buildVoiceMix(voice.track);
  applyTrackEnabled();
  peers.forEach(sendVoiceTo);
}

function releaseSoundpadMix() {
  if (voice.joined && !voice.direct && wantsDirectMic() && voice.track) {
    configureVoicePath(voice.track);
  }
}

// Voice only flows between two people who are both in the voice channel.
function tuneVoiceSender(peer) {
  const sender = peer.voiceTransceiver?.sender;
  if (!sender?.track) return;
  const params = sender.getParameters();
  if (!params.encodings?.length) return;
  Object.assign(params.encodings[0], {
    maxBitrate: 48_000,
    priority: 'high',
    networkPriority: 'high',
  });
  sender.setParameters(params).catch(() => {
    const retry = sender.getParameters();
    if (!retry.encodings?.length) return;
    retry.encodings[0].maxBitrate = 48_000;
    sender.setParameters(retry).catch(() => {});
  });
}

function sendVoiceTo(peer) {
  const sender = peer.voiceTransceiver?.sender;
  if (!sender) return;
  const activeTrack = voice.direct ? (micOpen() ? voice.track : null) : (voice.mix?.track ?? null);
  const track = voice.joined && peer.voiceIn ? activeTrack : null;
  if (sender.track !== track) {
    sender.replaceTrack(track)
      .then(() => track && tuneVoiceSender(peer))
      .catch((err) => console.warn(err));
  }
}

// Everyone's voice at the general volume times their own (mixagem.js).
// Only mutates element properties or calls play()/pause() when the state
// actually changes: redundant play()/volume writes pop on mobile audio HALs.
function applyVoiceOutput() {
  peers.forEach((peer) => {
    const audio = peer.voiceAudio;
    if (!audio) return;
    const prefs = personAudio(peer);
    const silenced = !voice.joined || voice.deafened || !peer.voiceIn || prefs.muted;
    const level = silenced ? 0 : voice.volume * prefs.voice;
    const wantMuted = silenced || level > 1; // above 100%, Web Audio plays it
    const wantVolume = Math.min(1, level);
    if (audio.muted !== wantMuted) audio.muted = wantMuted;
    if (Math.abs(audio.volume - wantVolume) > 0.001) audio.volume = wantVolume;
    setVoiceBoost(peer, level);
    if (silenced) {
      if (!audio.paused) audio.pause();
    } else if (audio.paused) {
      playVoice(audio);
    }
  });
}

// Phones (and some browsers) only let sound start from a tap. A friend who
// joined the voice after you stayed silent until your next tap, which was
// usually "unmute": it looked like you had to be unmuted to hear. Any tap
// now resumes audio ONLY when something is actually paused/suspended, avoiding
// glitches on already-playing streams.
const voiceUnlock = document.body.appendChild(el('button', 'voice-unlock', 'Toque para ouvir a call'));
voiceUnlock.type = 'button';
voiceUnlock.hidden = true;

function playVoice(audio) {
  audio.play().then(() => {
    voiceUnlock.hidden = true;
  }, (err) => {
    if (err.name === 'NotAllowedError' && voice.joined && !voice.deafened) voiceUnlock.hidden = false;
  });
}

function hasPausedActiveVoice() {
  if (!voice.joined || voice.deafened) return false;
  for (const peer of peers.values()) {
    if (peer.voiceAudio && peer.voiceIn && !personAudio(peer).muted && peer.voiceAudio.paused) return true;
  }
  return false;
}

function unlockVoiceAudio() {
  if (!voice.joined) return;
  const needCtx = voice.ctx?.state === 'suspended' && voiceContextBusy();
  const needAudio = !voiceUnlock.hidden || hasPausedActiveVoice();
  if (!needCtx && !needAudio) return;
  if (needCtx) voice.ctx.resume().catch(() => {});
  if (needAudio) applyVoiceOutput(); // play() again, now inside the gesture
}
document.addEventListener('pointerdown', unlockVoiceAudio, true);
document.addEventListener('keydown', unlockVoiceAudio, true);

// Measures a track, or an audio node already in the graph (the mic after the
// noise suppression, so the meter and the ring show what the others hear).
function analyserFor(input) {
  const analyser = voice.ctx.createAnalyser();
  analyser.fftSize = 512;
  if (input instanceof AudioNode) {
    analyser.from = input;
  } else {
    analyser.source = voice.ctx.createMediaStreamSource(new MediaStream([input]));
    analyser.from = analyser.source;
  }
  analyser.from.connect(analyser);
  analyser.buffer = new Float32Array(analyser.fftSize); // reused every tick
  return analyser;
}

// Audio nodes keep running on the audio thread until disconnected: every
// join/leave and every reconnect used to leave two behind (#75).
function dropAnalyser(analyser) {
  if (!analyser) return null;
  try { analyser.from.disconnect(analyser); } catch { /* already apart */ }
  analyser.source?.disconnect();
  analyser.disconnect();
  return null;
}

function levelOf(analyser) {
  const data = analyser.buffer;
  analyser.getFloatTimeDomainData(data);
  let sum = 0;
  for (const v of data) sum += v * v;
  return Math.sqrt(sum / data.length);
}

async function joinVoice() {
  if (voice.joined) return;
  try {
    if (!isMobileAudio() || isNeuralMode()) {
      wakeVoiceContext(); // created on this click, so it may play
      await voice.ctx.resume();
      await prepareNoise();
    }
    voice.track = await openMic();
  } catch (err) {
    toast(await mediaErrorMessage(err, 'microphone'), 8000);
    return;
  }
  voice.track.contentHint = 'speech';
  voice.joined = true;
  voice.muted = false;
  voice.deafened = false;
  voice.pttHeld = false;
  configureVoicePath(voice.track);
  document.body.classList.add('in-voice');
  chime(true);
  addSystem('Você entrou na voz.');
  broadcastVoice();
  applyVoiceOutput();
  // With microphone permission granted, browsers unlock full ICE candidates:
  // retry any peer whose P2P connection failed or disconnected beforehand.
  peers.forEach((peer) => {
    const st = peer.pc.connectionState;
    if (st === 'failed' || st === 'disconnected') retryConnection(peer, true);
  });
  refresh();
}

function leaveVoice() {
  if (!voice.joined) return;
  voice.joined = false;
  voice.direct = false;
  voiceUnlock.hidden = true;
  voice.pttHeld = false;
  stopSound();
  voice.track?.stop();
  voice.track = null;
  voice.analyser = dropAnalyser(voice.analyser);
  peers.forEach((peer) => (peer.voiceAnalyser = dropAnalyser(peer.voiceAnalyser)));
  voice.speaking = false;
  document.body.classList.remove('in-voice');
  chime(false);
  broadcastVoice();
  peers.forEach(sendVoiceTo);
  dropVoiceMix();
  applyVoiceOutput();
  // Release the Web Audio context after the leave chime so mobile OSes hand
  // the audio/microphone session back to apps like Discord.
  const closing = voice.ctx;
  if (closing) {
    setTimeout(() => {
      if (!voice.joined && !previewAnalyser && voice.ctx === closing) {
        voice.ctx = null;
        closing.close().catch(() => {});
      }
    }, 550);
  }
  refresh();
}

// Muting keeps sending (silence, almost free) so unmuting is instant.
function setMuted(muted) {
  if (!voice.joined) return;
  const wasSilent = voice.muted || voice.deafened;
  voice.muted = muted;
  if (!muted) voice.deafened = false; // talking again means hearing again
  applyTrackEnabled();
  // The sound follows mute, not track.enabled: push-to-talk closes the track
  // every time the key is released, and that must stay silent.
  const silent = voice.muted || voice.deafened;
  if (wasSilent !== silent) blip(silent ? 'down' : 'up');
  broadcastVoice();
  applyVoiceOutput();
  refresh();
}

function setDeafened(deafened) {
  if (!voice.joined) return;
  voice.deafened = deafened;
  applyTrackEnabled();
  blip(deafened ? 'deaf' : 'up');
  broadcastVoice();
  applyVoiceOutput();
  refresh();
}

const toggleMic = () => setMuted(!(voice.muted || voice.deafened));
$('voice-join').onclick = joinVoice;
$('voice-leave').onclick = leaveVoice;
// With push-to-talk the button is "hold to talk" (see ptt.js); a click only
// brings the mic back from muted/deafened.
const micClick = () => {
  if (!voice.ptt || voice.muted || voice.deafened) toggleMic();
};
$('mic').onclick = micClick;
$('me-mic').onclick = micClick;
$('rail-mic').onclick = micClick;
$('deafen').onclick = () => setDeafened(!voice.deafened);
$('me-deafen').onclick = () => setDeafened(!voice.deafened);
// The mute/deafen shortcuts (Ctrl+Shift+M and Ctrl+Shift+D unless changed)
// live in atalhos.js.

// Speaking rings: a cheap level check 10 times a second, only while in voice.
// Uses WebRTC native audioLevel (getSynchronizationSources / media-source stats)
// on phones so remote and local tracks never get pulled into AudioContext just
// for the green ring (a known source of crackling on Android Chrome & WebKit).
let localStatsBusy = false;
let lastLocalStatsAt = 0;
function remoteVoiceLevel(peer) {
  const ssrc = peer.voiceTransceiver?.receiver?.getSynchronizationSources?.();
  if (Array.isArray(ssrc) && ssrc.length && typeof ssrc[0].audioLevel === 'number') {
    return ssrc[0].audioLevel;
  }
  return null;
}

function pollDirectLocalLevel() {
  if (localStatsBusy || !voice.direct || !micOpen()) return;
  const now = performance.now();
  // Throttle getStats() on phones: calling it 10x/s stalls WebRTC's worker
  // thread and causes periodic audio crackles.
  if (now - lastLocalStatsAt < 350) return;
  lastLocalStatsAt = now;
  let sender = null;
  for (const peer of peers.values()) {
    if (peer.voiceIn && peer.voiceTransceiver?.sender?.track) {
      sender = peer.voiceTransceiver.sender;
      break;
    }
  }
  if (!sender?.getStats) return;
  localStatsBusy = true;
  sender.getStats().then((stats) => {
    let level = 0;
    stats.forEach((s) => {
      if (s.type === 'media-source' && s.kind === 'audio' && typeof s.audioLevel === 'number') {
        level = Math.max(level, s.audioLevel);
      }
    });
    if (level > SPEAKING_LEVEL && voice.joined && micOpen()) {
      const now = Date.now();
      voice.lastLoud = now;
      if (!voice.speaking) {
        voice.speaking = true;
        updateSpeaking();
      }
    }
  }).catch(() => {}).finally(() => { localStatsBusy = false; });
}

setInterval(() => {
  if (!voice.joined) return;
  const now = Date.now();
  let changed = false;
  const checkLevel = (who, level, active) => {
    if (active && level > SPEAKING_LEVEL) who.lastLoud = now;
    const speaking = active && now - (who.lastLoud ?? 0) < SPEAKING_HOLD_MS;
    if (speaking !== !!who.speaking) {
      who.speaking = speaking;
      changed = true;
    }
  };
  if (voice.analyser) {
    checkLevel(voice, levelOf(voice.analyser), micOpen());
  } else {
    pollDirectLocalLevel();
    checkLevel(voice, 0, micOpen());
  }
  const mobileAudio = isMobileAudio();
  peers.forEach((peer) => {
    const active = peer.voiceIn && !peer.voiceMuted && !voice.deafened;
    const nativeLvl = active ? remoteVoiceLevel(peer) : null;
    if (nativeLvl !== null || mobileAudio) {
      if (peer.voiceAnalyser) peer.voiceAnalyser = dropAnalyser(peer.voiceAnalyser);
      checkLevel(peer, nativeLvl ?? 0, active);
      return;
    }
    if (peer.voiceIn && peer.voiceTransceiver && voice.ctx && !peer.voiceAnalyser) {
      peer.voiceAnalyser = analyserFor(peer.voiceTransceiver.receiver.track);
    } else if (!peer.voiceIn && peer.voiceAnalyser) {
      peer.voiceAnalyser = dropAnalyser(peer.voiceAnalyser);
    }
    checkLevel(peer, peer.voiceAnalyser ? levelOf(peer.voiceAnalyser) : 0, active);
  });
  if (changed) updateSpeaking();
}, 100);

function markSpeaker(node, person) {
  node.dataset.pid = String(person.id);
  node.classList.toggle('speaking', !!person.speaking);
}

// Only toggles classes: no need to rebuild the lists for every syllable.
function updateSpeaking() {
  document.querySelectorAll('[data-pid]').forEach((node) => {
    const id = Number(node.dataset.pid);
    node.classList.toggle('speaking', id === myId ? voice.speaking : !!peers.get(id)?.speaking);
  });
  syncOverlay(); // the overlay over the game (overlay.js)
  if (typeof mobile !== 'undefined' && mobile.matches && [...peers.values()].some((p) => p.camOn)) {
    updateCamWants();
    refresh();
  }
}

function voiceIcon(person) {
  const icon = el('span', person.voiceMuted ? 'voice-icon off' : 'voice-icon');
  icon.innerHTML = person.voiceMuted ? ICONS.micOff : ICONS.mic; // fixed markup, no user text
  icon.title = person.voiceMuted ? 'Na voz, mudo' : 'Na voz';
  return icon;
}

function renderVoiceUi() {
  const silent = voice.muted || voice.deafened;
  $('voice-join').hidden = voice.joined;
  for (const id of ['mic', 'deafen', 'voice-leave']) $(id).hidden = !voice.joined;
  $('me-voice').hidden = !voice.joined;
  for (const id of ['mic', 'me-mic', 'rail-mic']) {
    const button = $(id);
    const label = silent ? 'Ligar microfone' : 'Silenciar microfone';
    button.innerHTML = silent ? ICONS.micOff : ICONS.mic;
    button.setAttribute('aria-pressed', String(silent));
    button.setAttribute('aria-label', label);
    button.title = voice.ptt && !silent
      ? `Segure para falar (${pttKeyName()})${voice.keys.mute ? `. ${shortcutName(voice.keys.mute)} silencia` : ''}`
      : `${label}${shortcutHint('mute')}`;
  }
  for (const id of ['deafen', 'me-deafen']) {
    const button = $(id);
    const label = voice.deafened ? 'Voltar a ouvir' : 'Silenciar todo mundo';
    button.innerHTML = voice.deafened ? ICONS.headphonesOff : ICONS.headphones;
    button.setAttribute('aria-pressed', String(voice.deafened));
    button.setAttribute('aria-label', label);
    button.title = `${label}${shortcutHint('deafen')}`;
  }
  if (!$('voice-settings-btn').innerHTML) $('voice-settings-btn').innerHTML = ICONS.sliders;
  if (!$('voice-leave').innerHTML) $('voice-leave').innerHTML = ICONS.hangup;
  if (!$('edit').innerHTML) $('edit').innerHTML = ICONS.pencil;
}

// Two soft synthesized notes: up when someone joins the voice, down on leave.
function chime(up) {
  const ctx = voice.ctx || (typeof AudioContext === 'function' ? wakeVoiceContext() : null);
  if (!ctx) return;
  clearTimeout(idleCtxTimer);
  if (ctx.state === 'suspended') ctx.resume().catch(() => {});
  const t = ctx.currentTime;
  const gain = ctx.createGain();
  gain.connect(ctx.destination);
  // Loud enough to notice over a game (it was 0.05 and easy to miss).
  gain.gain.setValueAtTime(0.0001, t);
  gain.gain.exponentialRampToValueAtTime(0.2, t + 0.02);
  gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.42);
  const osc = ctx.createOscillator();
  osc.type = 'triangle'; // fuller than a sine at the same level
  osc.frequency.setValueAtTime(up ? 523 : 659, t);
  osc.frequency.setValueAtTime(up ? 659 : 523, t + 0.14);
  osc.connect(gain);
  osc.start(t);
  osc.stop(t + 0.45);
  scheduleSuspendIdleVoiceCtx(650);
}

// Energetic wake-up poke sound (#267): three quick bright chimes to catch the
// attention of someone muted or tabbed out. Uses a temporary AudioContext if
// the user hasn't joined voice yet; stays quiet while deafened.
function wakeAlarm() {
  if (voice.deafened) return;
  const ctx = voice.ctx || (typeof AudioContext === 'function' ? new AudioContext() : null);
  if (!ctx) return;
  if (ctx.state === 'suspended') ctx.resume().catch(() => {});
  const t = ctx.currentTime;
  const notes = [[880, 0], [1175, 0.12], [880, 0.24], [1319, 0.36]];
  for (const [freq, at] of notes) {
    const gain = ctx.createGain();
    gain.connect(ctx.destination);
    gain.gain.setValueAtTime(0.0001, t + at);
    gain.gain.exponentialRampToValueAtTime(0.28, t + at + 0.015);
    gain.gain.exponentialRampToValueAtTime(0.0001, t + at + 0.14);
    const osc = ctx.createOscillator();
    osc.type = 'triangle';
    osc.frequency.setValueAtTime(freq, t + at);
    osc.connect(gain);
    osc.start(t + at);
    osc.stop(t + at + 0.15);
  }
  if (ctx !== voice.ctx) setTimeout(() => ctx.close().catch(() => {}), 800);
  else scheduleSuspendIdleVoiceCtx(800);
}

// Short click so you know you muted, even with a fullscreen game in front
// (Ctrl+Shift+M): falling for mute, rising for unmute, low double for "Fone".
// Plays even when deafened: it's your own confirmation, not someone's voice.
function blip(kind) {
  const ctx = voice.ctx || (typeof AudioContext === 'function' ? wakeVoiceContext() : null);
  if (!ctx) return;
  clearTimeout(idleCtxTimer);
  if (ctx.state === 'suspended') ctx.resume().catch(() => {});
  const t = ctx.currentTime;
  const notes = kind === 'down' ? [[620, 0], [440, 0.07]] : kind === 'deaf' ? [[392, 0], [294, 0.09]] : [[440, 0], [620, 0.07]];
  const gain = ctx.createGain();
  gain.connect(ctx.destination);
  gain.gain.setValueAtTime(0.0001, t);
  gain.gain.exponentialRampToValueAtTime(0.06, t + 0.01);
  gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.2);
  const osc = ctx.createOscillator();
  osc.type = 'triangle';
  for (const [freq, at] of notes) osc.frequency.setValueAtTime(freq, t + at);
  osc.connect(gain);
  osc.start(t);
  osc.stop(t + 0.22);
  scheduleSuspendIdleVoiceCtx(400);
}

// ---------- configurações de voz ----------

let previewTrack = null; // mic opened just for the meter, when not in voice
let previewChain = null; // its noise suppression (micChain)
let previewAnalyser = null;
let meterTimer = null;

// Fills the voice controls with the current values (the dialog and the
// "Voz" page of the settings share them).
function renderVoiceSettings() {
  $('vs-ns').value = voice.noise;
  renderNoiseNote();
  renderPttSettings();
  $('vs-volume').value = String(voice.volume);
}

async function openVoiceSettings() {
  renderVoiceSettings();
  $('voice-settings').showModal();
  await startVoicePreview();
}

// The input meter: opens the mic just for it when not in the voice.
async function startVoicePreview() {
  stopVoicePreview();
  try {
    voice.ctx ??= createVoiceContext();
    await voice.ctx.resume();
    await prepareNoise();
    const src = voice.joined ? (voice.mix ? voice.mix.mic.out : voice.track) : previewMic(await openMic());
    previewAnalyser = analyserFor(src);
    await fillMicList();
    meterTimer = setInterval(() => {
      $('vs-meter').style.width = `${Math.min(100, Math.round(levelOf(previewAnalyser) * 400))}%`;
    }, 80);
  } catch {
    $('vs-mic').replaceChildren(el('option', null, 'Microfone bloqueado ou indisponível'));
  }
}

async function fillMicList() {
  const mics = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'audioinput');
  $('vs-mic').replaceChildren(...mics.map((device, i) => {
    const option = el('option', null, device.label || `Microfone ${i + 1}`);
    option.value = device.deviceId;
    option.selected = device.deviceId === (voice.deviceId || 'default');
    return option;
  }));
}

// Out of the voice, the meter hears the mic through the same suppression.
function previewMic(track) {
  previewChain?.drop();
  previewTrack?.stop();
  previewTrack = track;
  previewChain = micChain(track);
  return previewChain.out;
}

// A new device or setting: reopen the mic and swap it in wherever it is sent.
async function switchMic() {
  let track;
  try {
    await prepareNoise();
    track = await openMic();
  } catch {
    toast('Não deu para abrir esse microfone.');
    return;
  }
  if (voice.joined) {
    voice.track.stop();
    voice.track = track;
    track.contentHint = 'speech';
    configureVoicePath(track);
  } else if (!previewAnalyser) {
    track.stop(); // no meter showing: nothing needs this mic
    return;
  }
  if (!previewAnalyser) return;
  dropAnalyser(previewAnalyser);
  previewAnalyser = analyserFor(voice.joined ? (voice.mix ? voice.mix.mic.out : voice.track) : previewMic(track));
}

$('voice-settings-btn').onclick = openVoiceSettings;
function stopVoicePreview() {
  clearInterval(meterTimer);
  previewAnalyser = dropAnalyser(previewAnalyser);
  previewChain?.drop();
  previewChain = null;
  previewTrack?.stop();
  previewTrack = null;
  scheduleSuspendIdleVoiceCtx(150);
}
$('voice-settings').onclose = stopVoicePreview;
$('vs-mic').onchange = () => {
  voice.deviceId = $('vs-mic').value;
  save('micId', voice.deviceId);
  switchMic();
};
$('vs-ns').onchange = () => {
  voice.noise = $('vs-ns').value;
  save('noiseMode', voice.noise);
  save('noiseModeExplicit', '1');
  save('noiseSuppression', ''); // the old switch, replaced by noiseMode
  switchMic();
};
$('vs-volume').oninput = () => {
  voice.volume = Number($('vs-volume').value);
  save('voiceVolume', String(voice.volume));
  applyVoiceOutput();
};

