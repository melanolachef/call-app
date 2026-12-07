// ---------- WebRTC ----------

const MAX_AUTO_ICE_RETRIES = 3;
const AUTO_RETRY_DELAYS_MS = [1000, 3000, 7000];
const DISCONNECTED_RETRY_MS = 4000;
const CONNECTING_RETRY_MS = 8000;
const MAX_PENDING_CANDIDATES = 128;

// Only what we show, validated: "720p · 30 fps · Jogo".
function cleanShareInfo(data) {
  const height = Number.isInteger(data.height) && data.height > 0 && data.height <= 4320 ? data.height : null;
  const fps = Number.isInteger(data.fps) && data.fps > 0 && data.fps <= 240 ? data.fps : null;
  const mode = data.mode === 'texto' ? 'Nitidez' : data.mode === 'jogo' ? 'Fluidez' : null;
  return { height, fps, mode };
}

function clearAutoRetry(peer) {
  clearTimeout(peer.retryTimer);
  peer.retryTimer = null;
}

function scheduleAutoRetry(peer, delayMs) {
  if (peer.retryTimer || peer.retrying || peer.autoRetries >= MAX_AUTO_ICE_RETRIES) return;
  peer.retryTimer = setTimeout(() => {
    peer.retryTimer = null;
    if (peers.get(peer.id) !== peer || peer.pc.signalingState === 'closed') return;
    if (peer.pc.connectionState === 'connected') return;
    peer.autoRetries += 1;
    retryConnection(peer);
  }, delayMs);
}

// Holds local ICE candidates emitted while setLocalDescription() is running so
// the SDP always arrives on the WebSocket before its own candidates; otherwise
// the fastest host/srflx candidates hit addIceCandidate() before remoteDescription
// is set and get dropped.
async function sendLocalDescription(peer, desc) {
  peer.holdingLocalCandidates = true;
  peer.heldLocalCandidates = [];
  try {
    if (desc) await peer.pc.setLocalDescription(desc);
    else await peer.pc.setLocalDescription();
    send(peer.id, { description: peer.pc.localDescription });
  } finally {
    peer.holdingLocalCandidates = false;
    const queued = peer.heldLocalCandidates;
    peer.heldLocalCandidates = [];
    for (const candidate of queued) send(peer.id, { candidate });
  }
}

async function drainCandidates(peer) {
  const queued = peer.pendingCandidates.splice(0);
  for (const candidate of queued) {
    if (peer.pc.signalingState === 'closed') return;
    await peer.pc.addIceCandidate(candidate).catch((err) => console.warn(`ICE ${peer.id}:`, err));
  }
}

