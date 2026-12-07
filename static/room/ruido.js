// ---------- supressão de ruído ----------

// Four modes in the voice settings, everything on this computer (nothing goes
// to the server), in an AudioWorklet between the mic and the mix:
// - "forte": GTCRN, a newer neural network (static/ruido/). It also takes out
//   music, like a guitar played next to the mic (RNNoise lets most of it
//   through: an instrument's notes look like a voice to it). ~4.7% of one
//   core on a Ryzen 5 5500. The default on computers.
// - "leve": RNNoise, smaller (~1.5% of one core): keyboard, mouse and fans.
// - "browser": the device/browser's own hardware DSP suppression (default on
//   phones: keeps hardware echo cancellation intact and avoids AudioWorklet
//   buffer underruns/popping while decoding video).
// - "off": the mic as it is.
const NOISE_MODELS = {
  forte: { wasm: '/ruido/gtcrn.wasm', worklet: '/ruido/gtcrn-worklet.js', processor: '@sapphi-red/web-noise-suppressor/gtcrn' },
  leve: { wasm: '/ruido/rnnoise.wasm', worklet: '/ruido/rnnoise-worklet.js', processor: '@sapphi-red/web-noise-suppressor/rnnoise' },
};
const NOISE_RATE = 48000; // both networks run on 48 kHz audio here
// The smallest WebAssembly module that uses SIMD (from wasm-feature-detect):
// the builds here need it (every browser since 2021–2023 has it).
const WASM_SIMD_PROBE = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11]);
// Per model: { ctx, loading, wasm, problem } (the worklet is loaded per AudioContext).
const denoisers = {};

function isNeuralMode(mode = voice.noise) {
  return mode in NOISE_MODELS;
}

function savedNoiseMode() {
  const isMobile = matchMedia('(pointer: coarse)').matches || /android|iphone|ipad|ipod|mobile/i.test(navigator.userAgent);
  const mode = load('noiseMode');
  // Migrate older mobile sessions that defaulted to neural GTCRN ('forte'/'ia')
  // back to hardware DSP ('browser'), unless the user explicitly picked a mode.
  if (isMobile && load('noiseModeExplicit') !== '1' && ['forte', 'leve', 'ia'].includes(mode)) {
    save('noiseMode', 'browser');
    return 'browser';
  }
  if (['forte', 'leve', 'browser', 'off'].includes(mode)) return mode;
  if (mode === 'ia') return isMobile ? 'browser' : 'forte';
  if (load('noiseSuppression') === 'off') return 'off'; // the old on/off switch
  return isMobile ? 'browser' : 'forte';
}

// Why a neural mode can't run here, or '' when it can.
function denoiserProblem() {
  if (!window.AudioWorkletNode || !voice.ctx?.audioWorklet) return 'Este navegador não roda a supressão por IA.';
  if (!WebAssembly?.validate?.(WASM_SIMD_PROBE)) return 'Este navegador não roda a supressão por IA (falta WebAssembly SIMD).';
  if (voice.ctx.sampleRate !== NOISE_RATE) return `A supressão por IA precisa de som a 48 kHz e o seu está a ${(voice.ctx.sampleRate / 1000).toLocaleString('pt-BR')} kHz.`;
  return '';
}

function denoiserFor(mode = voice.noise) {
  return (denoisers[mode] ??= { ctx: null, loading: null, wasm: null, problem: '' });
}

// Loads a model's worklet and network once per AudioContext. Resolves to true
// when it can run; otherwise its `problem` says why.
function loadDenoiser(mode = voice.noise) {
  const model = NOISE_MODELS[mode];
  const d = denoiserFor(mode);
  if (d.ctx === voice.ctx && d.loading) return d.loading;
  d.ctx = voice.ctx;
  d.problem = denoiserProblem();
  if (d.problem) return (d.loading = Promise.resolve(false));
  d.loading = Promise.all([
    d.wasm ?? fetch(model.wasm).then((res) => {
      if (!res.ok) throw new Error(`${model.wasm} ${res.status}`);
      return res.arrayBuffer();
    }),
    voice.ctx.audioWorklet.addModule(model.worklet),
  ]).then(([wasm]) => {
    d.wasm = wasm;
    return true;
  }).catch((err) => {
    console.warn('supressão de ruído', err);
    d.problem = 'Não deu para carregar a supressão por IA.';
    d.loading = null; // try again next time
    return false;
  });
  return d.loading;
}

function denoiserReady() {
  if (!isNeuralMode()) return false;
  const d = denoiserFor();
  return !!d.wasm && d.ctx === voice.ctx && !d.problem;
}

// Before opening the mic: with a neural mode wanted, get the network ready
// (the mic constraints depend on whether it runs).
async function prepareNoise() {
  if (isNeuralMode() && voice.ctx) await loadDenoiser();
  renderNoiseNote();
}

// The browser's own suppression is on for "browser", and for a neural mode
// that can't run here (better than nothing). Never both: twice is worse.
function browserNoiseSuppression() {
  return voice.noise === 'browser' || (isNeuralMode() && !denoiserReady());
}

// mic track → (network) → out. drop() frees the audio nodes.
function micChain(track) {
  const source = voice.ctx.createMediaStreamSource(new MediaStream([track]));
  let node = null;
  if (denoiserReady()) {
    node = new AudioWorkletNode(voice.ctx, NOISE_MODELS[voice.noise].processor, {
      channelCount: 1, // the voice is mono; a stereo mic is mixed down first
      channelCountMode: 'explicit',
      processorOptions: { maxChannels: 1, wasmBinary: denoiserFor().wasm },
    });
    source.connect(node);
  }
  return {
    source,
    out: node ?? source,
    drop() {
      source.disconnect();
      if (!node) return;
      node.port.postMessage('destroy'); // frees the network's memory in the worklet
      node.disconnect();
    },
  };
}

function renderNoiseNote() {
  const note = $('vs-ns-note');
  if (!note) return;
  const d = isNeuralMode() ? denoiserFor() : null;
  const problem = d && d.ctx === voice.ctx ? d.problem : '';
  note.textContent = problem ? `${problem} Usando a do navegador.` : '';
  note.hidden = !problem;
}
