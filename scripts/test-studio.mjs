// Run offline with Node 22+: node scripts/test-studio.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { loadSona } from '../web/sona-wasm.js';
import { groups } from '../web/pads.js';
import {
  applyParams, decodePatch, encodePatch, insertEffect, renderPatch, shapePatch,
} from '../web/patch.js';

const wasm = readFileSync(new URL('../web/sona.wasm', import.meta.url));
const sona = await loadSona('data:application/wasm;base64,' + wasm.toString('base64'));
const presets = sona.presets();
for (const id of Object.values(groups).flat()) assert(presets.some(p => p.name === id), id);

const patch = { c: 'param pitch = 440Hz (220Hz..880Hz)\nsine(pitch) # 🎹', v: { pitch: '330Hz' }, s: 17 };
assert.deepEqual(decodePatch(encodePatch(patch)), patch);
assert.equal(decodePatch('#patch=' + btoa('sine(C4)')).c, 'sine(C4)');
assert.match(applyParams(patch.c, patch.v), /^param pitch = 330Hz \(220Hz\.\.880Hz\)/);
assert.equal(insertEffect('sine(F#4) |> normalize(-14LUFS) |> limit(-1.2dB) # last', '|> hpf(25Hz)'),
  'sine(F#4)\n  |> hpf(25Hz)\n  |> normalize(-14LUFS) |> limit(-1.2dB) # last');

let checks = 0, maxDiff = 0;
for (const { name, code: source } of presets) {
  let original;
  for (const [pitch, length, brightness] of [
    [0, 1, 0], [7, 1, 0], [0, 1.3, 0], [0, 1, 75], [-12, .5, -100], [12, 1.5, 100],
  ]) {
    const controls = { pitch, length, brightness };
    const key = `${name} ${JSON.stringify(controls)}`;
    const shaped = shapePatch(source, controls);
    const { code, result } = renderPatch(sona, shaped, name, controls);
    const { analysis, wav_base64: wav } = result;
    assert.equal(analysis.verdict, 'pass', `${key}: ${analysis.notes}`);
    assert.equal(analysis.clipping_samples, 0, key);
    if (!original) {
      assert.equal(code, source, key);
      original = result;
    } else {
      assert(wav !== original.wav_base64, `${key} had no audible effect`);
      if (length > 1) assert(analysis.duration_sec > original.analysis.duration_sec, key);
    }
    maxDiff = Math.max(maxDiff, analysis.hf_diff_max);
    checks++;
  }
}
console.log(`${checks} renders across ${presets.length} presets passed, 0 clipped samples, max hf_diff ${maxDiff}`);