function createPeer(id, initiator) {
  const pc = new RTCPeerConnection({ iceServers });
  const peer = {
    id, nick: '', photo: '', pc, nativePc: null, nativeVideo: null, nativeAudio: null,
    transceiver: null, audioTransceiver: null, voiceTransceiver: null,
    camTransceiver: null, camOn: false, camWantsMe: false, iWantCam: false, camVideo: buildCamVideo(),
    voiceIn: false, voiceMuted: false, voiceAudio: null, voiceAnalyser: null, speaking: false,
    sharing: false, hasAudio: false, shareAudioIsolated: true, iWatch: false, watchesMe: false,
    announced: initiator, // people already here when we joined don't get an "entrou" line
    hwH264: false,
    hwCodecs: { h264: false, vp9: false, av1: false },
    pendingCandidates: [],
    pendingNativeCandidates: [],
    holdingLocalCandidates: false,
    heldLocalCandidates: [],
    autoRetries: 0,
    retryTimer: null,
    retryUiTimer: null,
    lastRestartAt: 0,
    queue: Promise.resolve(),
    screen: buildScreen(),
  };
  peer.profileKnown = new Promise((resolve) => (peer.resolveProfile = resolve));
  peer.screen.watchBtn.onclick = () => setWatch(peer, true);
  peer.screen.unwatchBtn.onclick = () => setWatch(peer, false);
  peer.screen.retryBtn.onclick = () => retryConnection(peer, true);
  peer.screen.soundBtn.onclick = () => setSoundMuted(!soundMuted);
  peer.screen.volume.oninput = () => setVolume(Number(peer.screen.volume.value));
  peer.screen.volume.setAttribute('aria-label', 'Volume');
  peers.set(id, peer);
  attachFileChannel(peer); // photos in the chat (fotos.js), before any offer

  pc.onicecandidate = (e) => {
    if (!e.candidate) return;
    if (peer.holdingLocalCandidates) peer.heldLocalCandidates.push(e.candidate);
    else send(id, { candidate: e.candidate });
  };
  pc.onconnectionstatechange = () => {
    const state = pc.connectionState;
    if (state === 'connected') { // encodings exist now
      clearAutoRetry(peer);
      clearTimeout(peer.retryUiTimer);
      peer.retrying = false;
      peer.autoRetries = 0;
      tuneSender(peer);
      tuneCamSender(peer);
      if (typeof tuneVoiceSender === 'function') tuneVoiceSender(peer);
    } else if (state === 'failed') {
      clearAutoRetry(peer);
      peer.retrying = false;
      const delay = AUTO_RETRY_DELAYS_MS[peer.autoRetries] ?? AUTO_RETRY_DELAYS_MS.at(-1);
      scheduleAutoRetry(peer, delay);
    } else if (state === 'disconnected') {
      clearAutoRetry(peer);
      scheduleAutoRetry(peer, DISCONNECTED_RETRY_MS);
    } else if (state === 'connecting') {
      scheduleAutoRetry(peer, CONNECTING_RETRY_MS);
    }
    refresh();
  };

  if (initiator) {
    // Whoever joins later sends the offer, so each pair negotiates exactly once.
    // One "sendrecv" video transceiver carries a screen in each direction;
    // starting or stopping a share later is just replaceTrack(), with no
    // renegotiation (and therefore no colliding offers between two peers).
    // ...and one "sendrecv" audio transceiver for the shared sound, same idea.
    const transceiver = pc.addTransceiver('video', { direction: 'sendrecv' });
    const audioTransceiver = pc.addTransceiver('audio', { direction: 'sendrecv' });
    // ...and a third one for the voice channel (microphone).
    const voiceTransceiver = pc.addTransceiver('audio', { direction: 'sendrecv' });
    // ...and a fourth for the camera, filled only for those who see your card.
    const camTransceiver = pc.addTransceiver('video', { direction: 'sendrecv' });
    attachTransceiver(peer, transceiver, audioTransceiver, voiceTransceiver, camTransceiver);
    enqueue(peer, async () => {
      // Their profile says what they encode well; give up waiting after 3s.
      await Promise.race([peer.profileKnown, new Promise((r) => setTimeout(r, 3000))]);
      preferCodecs(transceiver, peer);
      preferCodecs(camTransceiver, peer);
      await sendLocalDescription(peer); // creates the offer implicitly, SDP before candidates
    });
  }

  send(id, profileMsg());
  sendBannerImage(id);
  if (isSharing()) send(id, shareInfo());
  const watching = myWatching();
  if (watching.length) send(id, { watching });
  if (voice.joined) send(id, { voice: voiceState() });
  if (cam.track) send(id, { camera: true });
  refresh();
  return peer;
}

// Codec choice. A sender uses the first codec of the *other* side's list, so
// each side orders its list by what the remote can encode on the GPU:
// 1. Hardware H.264 (NVENC, AMF, QuickSync) — except Firefox, whose OpenH264
//    plugin may be missing.
// 2. Hardware VP9 (great sharpness at 1080p/1440p, works on Firefox too).
// 3. Hardware AV1 (best compression on modern GPUs).
// 4. VP8 fallback (lightweight on CPUs without hardware encode), then SW VP9/H.264/AV1.
// Auxiliary codecs (rtx/red/ulpfec) stay at the end as required by WebRTC.
const isFirefox = /firefox/i.test(navigator.userAgent);
let hwH264 = false; // kept for backward compatibility with older peers
let hwCodecs = { h264: false, vp9: false, av1: false };
const hwCodecsReady = detectHwCodecs();

