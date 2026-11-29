// ---------- supressão de ruído ----------

// Three modes in the voice settings: "ia" runs RNNoise (a small neural network,
// static/ruido/) on the mic in an AudioWorklet, like Discord's Krisp: it also
// takes out keyboard, mouse and fans. "browser" is the browser's own
// suppression (steady hiss only). "off" sends the mic as it is. Everything
// runs on this computer; nothing goes to the server.
const RNNOISE_PROCESSOR = '@sapphi-red/web-noise-suppressor/rnnoise';
const RNNOISE_RATE = 48000; // the network only works on 48 kHz audio
// The smallest WebAssembly module that uses SIMD (from wasm-feature-detect):
// the RNNoise build here needs it (every browser since 2021–2023 has it).
const WASM_SIMD_PROBE = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11]);
const denoiser = { ctx: null, loading: null, wasm: null, problem: '' };

function savedNoiseMode() {
  const mode = load('noiseMode');
  if (['ia', 'browser', 'off'].includes(mode)) return mode;
  // The default, like Discord's Krisp: it costs ~1.5% of one core (measured on
  // a Ryzen 5 5500). Whoever had turned the old switch off stays off.
  return load('noiseSuppression') === 'off' ? 'off' : 'ia';
}

// Why "ia" can't run here, or '' when it can.
function denoiserProblem() {
  if (!window.AudioWorkletNode || !voice.ctx?.audioWorklet) return 'Este navegador não roda a supressão avançada.';
  if (!WebAssembly?.validate?.(WASM_SIMD_PROBE)) return 'Este navegador não roda a supressão avançada (falta WebAssembly SIMD).';
  if (voice.ctx.sampleRate !== RNNOISE_RATE) return `A supressão avançada precisa de som a 48 kHz e o seu está a ${(voice.ctx.sampleRate / 1000).toLocaleString('pt-BR')} kHz.`;
  return '';
}

// Loads the worklet and the network once per AudioContext. Resolves to true
// when "ia" can run; otherwise denoiser.problem says why.
function loadDenoiser() {
  if (denoiser.ctx === voice.ctx && denoiser.loading) return denoiser.loading;
  denoiser.ctx = voice.ctx;
  denoiser.problem = denoiserProblem();
  if (denoiser.problem) return (denoiser.loading = Promise.resolve(false));
  denoiser.loading = Promise.all([
    denoiser.wasm ?? fetch('/ruido/rnnoise.wasm').then((res) => {
      if (!res.ok) throw new Error(`rnnoise.wasm ${res.status}`);
      return res.arrayBuffer();
    }),
    voice.ctx.audioWorklet.addModule('/ruido/rnnoise-worklet.js'),
  ]).then(([wasm]) => {
    denoiser.wasm = wasm;
    return true;
  }).catch((err) => {
    console.warn('supressão de ruído', err);
    denoiser.problem = 'Não deu para carregar a supressão avançada.';
    denoiser.loading = null; // try again next time
    return false;
  });
  return denoiser.loading;
}

function denoiserReady() {
  return voice.noise === 'ia' && !!denoiser.wasm && denoiser.ctx === voice.ctx && !denoiser.problem;
}

// Before opening the mic: with "ia" wanted, get the network ready (the mic
// constraints depend on whether it runs).
async function prepareNoise() {
  if (voice.noise === 'ia' && voice.ctx) await loadDenoiser();
  renderNoiseNote();
}

// The browser's own suppression is on for "browser", and for "ia" when the
// network can't run here (better than nothing). Never both: twice is worse.
function browserNoiseSuppression() {
  return voice.noise === 'browser' || (voice.noise === 'ia' && !denoiserReady());
}

// mic track → (RNNoise) → out. drop() frees the audio nodes.
function micChain(track) {
  const source = voice.ctx.createMediaStreamSource(new MediaStream([track]));
  let node = null;
  if (denoiserReady()) {
    node = new AudioWorkletNode(voice.ctx, RNNOISE_PROCESSOR, {
      channelCount: 1, // the voice is mono; a stereo mic is mixed down first
      channelCountMode: 'explicit',
      processorOptions: { maxChannels: 1, wasmBinary: denoiser.wasm },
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
  const problem = voice.noise === 'ia' && denoiser.ctx === voice.ctx ? denoiser.problem : '';
  note.textContent = problem ? `${problem} Usando a do navegador.` : '';
  note.hidden = !problem;
}
