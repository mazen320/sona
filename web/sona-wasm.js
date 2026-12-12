/**
 * Zero-dependency WebAssembly loader for `sona` (pure-Rust audio engine).
 *
 * Usage:
 *   import { loadSona } from './sona-wasm.js';
 *   const sona = await loadSona('./sona.wasm');
 *   const result = sona.render({ code: 'bell(E6) |> reverb(room=0.5, mix=0.3) |> normalize(-14LUFS) |> limit(-1dB)' });
 */

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8');

export async function loadSona(wasmUrl = './sona.wasm') {
  let instance;
  let wasmBytes = 0;

  if (typeof WebAssembly.instantiateStreaming === 'function' && typeof fetch === 'function') {
    const resp = await fetch(wasmUrl);
    if (!resp.ok) throw new Error(`Failed to fetch ${wasmUrl} (${resp.status})`);
    const buf = await resp.arrayBuffer();
    wasmBytes = buf.byteLength;
    const mod = await WebAssembly.instantiate(buf, {});
    instance = mod.instance;
  } else {
    const resp = await fetch(wasmUrl);
    const buf = await resp.arrayBuffer();
    wasmBytes = buf.byteLength;
    const mod = await WebAssembly.instantiate(buf, {});
    instance = mod.instance;
  }

  const { memory, sona_alloc, sona_free, sona_render, sona_judge, sona_reverse, sona_reverse_mode, sona_presets, sona_version } = instance.exports;

  function readAndFreePacked(packedBigInt) {
    const packed = BigInt(packedBigInt);
    if (packed === 0n) throw new Error('WASM allocation failed');
    const ptr = Number(packed >> 32n);
    const len = Number(packed & 0xffff_ffffn);
    const view = new Uint8Array(memory.buffer, ptr, len);
    const str = decoder.decode(view);
    sona_free(ptr, len);
    return str;
  }

  const { sona_impact_compile, sona_impact_trigger, sona_impact_rate, sona_impact_fit } = instance.exports;

  function withBytes(bytes, callback) {
    const ptr = sona_alloc(bytes.length);
    if (!ptr) throw new Error('WASM allocation failed');
    try {
      new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
      return callback(ptr, bytes.length);
    } finally {
      sona_free(ptr, bytes.length);
    }
  }

  return {
    wasmBytes,
    compileImpact(code) {
      const result = withBytes(encoder.encode(code), sona_impact_compile);
      if (result) throw new Error(JSON.parse(readAndFreePacked(result)).error);
    },
    triggerImpact(force, damping, size, room) {
      const packed = sona_impact_trigger(force, damping, size, room);
      if (!packed) throw new Error('Impact patch could not render with these controls');
      const ptr = Number(packed >> 32n);
      const frames = Number(packed & 0xffff_ffffn);
      // Borrowed views must be copied before the next trigger or WASM memory growth.
      return {
        left: new Float32Array(memory.buffer, ptr, frames),
        right: new Float32Array(memory.buffer, ptr + frames * 4, frames),
        sampleRate: sona_impact_rate(),
      };
    },
    fitImpact(soft, hard) {
      const packed = withBytes(soft, (softPtr, softLength) =>
        withBytes(hard, (hardPtr, hardLength) => sona_impact_fit(softPtr, softLength, hardPtr, hardLength)));
      const result = JSON.parse(readAndFreePacked(packed));
      if (result.error) throw new Error(result.error);
      return result;
    },
    version() {
      return readAndFreePacked(sona_version());
    },
    presets() {
      return JSON.parse(readAndFreePacked(sona_presets()));
    },
    judge(options) {
      const bytes = options instanceof Uint8Array ? options
        : options instanceof ArrayBuffer ? new Uint8Array(options)
        : encoder.encode(JSON.stringify(options));
      const result = JSON.parse(readAndFreePacked(withBytes(bytes, sona_judge)));
      if (result.error) throw new Error(result.error);
      return result;
    },
    render(options) {
      const t0 = typeof performance !== 'undefined' ? performance.now() : Date.now();
      const payload = encoder.encode(JSON.stringify(options));
      const ptr = sona_alloc(payload.length);
      if (!ptr) throw new Error('WASM alloc failed');
      new Uint8Array(memory.buffer, ptr, payload.length).set(payload);
      const packed = sona_render(ptr, payload.length);
      sona_free(ptr, payload.length);
      const jsonStr = readAndFreePacked(packed);
      const res = JSON.parse(jsonStr);
      const t1 = typeof performance !== 'undefined' ? performance.now() : Date.now();
      res.render_ms = Math.round((t1 - t0) * 100) / 100;
      return res;
    },
    reverse(wavUint8Array, mode = 'hifi') {
      const t0 = typeof performance !== 'undefined' ? performance.now() : Date.now();
      const bytes = wavUint8Array instanceof Uint8Array ? wavUint8Array : new Uint8Array(wavUint8Array);
      const ptr = sona_alloc(bytes.length);
      if (!ptr) throw new Error('WASM alloc failed');
      new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
      const flag = mode === 'auto' ? 5 : mode === 'bank' ? 4 : mode === 'ddsp' ? 3 : mode === 'ddsp-direct' ? 2 : mode === 'synth' ? 1 : 0;
      const packed = sona_reverse_mode ? sona_reverse_mode(ptr, bytes.length, flag) : sona_reverse(ptr, bytes.length);
      sona_free(ptr, bytes.length);
      const jsonStr = readAndFreePacked(packed);
      const res = JSON.parse(jsonStr);
      const t1 = typeof performance !== 'undefined' ? performance.now() : Date.now();
      res.reverse_ms = Math.round((t1 - t0) * 100) / 100;
      return res;
    },
  };
}