async function probeHwCodec(contentType) {
  if (!navigator.mediaCapabilities?.encodingInfo) return false;
  try {
    const info = await navigator.mediaCapabilities.encodingInfo({
      type: 'webrtc',
      video: { contentType, width: 1920, height: 1080, bitrate: 4_000_000, framerate: 60 },
    });
    return !!(info.supported && info.powerEfficient);
  } catch {
    return false;
  }
}

async function detectHwCodecs() {
  const [h264, vp9, av1] = await Promise.all([
    isFirefox ? false : probeHwCodec('video/H264'),
    probeHwCodec('video/VP9'),
    probeHwCodec('video/AV1'),
  ]);
  return { h264, vp9, av1 };
}

function preferCodecs(transceiver, peer) {
  const codecs = RTCRtpReceiver.getCapabilities?.('video')?.codecs;
  if (!transceiver.setCodecPreferences || !codecs) return;
  const mime = (c) => c.mimeType.toLowerCase();
  const has = (m) => codecs.some((c) => mime(c) === m);
  const hw = peer.hwCodecs ?? { h264: !!peer.hwH264, vp9: false, av1: false };
  const wantH264 = hw.h264 && !isFirefox && has('video/h264');
  const wantVp9Hw = hw.vp9 && has('video/vp9');
  const wantAv1Hw = hw.av1 && has('video/av1');
  const isAux = (m) => m === 'video/rtx' || m === 'video/red' || m === 'video/ulpfec' || m === 'video/flexfec-03';
  const rank = (c) => {
    const m = mime(c);
    if (isAux(m)) return 99;
    if (m === 'video/h264') return wantH264 ? 0 : 5;
    if (m === 'video/vp9') return wantVp9Hw ? 1 : 4;
    if (m === 'video/av1') return wantAv1Hw ? 2 : 6;
    if (m === 'video/vp8') return 3;
    return 7;
  };
  try {
    transceiver.setCodecPreferences([...codecs].sort((a, b) => rank(a) - rank(b)));
  } catch (err) {
    console.warn('codec preferences', err);
  }
}

// On phones, WebRTC's default ~15 ms audio jitter buffer underruns on Wi-Fi/4G
// jitter (especially while decoding live video), causing crackling/popping.
// Raising jitterBufferTarget / playoutDelayHint to 80–120 ms absorbs jitter.
function tuneAudioReceiver(receiver, targetMs) {
  if (!receiver || typeof isMobileAudio !== 'function' || !isMobileAudio()) return;
  try {
    if ('jitterBufferTarget' in receiver) receiver.jitterBufferTarget = targetMs;
    if ('playoutDelayHint' in receiver) receiver.playoutDelayHint = targetMs / 1000;
  } catch { /* unsupported browser */ }
}

function attachTransceiver(peer, transceiver, audioTransceiver, voiceTransceiver, camTransceiver) {
  peer.transceiver = transceiver;
  peer.audioTransceiver = audioTransceiver ?? null;
  peer.voiceTransceiver = voiceTransceiver ?? null;
  if (audioTransceiver) tuneAudioReceiver(audioTransceiver.receiver, 120);
  if (voiceTransceiver) {
    tuneAudioReceiver(voiceTransceiver.receiver, 80);
    // Voices play through one hidden <audio> per person (Chrome also needs the
    // element playing for Web Audio to see a remote stream). Start muted without
    // autoplay so people outside voice never trigger mobile audio playback.
    peer.voiceAudio ??= document.body.appendChild(el('audio'));
    peer.voiceAudio.playsInline = true;
    peer.voiceAudio.setAttribute('playsinline', '');
    peer.voiceAudio.muted = true;
    peer.voiceAudio.srcObject = new MediaStream([voiceTransceiver.receiver.track]);
    sendVoiceTo(peer);
    applyVoiceOutput();
  }
  // The receiver tracks exist from the start; they simply carry nothing until
  // the other side calls replaceTrack() with its screen (and its sound).
  attachScreenStream(peer);
  sendScreenTo(peer); // in case they asked to watch before this was set up
  if (camTransceiver) attachCamera(peer, camTransceiver); // absent with someone on an older version
}

