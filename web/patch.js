// Keep the controls in .sona itself. Preview, Judge and every export consume
// this same source; no Web Audio effects have to be guessed at on export.
const number = n => String(Number(n.toFixed(6)));
const directive = name => new RegExp(`(^|;)([ \\t]*(?:${name})[ \\t]+)(\\d+)`, 'm');
export const readDirective = (code, name, fallback) => Number(code.match(directive(name))?.[3] ?? fallback);

export function setDirective(code, name, value) {
  const pattern = directive(name === 'rate' ? 'rate|sample_rate' : name);
  if (!pattern.test(code)) return `${name} ${value}\n${code}`;
  return code.replace(pattern, (_, sep, key) => sep + key + value);
}

// Older hashes and drafts stored knob values separately from their declarations.
export function applyParams(code, vars) {
  if (!vars) return code;
  return code.replace(/(\bparam\s+(\w+)\s*=\s*)-?[\d.]+([a-zA-Z]*)/g, (all, prefix, key, unit) => {
    const val = vars[key];
    if (typeof val !== 'string' || !/^-?(?:\d+\.?\d*|\.\d+)[a-zA-Z]*$/.test(val)) return all;
    return prefix + (/[a-z]$/i.test(val) ? val : val + unit);
  });
}

// Locate the final mastering chain without treating a sharp, string, comment
// or a nested layer's limiter as a top-level pipe.
export function insertEffect(code, effect) {
  const plain = code.replace(/\b[A-Ga-g]#\d|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|(?:#|\/\/)[^\n]*/g,
    text => ' '.repeat(text.length));
  const master = /(?:\|>\s*(?:normalize|limit)\s*\([^()]*\)\s*)+;?\s*$/.exec(plain);
  const at = master ? master.index : plain.trimEnd().replace(/;$/, '').trimEnd().length;
  return code.slice(0, at).trimEnd() + '\n  ' + effect + (master ? '\n  ' : '') + code.slice(at);
}

const notes = 'C C# D D# E F F# G G# A A# B'.split(' ');
function noteAt(n) {
  return notes[(n % 12 + 12) % 12] + Math.floor(n / 12);
}

