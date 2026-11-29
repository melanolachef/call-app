# Supressão de ruído (GTCRN e RNNoise)

Arquivos de terceiros, copiados sem alteração (só tirei a linha do source map do
worklet) do pacote npm `@sapphi-red/web-noise-suppressor` **0.4.2**:

| Aqui | No pacote | SHA-256 do original |
|---|---|---|
| `rnnoise.wasm` | `dist/rnnoise_simd.wasm` | `378fd17c294db15ee4e818ba5ef072242a21c8ad7445b483f7f46d7dc4f2c253` |
| `rnnoise-worklet.js` | `dist/rnnoise/workletProcessor.js` | `b9e3668f444e7ea1303158f62be81ee62ae126482d0548d5b37e470b6f5a0899` |
| `gtcrn.wasm` | `dist/gtcrn.wasm` | `01a5286ddaa1ce6d0dd5510bd9241f3bf0cc727a05d5767ae6881d85d9983719` |
| `gtcrn-worklet.js` | `dist/gtcrn/workletProcessor.js` | `6d953111d7baac2712300f2706fd0327a3d3104a5f4fecd1ae6a31daed67098f` |

Quem usa é `static/room/ruido.js`. Para atualizar: `npm pack
@sapphi-red/web-noise-suppressor`, copiar os dois arquivos e trocar a versão e os
hashes acima.

## Licenças

- [web-noise-suppressor](https://github.com/sapphi-red/web-noise-suppressor): MIT, texto abaixo.
- [rnnoise-wasm](https://github.com/shiguredo/rnnoise-wasm) (Shiguredo), que compila o RNNoise para WebAssembly: Apache 2.0.
- [GTCRN](https://github.com/Xiaobin-Rong/gtcrn) (Rong Xiaobin), compilado por [gtcrn-wasm](https://github.com/sapphi-red/gtcrn-wasm): MIT; usa o [pffft](https://bitbucket.org/jpommier/pffft) (licença no começo de `gtcrn-worklet.js`, que fica junto do arquivo).
- [RNNoise](https://github.com/xiph/rnnoise) (Xiph.Org, Mozilla, Jean-Marc Valin): BSD de 3 cláusulas, texto abaixo.

### MIT (web-noise-suppressor)

MIT License

Copyright (c) 2022 翠 / green

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

### BSD de 3 cláusulas (RNNoise)

Copyright (c) 2017, Mozilla
Copyright (c) 2007-2017, Jean-Marc Valin
Copyright (c) 2005-2017, Xiph.Org Foundation
Copyright (c) 2003-2004, Mark Borgerding

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:

- Redistributions of source code must retain the above copyright
  notice, this list of conditions and the following disclaimer.
- Redistributions in binary form must reproduce the above copyright
  notice, this list of conditions and the following disclaimer in the
  documentation and/or other materials provided with the distribution.
- Neither the name of the Xiph.Org Foundation nor the names of its
  contributors may be used to endorse or promote products derived from
  this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE FOUNDATION
OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