// Puts either the native H.264 video track (from the Windows app's str0m
// connection) or the regular browser transceiver track into the peer's screen
// <video>, always keeping the shared screen audio track attached.
// On phones, don't keep live WebRTC MediaStreams attached to hidden unwatched
// <video> elements — idle media pipelines starve mobile audio HAL buffers.
function attachScreenStream(peer) {
  if (!peer.iWatch && typeof isMobileAudio === 'function' && isMobileAudio()) {
    if (peer.screen.video.srcObject) {
      if (!peer.screen.video.paused) peer.screen.video.pause();
      peer.screen.video.srcObject = null;
    }
    return;
  }
  const video = peer.nativeVideo || peer.transceiver?.receiver.track || null;
  const audio = peer.nativeAudio || peer.audioTransceiver?.receiver.track || null;
  const tracks = [];
  if (video) tracks.push(video);
  if (audio) tracks.push(audio);
  peer.screen.video.srcObject = tracks.length ? new MediaStream(tracks) : null;
  if (peer.iWatch && tracks.length) peer.screen.video.play().catch(() => {});
}

function closeNativePc(peer) {
  peer.pendingNativeCandidates = [];
  if (!peer.nativePc && !peer.nativeVideo && !peer.nativeAudio) return;
  const npc = peer.nativePc;
  peer.nativePc = null;
  peer.nativeVideo = null;
  peer.nativeAudio = null;
  try { npc?.close(); } catch { /* already closed */ }
  attachScreenStream(peer);
}

// Native screen sharing (desktop/rtc, docs/nativo/02-webrtc.md): the sharer's
// Rust app opens an extra sendonly WebRTC connection for its GPU H.264 stream
// and always sends the offer. The viewer's browser answers and swaps the
// <video> track; the sharer's page forwards answers and viewer ICE candidates
// back into Rust (`nativeShareAnswer` / `nativeShareCandidate`).
async function handleNativeSignal(peer, msg) {
  if (msg.stop) {
    closeNativePc(peer);
    refresh();
    return;
  }
  if (msg.description?.type === 'offer') {
    const early = peer.pendingNativeCandidates.splice(0);
    closeNativePc(peer);
    const npc = new RTCPeerConnection({ iceServers });
    peer.nativePc = npc;
    let holding = true;
    const held = [];
    npc.onicecandidate = (e) => {
      if (!e.candidate || peer.nativePc !== npc) return;
      if (holding) held.push(e.candidate);
      else send(peer.id, { native: { candidate: e.candidate, role: 'viewer' } });
    };
    npc.ontrack = (e) => {
      if (peer.nativePc !== npc) return;
      if (e.track.kind === 'video') peer.nativeVideo = e.track;
      else if (e.track.kind === 'audio') {
        peer.nativeAudio = e.track;
        tuneAudioReceiver(e.receiver, 120);
      } else return;
      attachScreenStream(peer);
      refresh();
    };
    npc.onconnectionstatechange = () => {
      if (peer.nativePc === npc && npc.connectionState === 'failed') closeNativePc(peer);
      refresh();
    };
    await npc.setRemoteDescription(msg.description);
    try {
      await npc.setLocalDescription();
      if (peer.nativePc === npc) send(peer.id, { native: { description: npc.localDescription } });
    } finally {
      holding = false;
      if (peer.nativePc === npc) {
        for (const candidate of held) send(peer.id, { native: { candidate, role: 'viewer' } });
      }
    }
    for (const candidate of early) {
      if (peer.nativePc !== npc) break;
      await npc.addIceCandidate(candidate).catch((err) => console.warn(`native ICE ${peer.id}:`, err));
    }
  } else if (msg.description?.type === 'answer') {
    if (typeof nativeShareAnswer === 'function') nativeShareAnswer(peer.id, msg.description.sdp);
  } else if (msg.candidate) {
    const line = typeof msg.candidate === 'string' ? msg.candidate : msg.candidate.candidate;
    // Tagging candidates with role ('sender' / 'viewer') disambiguates when
    // two peers share natively simultaneously; untagged ones from older
    // clients are routed conservatively to whichever side is active.
    if (msg.role !== 'viewer') {
      if (peer.nativePc?.remoteDescription) {
        await peer.nativePc.addIceCandidate(msg.candidate).catch(() => {});
      } else if (peer.pendingNativeCandidates.length < MAX_PENDING_CANDIDATES) {
        peer.pendingNativeCandidates.push(msg.candidate);
      }
    }
    if (msg.role !== 'sender' && typeof nativeShareCandidate === 'function' && line) {
      nativeShareCandidate(peer.id, line);
    }
  }
}