function transpose(text, steps) {
  return text.replace(/\b([A-G])([#b]?)(-?\d+|maj7|maj9|m7|m9|add9)\b/g, (_, root, accidental, suffix) => {
    const n = notes.indexOf(root) + (accidental === '#' ? 1 : accidental === 'b' ? -1 : 0) + steps;
    if (Number.isFinite(Number(suffix))) return noteAt(n + 12 * Number(suffix));
    // A named pad chord has an implicit root octave of 3. Spell out the
    // transposed voicing so moving past B doesn't jump back down an octave.
    const intervals = { maj7:[0,4,7,11], maj9:[0,4,7,11,14], m7:[0,3,7,10], m9:[0,3,7,10,14], add9:[0,4,7,14] };
    return intervals[suffix].map(i => noteAt(36 + n + i)).join('+');
  });
}

export function shapePatch(source, { pitch, length, brightness }) {
  const ratio = 2 ** (pitch / 12);
  const factors = new Map();
  for (const [, name, unit] of source.matchAll(/^\s*param\s+(\w+)\s*=\s*-?[\d.]+([a-zA-Z]*)/gm)) {
    if (pitch && (name === 'tune' || unit === 'Hz')) factors.set(name, ratio);
    if (length !== 1 && ['s', 'ms', 'b'].includes(unit)) factors.set(name, length);
  }
  // Scale tokens, never arbitrary digits in identifiers, comments or partial
  // track data. Param ranges remain in their original, human-readable units.
  const token = /\bparam\s+\w+\s*=\s*-?[\d.]+[a-zA-Z]*(?:[ \t]*\([^)]*\))?|\b[A-G]#\d+|(?:#|\/\/)[^\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|(?<![\w.])(\d*\.?\d+)(Hz|ms|s|b|beats?)\b|\b[a-zA-Z_]\w*\b/g;
  let code = source;
  if (pitch || length !== 1) {
    code = source.replace(token, (text, value, unit, offset) => {
      if (text.startsWith('param ') || text.startsWith('#') || text.startsWith('//')) return text;
      if (unit) {
        const factor = unit === 'Hz' ? (factors.has('tune') ? 1 : ratio) : length;
        return factor === 1 ? text : number(value * factor) + unit;
      }
      if (factors.has(text) && !/^\s*=/.test(source.slice(offset + text.length))) {
        return `(${text} * ${number(factors.get(text))})`;
      }
      return pitch ? transpose(text, pitch) : text;
    });
  }
  if (brightness) {
    const tilt = number(brightness * .055);
    code = insertEffect(code, `|> eq(low=${-tilt}dB, high=${tilt}dB, low_freq=480Hz, high_freq=2500Hz)`);
    if (!/\|>\s*limit\s*\(/.test(code)) code += '\n  |> normalize(-14LUFS) |> limit(-1.2dB)';
  }
  return code;
}

// Only assist a slider edit, never a hand-authored render. Low, short tones
// can introduce DC, and retuned wide pads can cancel when summed to mono.
export function renderPatch(sona, code, title, { pitch, length, brightness }) {
  const render = () => sona.render({ code, title, include_png: false });
  let result = render();
  if (!result.error && (pitch || length !== 1 || brightness)) {
    const a = result.analysis;
    const fixes = [];
    if (Math.abs(a.dc_offset) > .02) fixes.push('|> hpf(25Hz)');
    if (a.stereo_correlation < -.25) fixes.push('|> width(0.7)');
    if (fixes.length) {
      code = insertEffect(code, fixes.join('\n  '));
      result = render();
    }
  }
  if (result.error) throw Error(result.error);
  return { code, result };
}

export function encodePatch(patch) {
  const bytes = new TextEncoder().encode(JSON.stringify(patch));
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return '#patch=' + btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function decodePatch(hash) {
  if (!hash.startsWith('#patch=')) return null;
  try {
    const bin = atob(hash.slice(7).replace(/-/g, '+').replace(/_/g, '/'));
    const text = new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(bin, ch => ch.charCodeAt(0)));
    if (!text.trimStart().startsWith('{')) return { c: text }; // legacy demo links
    const patch = JSON.parse(text);
    return typeof patch?.c === 'string' ? patch : null;
  } catch {
    return null;
  }
}

export function browserSnippet(code) {
  return `// Serve sona-wasm.js and sona.wasm beside your page. Click once to play.
const sound = import('./sona-wasm.js').then(async ({ loadSona }) => {
  const sona = await loadSona('./sona.wasm');
  const result = sona.render({ code: ${JSON.stringify(code).replaceAll('<', '\\u003c')}, include_png: false });
  if (result.error) throw new Error(result.error);
  return Uint8Array.from(atob(result.wav_base64), c => c.charCodeAt(0));
});
document.addEventListener('click', async () => {
  const ctx = new AudioContext();
  await ctx.resume();
  const src = ctx.createBufferSource();
  src.buffer = await ctx.decodeAudioData((await sound).buffer);
  src.connect(ctx.destination);
  src.onended = () => ctx.close();
  src.start();
}, { once: true });`;
}

export function agentPrompt(code) {
  return `Edit the following game/app sound effect as editable .sona code. Ask what to change if unspecified. Preserve its seed and knobs unless needed. Finish with normalize and limit.
Save as sound.sona, run "sona render sound.sona -o sound.wav --png proof.png --json" or MCP sona_render, and inspect the spectrogram and hf_diff spikes. Verify verdict == "pass" and clipping_samples == 0. Return the updated code, WAV and QA results.

\`\`\`sona
${code.trimEnd()}
\`\`\``;
}