async function handleSignal(peer, data) {
  const { pc } = peer;
  if (data.description) {
    await pc.setRemoteDescription(tuneDescription(data.description));
    if (data.description.type === 'offer') {
      // Transceivers created from a remote offer default to "recvonly";
      // switch them to "sendrecv" so we can share our screen back later.
      // In m-line order: screen, its sound, voice, camera.
      const [transceiver, camTransceiver] = pc.getTransceivers().filter((t) => t.receiver.track.kind === 'video');
      const [audioTransceiver, voiceTransceiver] = pc.getTransceivers().filter((t) => t.receiver.track.kind === 'audio');
      for (const t of [transceiver, audioTransceiver, voiceTransceiver, camTransceiver]) {
        if (t) t.direction = 'sendrecv';
      }
      preferCodecs(transceiver, peer); // their profile arrived before the offer
      if (camTransceiver) preferCodecs(camTransceiver, peer);
      await sendLocalDescription(peer); // creates the answer implicitly, SDP before candidates
      if (!peer.transceiver) {
        attachTransceiver(peer, transceiver, audioTransceiver, voiceTransceiver, camTransceiver);
      }
    }
    await drainCandidates(peer);
    if (pc.connectionState === 'connected' && peer.retrying) {
      clearAutoRetry(peer);
      clearTimeout(peer.retryUiTimer);
      peer.retrying = false;
      peer.autoRetries = 0;
      refresh();
    }
  } else if (data.candidate) {
    if (!pc.remoteDescription || pc.signalingState === 'have-local-offer') {
      if (peer.pendingCandidates.length < MAX_PENDING_CANDIDATES) peer.pendingCandidates.push(data.candidate);
    } else {
      await pc.addIceCandidate(data.candidate);
    }
  } else if (data.native && typeof data.native === 'object') {
    await handleNativeSignal(peer, data.native);
  } else if ('sharing' in data) {
    const started = !!data.sharing && !peer.sharing;
    const stopped = !data.sharing && peer.sharing;
    peer.sharing = !!data.sharing;
    peer.hasAudio = peer.sharing && !!data.audio;
    peer.shareAudioIsolated = data.audioIsolated !== false;
    peer.shareInfo = peer.sharing ? cleanShareInfo(data) : null;
    if (!peer.sharing) {
      peer.iWatch = false; // a new share starts unwatched
      closeNativePc(peer);
    }
    if (started) {
      addSystem(`${displayName(peer)} começou a compartilhar a tela`);
      notify(`${displayName(peer)} começou a compartilhar a tela`, `Sala ${displayRoomName(roomId)}`, `share-${peer.id}`);
    }
    if (started || stopped) shareSound(started);
    refresh();
  } else if ('chat' in data) {
    const text = cleanChat(data.chat);
    if (text) addMessage({ authorId: peer.id, name: displayName(peer), photo: peer.photo, text });
  } else if ('reaction' in data) {
    handleReaction(peer, data);
  } else if ('gif' in data) {
    handleGif(peer, data);
  } else if ('sound' in data) {
    handleSound(peer, data);
  } else if ('wake' in data) {
    handleWake(peer);
  } else if ('move' in data) {
    handleMove(peer, data.move);
  } else if ('voice' in data) {
    const state = data.voice ?? {};
    const was = peer.voiceIn;
    peer.voiceIn = !!state.in;
    peer.voiceMuted = !!state.muted;
    if (!peer.voiceIn) peer.speaking = false;
    if (peer.voiceIn !== was && peer.announced) {
      addSystem(`${displayName(peer)} ${peer.voiceIn ? 'entrou na' : 'saiu da'} voz`);
      if (voice.joined) chime(peer.voiceIn);
    }
    sendVoiceTo(peer);
    applyVoiceOutput();
    refresh();
  } else if ('bannerImage' in data) {
    peer.bannerImage = validBannerImage(data.bannerImage);
    refresh();
  } else if ('camera' in data) {
    peer.camOn = !!data.camera;
    updateCamWants();
    refresh();
  } else if ('camWatch' in data) {
    peer.camWantsMe = !!data.camWatch;
    sendCameraTo(peer);
  } else if ('restart' in data) {
    if (myId > peer.id) restartIce(peer); // they asked us to redo the connection
  } else if ('watching' in data) {
    peer.watching = Array.isArray(data.watching)
      ? data.watching.filter((id) => Number.isInteger(id)).slice(0, 16)
      : [];
    refresh();
  } else if ('watch' in data) {
    // Ignore a request that crossed with us stopping the share.
    const viewersBefore = viewerCount();
    peer.watchesMe = !!data.watch && isSharing();
    const viewersAfter = viewerCount();
    if (nativeShare.active) {
      syncNativeViewer(peer);
      refresh();
    } else {
      sendScreenTo(peer);
      // Adjust every active sender's bitrate budget smoothly without restarting
      // capture whenever the viewer count changes, so a 2nd viewer joining
      // doesn't saturate upload and stutter the 1st viewer.
      if (viewersBefore !== viewersAfter) {
        if ((viewersBefore >= 3) !== (viewersAfter >= 3)) retune();
        else {
          peers.forEach((p) => { if (p !== peer && p.watchesMe) tuneSender(p); });
          refresh();
        }
      } else {
        refresh();
      }
    }
  }
}

// We adjust every description we receive (it only changes what *we* send):
// - First m=audio section is the screen's sound: Chrome sends mono Opus unless
//   the other side says it plays stereo, so we request stereo + 128 kbps + FEC.
// - Second m=audio section is the voice channel: keep mono speech and enable
//   in-band FEC + DTX so mobile 4G/Wi-Fi packet loss doesn't pop or crackle.
// - Video starts from a low bandwidth guess, so the picture opened at 180p and
//   took ~20s to sharpen. A 2.5 Mbps starting guess opens it sharp right away
//   (and drops within seconds on slower links), while x-google-max-bitrate lifts
//   Chromium's internal ceiling so 1080p60 / 1440p60 can reach 8.5–12 Mbps.
const START_BITRATE_KBPS = 2500;
const MIN_BITRATE_KBPS = 600;
const MAX_BITRATE_KBPS = 14000;
function tuneOpusSection(section, extraParams) {
  const match = section.match(/a=rtpmap:(\d+) opus\/48000\/2/i);
  if (!match) return section;
  const pt = match[1];
  const dropKeys = new Set(extraParams.map((p) => p.split('=')[0]));
  const fmtpRe = new RegExp(`a=fmtp:${pt} ([^\r\n]*)`);
  if (fmtpRe.test(section)) {
    return section.replace(fmtpRe, (_, params) => {
      const kept = params.split(';').filter((p) => p && !dropKeys.has(p.split('=')[0]));
      return `a=fmtp:${pt} ${[...kept, ...extraParams].join(';')}`;
    });
  }
  return section.replace(
    new RegExp(`(a=rtpmap:${pt} [^\r\n]*)`),
    `$1\r\na=fmtp:${pt} ${extraParams.join(';')}`,
  );
}

function tuneDescription(description) {
  const raw = description.sdp ?? '';
  const parts = raw.split(/(?=m=)/);
  let audioIndex = 0;
  for (let i = 0; i < parts.length; i++) {
    let sec = parts[i];
    if (sec.startsWith('m=audio ')) {
      if (audioIndex === 0) {
        sec = tuneOpusSection(sec, ['stereo=1', 'sprop-stereo=1', 'maxaveragebitrate=128000', 'useinbandfec=1']);
      } else {
        // Keep in-band FEC for mobile packet loss, but avoid DTX (usedtx=1),
        // which cuts RTP between syllables and causes popping/chopping on phones.
        sec = tuneOpusSection(sec, ['stereo=0', 'useinbandfec=1', 'maxaveragebitrate=48000']);
      }
      audioIndex++;
    } else if (sec.startsWith('m=video ')) {
      const video = [...sec.matchAll(/a=rtpmap:(\d+) (VP8|VP9|H264|AV1)\/90000/gi)].map((m) => m[1]);
      for (const pt of new Set(video)) {
        const extra = [];
        const fmtp = new RegExp(`a=fmtp:${pt} ([^\r\n]*)`, 'g');
        if (fmtp.test(sec)) {
          sec = sec.replace(fmtp, (line, params) => {
            const add = [];
            if (!params.includes('x-google-start-bitrate')) add.push(`x-google-start-bitrate=${START_BITRATE_KBPS}`);
            if (!params.includes('x-google-min-bitrate')) add.push(`x-google-min-bitrate=${MIN_BITRATE_KBPS}`);
            if (!params.includes('x-google-max-bitrate')) add.push(`x-google-max-bitrate=${MAX_BITRATE_KBPS}`);
            return add.length ? `${line};${add.join(';')}` : line;
          });
        } else {
          extra.push(
            `x-google-start-bitrate=${START_BITRATE_KBPS}`,
            `x-google-min-bitrate=${MIN_BITRATE_KBPS}`,
            `x-google-max-bitrate=${MAX_BITRATE_KBPS}`,
          );
          sec = sec.replace(new RegExp(`(a=rtpmap:${pt} [^\r\n]*)`, 'g'), `$1\r\na=fmtp:${pt} ${extra.join(';')}`);
        }
      }
    }
    parts[i] = sec;
  }
  return { type: description.type, sdp: parts.join('') };
}

function handleProfile(peer, data) {
  peer.nick = cleanNick(data.nick);
  peer.photo = validPhoto(data.photo);
  peer.hwH264 = data.hwH264 === true || data.hwCodecs?.h264 === true;
  peer.hwCodecs = {
    h264: peer.hwH264,
    vp9: data.hwCodecs?.vp9 === true,
    av1: data.hwCodecs?.av1 === true,
  };
  peer.bannerColor = validBannerColor(data.banner);
  peer.resolveProfile();
  if (!peer.announced) {
    peer.announced = true; // wait for the nick so the line has a name
    addSystem(`${displayName(peer)} entrou`);
    notify(displayName(peer), 'entrou na sala', 'join');
  }
  refresh();
}

// Video only flows to peers that clicked "Assistir": everyone else gets a null
// track, so we don't encode for them and they don't decode anything.
// Resolves once the tracks are in place (switching screens waits for it).
function sendScreenTo(peer) {
  if (!peer.transceiver) return Promise.resolve(); // attached later, once that peer's offer arrives
  const jobs = [];
  const watching = !!localTrack && peer.watchesMe;
  const video = watching ? localTrack : null;
  if (peer.transceiver.sender.track !== video) {
    jobs.push(peer.transceiver.sender.replaceTrack(video)
      .then(() => video && tuneSender(peer))
      .catch((err) => console.warn(err)));
  }
  const audio = watching ? shareAudioOutboundTrack() : null;
  const audioSender = peer.audioTransceiver?.sender;
  if (audioSender && audioSender.track !== audio) {
    jobs.push(audioSender.replaceTrack(audio).catch((err) => console.warn(err)));
  }
  return Promise.all(jobs);
}

