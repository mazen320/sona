import { loadSona } from './sona-wasm.js';
import { mountJudge } from './judge.js';
import { groups, soundName, soundPad } from './pads.js';
import {
  agentPrompt, applyParams, browserSnippet, decodePatch, encodePatch,
  insertEffect, readDirective, renderPatch, setDirective, shapePatch,
} from './patch.js';

const el = id => document.getElementById(id);
const editor = el('code-editor');
const state = {
  presets: [], category: 'ui', name: '', base: '', baseline: '', original: null,
  render: null, job: 0, sourceNode: null, gainNode: null, audioCtx: null,
  playing: false, loop: false, side: 'generated',
};
const showJudge = mountJudge({
  state, editor, insertSnippet, stopAudio, volumeFraction, downloadBlob,
  request: body => state.sona.judge(body),
});
const bytes = b64 => Uint8Array.fromBase64 ? Uint8Array.fromBase64(b64) : Uint8Array.from(atob(b64), c => c.charCodeAt(0));
const pressed = (button, on) => button.setAttribute('aria-pressed', String(on));
const advanced = () => !el('advanced').hidden;
const presetText = preset => preset.code.replace(/\r\n/g, '\n').trim() + '\n';
const controls = ['pitch', 'length', 'brightness'];
const slider = name => el(name + '-slider');
const tweaks = () => Object.fromEntries(controls.map(name => [name, slider(name).valueAsNumber]));

function status(message = '', error = false) {
  el('status-msg').textContent = message;
  el('status-msg').classList.toggle('error', error);
}

function toggleAdvanced(open) {
  el('advanced').hidden = !open;
  el('picker').hidden = open;
  el('advanced-toggle').setAttribute('aria-expanded', String(open));
  document.body.classList.toggle('editing', open);
  if (open) {
    if (state.render && state.render !== state.judged) judgeCurrent();
    showProof();
    updateGutter();
  }
  window.scrollTo(0, 0);
}
el('advanced-toggle').onclick = () => toggleAdvanced(!advanced());
el('btn-edit').onclick = () => {
  toggleAdvanced(true);
  editor.focus({ preventScroll: true });
};
document.addEventListener('click', e => {
  if (!el('demos').contains(e.target)) el('demos').open = false;
});
for (const tab of document.querySelectorAll('[data-view]')) {
  tab.onclick = () => {
    for (const other of document.querySelectorAll('[data-view]')) {
      pressed(other, other === tab);
      el(other.dataset.view).hidden = other !== tab;
    }
    showProof();
  };
}

// Preset navigation
function selectCategory(category) {
  state.category = category;
  for (const tab of document.querySelectorAll('[data-cat]')) pressed(tab, tab.dataset.cat === category);
  el('preset-search').hidden = category !== 'more';
  el('preset-search').value = '';
  renderPads();
}
function renderPads() {
  const list = el('preset-list');
  const query = el('preset-search').value.trim().toLowerCase();
  const group = groups[state.category];
  // Surface the rest of the library first, but search all events from here.
  const featured = Object.values(groups).flat();
  const presets = group ? group.map(id => state.presets.find(p => p.name === id)).filter(Boolean)
    : state.presets.filter(p => `${soundName(p.name)} ${p.name} ${p.description}`.toLowerCase().includes(query))
      .sort((a, b) => featured.includes(a.name) - featured.includes(b.name) || (b.category === 'sfx') - (a.category === 'sfx'));
  list.classList.toggle('more', !group);
  list.replaceChildren(...presets.map(p => {
    const pad = soundPad(p);
    pressed(pad, p.name === state.name);
    pad.onclick = () => selectPreset(p, true);
    return pad;
  }));
  list.scrollTop = 0;
  if (!presets.length) {
    const empty = document.createElement('div');
    empty.className = 'empty';
    empty.textContent = 'No matching sounds. Try “click” or “impact”.';
    list.append(empty);
  }
}
function selectPreset(preset, play) {
  if (!preset) return;
  if (location.hash) history.replaceState(null, '', location.pathname + location.search);
  loadPatch({ name: preset.name, code: presetText(preset) });
  return renderAndPlay(play);
}
for (const tab of document.querySelectorAll('[data-cat]')) tab.onclick = () => selectCategory(tab.dataset.cat);
el('preset-search').oninput = renderPads;
el('preset-select').onchange = e => selectPreset(state.presets.find(p => p.name === e.target.value), true);

// Drafts use the existing Studio storage keys and preserve the unscaled
// source separately, so restoring an edit never applies its sliders twice.
const DRAFTS_KEY = 'sona.drafts.v1', SESSION_KEY = 'sona.session.v1';
let memoryDrafts, draftTimer;
function drafts() {
  if (memoryDrafts) return memoryDrafts;
  try {
    return JSON.parse(localStorage.getItem(DRAFTS_KEY) || '[]')
      .filter(d => typeof d?.code === 'string' && typeof d.id === 'string');
  } catch { return []; }
}
function writeDrafts(items) {
  const kept = items.slice(0, 12);
  try {
    localStorage.setItem(DRAFTS_KEY, JSON.stringify(kept));
    memoryDrafts = null;
  } catch { memoryDrafts = kept; }
}
function draftList() {
  const select = el('draft-select');
  const chosen = select.value;
  const others = drafts().filter(d => d.id !== state.draftId);
  const newestWasListed = [...select.options].some(option => option.value === others[0]?.id);
  select.replaceChildren(...others.map(d => new Option(`${d.name} · ${new Date(d.at).toLocaleString()}`, d.id)));
  if (newestWasListed && others.some(d => d.id === chosen)) select.value = chosen;
  el('draft-bar').hidden = !others.length;
}
function saveDraft() {
  clearTimeout(draftTimer);
  if (!state.draftId) return;
  const edited = editor.value !== state.baseline && editor.value.trim() !== '';
  const all = drafts();
  const others = all.filter(d => d.id !== state.draftId);
  const draft = { id: state.draftId, at: Date.now(), name: state.name, code: editor.value,
    base: state.base, tweaks: tweaks(), seed: Number(el('seed-input').value), rate: el('sample-rate').value };
  if (edited) writeDrafts([draft, ...others]);
  else if (others.length < all.length) writeDrafts(others);
  try {
    if (edited) sessionStorage.setItem(SESSION_KEY, JSON.stringify({ id: draft.id, url: location.href }));
    else sessionStorage.removeItem(SESSION_KEY);
  } catch {}
  el('edited-tag').textContent = memoryDrafts ? 'In memory' : 'Autosaved';
  el('edited-tag').hidden = !edited;
  draftList();
}
function noteEdit() {
  clearTimeout(draftTimer);
  draftTimer = setTimeout(saveDraft, 250);
}
function restoreDraft(id) {
  const draft = drafts().find(d => d.id === id);
  if (!draft) return false;
  const origin = state.presets.find(p => p.name === draft.name);
  loadPatch({ ...draft, baseline: origin ? presetText(origin) : null });
  return true;
}
function resumeSession() {
  try {
    const session = JSON.parse(sessionStorage.getItem(SESSION_KEY));
    return session?.url === location.href && restoreDraft(session.id);
  } catch { return false; }
}
el('btn-draft-restore').onclick = () => {
  if (restoreDraft(el('draft-select').value)) renderAndPlay(false);
};
el('btn-draft-discard').onclick = () => {
  writeDrafts(drafts().filter(d => d.id !== el('draft-select').value));
  draftList();
};
window.addEventListener('pagehide', saveDraft);
document.addEventListener('visibilitychange', () => { if (document.hidden) saveDraft(); });
window.addEventListener('storage', e => { if (e.key === DRAFTS_KEY) draftList(); });

function loadPatch({ name, code, base, seed, rate, vars, baseline, id, tweaks: values }) {
  saveDraft();
  stopAudio();
  clearTimeout(previewTimer);
  state.name = name;
  state.original = null;
  setSide('generated');
  state.draftId = id || Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
  state.base = applyParams(base ?? code, vars);
  if (Number.isSafeInteger(seed) && seed >= 0 && seed !== readDirective(state.base, 'seed', 1337)) {
    state.base = setDirective(state.base, 'seed', seed);
  }
  const sampleRate = Number(rate ?? readDirective(state.base, 'rate|sample_rate', el('sample-rate').value));
  if ([22050, 44100, 48000].includes(sampleRate) && sampleRate !== readDirective(state.base, 'rate|sample_rate', 44100)) {
    state.base = setDirective(state.base, 'rate', sampleRate);
  }
  state.baseline = baseline === undefined ? state.base : baseline;
  el('track-title').textContent = soundName(name);
  el('active-title').textContent = name + '.sona';
  const select = el('preset-select');
  select.querySelector('[data-custom]')?.remove();
  if (!state.presets.some(p => p.name === name)) {
    const custom = new Option(name, name);
    custom.dataset.custom = '';
    select.add(custom);
  }
  select.value = name;
  if (!el('preset-list').childElementCount || (state.category !== 'more' && !groups[state.category].includes(name))) {
    selectCategory(Object.keys(groups).find(key => groups[key].includes(name)) || 'more');
  }
  for (const pad of document.querySelectorAll('.pad')) pressed(pad, pad.dataset.preset === name);
  setSliders(values);
  updateSource();
  editor.scrollTop = editor.scrollLeft = 0;
  updateGutter();
  el('macro-rack').replaceChildren();
  el('macro-rack').hidden = true;
  saveDraft();
}

// The editor is the rendered, portable source. A manual edit commits the
// visible slider changes as the new starting point, without losing any code.
function updateGutter() {
  el('gutter').textContent = editor.value.split('\n').map((_, i) => i + 1).join('\n');
  el('gutter').scrollTop = editor.scrollTop;
}
function syncSettings() {
  el('seed-input').value = readDirective(editor.value, 'seed', 1337);
  const rate = readDirective(editor.value, 'rate|sample_rate', 44100);
  const select = el('sample-rate');
  if (![...select.options].some(o => Number(o.value) === rate)) select.add(new Option(`${rate} Hz`, rate));
  select.value = rate;
}
function updateSource() {
  const top = editor.scrollTop;
  editor.value = shapePatch(state.base, tweaks());
  editor.scrollTop = top;
  updateGutter();
  syncSettings();
}
editor.onscroll = () => { el('gutter').scrollTop = editor.scrollTop; };
editor.oninput = () => {
  clearTimeout(previewTimer);
  state.job++;
  state.base = editor.value;
  setSliders();
  syncSettings();
  updateGutter();
  el('qa-badge').hidden = true;
  el('render-stats').textContent = 'Not rendered · Ctrl + Enter';
  noteEdit();
};
function insertSnippet(snippet) {
  const kick = editor.value.match(/^[ \t]*let[ \t]+(\w*kick\w*)/m);
  if (kick) snippet = snippet.replace('repeat(8, 1b, kick())', kick[1]);
  const next = insertEffect(editor.value, snippet);
  editor.focus();
  editor.select();
  if (!document.execCommand('insertText', false, next)) {
    editor.value = next;
    editor.dispatchEvent(new Event('input'));
  }
  const start = next.lastIndexOf(snippet);
  editor.setSelectionRange(start, start + snippet.length);
}
el('fx-select').onchange = e => {
  if (e.target.value) insertSnippet(e.target.value);
  e.target.value = '';
};
function changeSetting(name, value) {
  state.base = setDirective(state.base, name, value);
  updateSource();
  noteEdit();
  renderAndPlay(true);
}
el('seed-input').onchange = e => {
  if (e.target.validity.valid && e.target.value) changeSetting('seed', e.target.valueAsNumber);
  else syncSettings();
};
el('sample-rate').onchange = e => changeSetting('rate', e.target.value);
el('btn-rand-seed').onclick = () => changeSetting('seed', Math.floor(Math.random() * 1000000));

// Sliders
function paintRange(input, label) {
  const fraction = (input.valueAsNumber - Number(input.min)) / (Number(input.max) - Number(input.min));
  input.style.setProperty('--pct', `${fraction * 100}%`);
  input.setAttribute('aria-valuetext', label);
  const output = input.parentElement.querySelector('output');
  if (output) output.value = label;
}
function paintControl(name) {
  const input = slider(name);
  const v = input.valueAsNumber;
  const labels = {
    pitch: `${v > 0 ? '+' : ''}${v} semitone${Math.abs(v) === 1 ? '' : 's'}`,
    length: `${v.toFixed(2)}×`,
    brightness: v ? `${v < 0 ? 'Dark' : 'Crisp'} ${Math.abs(v)}%` : 'Neutral',
  };
  paintRange(input, labels[name]);
}
function setSliders(values) {
  for (const name of controls) {
    slider(name).value = values?.[name] ?? slider(name).defaultValue;
    paintControl(name);
  }
}
let previewTimer;
function queuePreview() {
  state.job++;
  updateSource();
  noteEdit();
  clearTimeout(previewTimer);
  el('qa-badge').hidden = editor.value !== state.render?.code;
  // Long music examples are synchronous WASM renders: wait for release.
  if (!state.render || state.render.buffer.duration < 6) previewTimer = setTimeout(commitPreview, 90);
}
function commitPreview() {
  if (editor.value !== state.render?.code) renderAndPlay(true);
}
for (const name of controls) {
  slider(name).oninput = () => { paintControl(name); queuePreview(); };
  slider(name).onchange = commitPreview;
}
el('btn-reset').onclick = () => { setSliders(); updateSource(); noteEdit(); renderAndPlay(true); };

function renderParams(params) {
  const rack = el('macro-rack');
  rack.hidden = !params.length;
  const signature = JSON.stringify(params.map(({ name, min, max, unit }) => [name, min, max, unit]));
  if (!rack.childElementCount || rack.dataset.signature !== signature) {
    rack.dataset.signature = signature;
    rack.replaceChildren(...params.map(p => {
      const label = document.createElement('label');
      const input = document.createElement('input');
      input.type = 'range';
      input.setAttribute('aria-label', p.name);
      input.min = p.min ?? Math.min(0, p.default * 2);
      input.max = p.max ?? Math.max(1, p.default * 2);
      input.step = (input.max - input.min) / 200 || .01;
      input.oninput = () => {
        const value = Number(input.valueAsNumber.toFixed(6)) + p.unit;
        paintRange(input, value);
        state.base = applyParams(state.base, { [p.name]: value });
        queuePreview();
      };
      input.onchange = commitPreview;
      label.append(p.name, document.createElement('output'), input);
      return label;
    }));
  }
  rack.querySelectorAll('input').forEach((input, i) => {
    input.value = params[i].default;
    paintRange(input, `${params[i].default}${params[i].unit}`);
  });
}

// Playback and render ownership. A stale decode must never overwrite a newer
// sound, start playback, or become the sound offered for download.
function audio() {
  return state.audioCtx ??= new (window.AudioContext || window.webkitAudioContext)();
}
function volumeFraction() { return el('vol-slider').valueAsNumber / 100; }
el('vol-slider').oninput = e => {
  paintRange(e.target, `${e.target.value}%`);
  if (state.gainNode) state.gainNode.gain.value = volumeFraction();
};
function activeClip() { return state.side === 'original' ? state.original : state.render; }
function setSide(side) {
  state.side = side;
  el('ab-bar').hidden = !state.original;
  pressed(el('btn-ab-original'), side === 'original');
  pressed(el('btn-ab-reversed'), side === 'generated');
}
function position() {
  if (!state.playing) return 0;
  const elapsed = state.audioCtx.currentTime - state.started;
  return state.loop ? elapsed % activeClip().buffer.duration : elapsed;
}
function playSide(side) {
  const offset = position();
  setSide(side);
  playFrom(offset < activeClip().buffer.duration - .02 ? offset : 0);
}
el('btn-ab-original').onclick = () => playSide('original');
el('btn-ab-reversed').onclick = () => playSide('generated');

function stopAudio() {
  if (state.sourceNode) {
    state.sourceNode.onended = null;
    state.sourceNode.stop();
    state.sourceNode.disconnect();
    state.sourceNode = null;
  }
  state.playing = false;
  cancelAnimationFrame(state.frame);
  el('btn-play').querySelector('use').setAttribute('href', '#play');
  el('btn-play').setAttribute('aria-label', 'Play');
  drawWaveform();
}
function playFrom(offset = 0) {
  const clip = activeClip();
  if (!clip) return;
  stopAudio();
  const ctx = audio();
  if (ctx.state === 'suspended') ctx.resume();
  const src = state.sourceNode = ctx.createBufferSource();
  const gain = state.gainNode = ctx.createGain();
  const analyser = state.analyser = ctx.createAnalyser();
  gain.gain.value = volumeFraction();
  src.buffer = clip.buffer;
  src.loop = state.loop;
  src.connect(analyser).connect(gain).connect(ctx.destination);
  src.onended = () => { if (state.sourceNode === src) stopAudio(); };
  state.started = ctx.currentTime - offset;
  state.playing = true;
  src.start(0, offset);
  el('btn-play').querySelector('use').setAttribute('href', '#stop');
  el('btn-play').setAttribute('aria-label', 'Stop');
  animate();
}
function animate() {
  if (!state.playing) return;
  drawWaveform();
  if (advanced() && !el('details').hidden) drawFFT();
  state.frame = requestAnimationFrame(animate);
}
function judgeCurrent() {
  const { code, result, buffer } = state.render;
  showJudge({ code }, result.analysis, buffer);
  state.judged = state.render;
}

// The proof encoder costs more than most UI sounds. Only run it on demand.
function showProof() {
  if (!advanced() || el('proof').hidden || !state.render) return;
  const { code, result } = state.render;
  result.png_base64 ??= state.sona.render({ code, title: state.name }).png_base64;
  el('proof-img').src = 'data:image/png;base64,' + result.png_base64;
}
async function renderAndPlay(play) {
  if (!state.sona || !state.name) return false;
  clearTimeout(previewTimer);
  const job = ++state.job;
  stopAudio();
  status();
  try {
    if (play) audio().resume();
    const { code, result } = renderPatch(state.sona, editor.value, state.name, tweaks());
    if (code !== editor.value) {
      editor.value = code;
      updateGutter();
      noteEdit();
    }
    const buffer = await audio().decodeAudioData(bytes(result.wav_base64).buffer);
    if (job !== state.job) return false;
    state.render = { code, buffer, result, peaks: result.peaks_l.map((v, i) => Math.max(v, result.peaks_r[i])) };
    setSide('generated');
    renderParams(result.params || []);
    updateTelemetry(result);
    drawWaveform();
    if (play) playFrom();
    if (advanced()) {
      judgeCurrent();
      showProof();
    }
    return true;
  } catch (error) {
    if (state.job === job) {
      status(error.message, true);
      el('qa-badge').hidden = true;
    }
    return false;
  }
}
function replay() {
  if (editor.value !== state.render?.code) renderAndPlay(true);
  else playFrom();
}
el('btn-play').onclick = () => state.playing ? stopAudio() : replay();
el('waveform').onclick = replay;
el('btn-render').onclick = () => renderAndPlay(true);
el('btn-loop').onclick = () => {
  state.loop = !state.loop;
  pressed(el('btn-loop'), state.loop);
  if (state.playing) state.sourceNode.loop = state.loop;
};
document.addEventListener('keydown', e => {
  if (e.key === 'Escape') { el('demos').open = false; stopAudio(); }
  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
    e.preventDefault();
    renderAndPlay(true);
  } else if (e.code === 'Space' && !e.target.closest('input:not([type=range]), textarea, select, button, a, summary')) {
    e.preventDefault();
    if (!e.repeat) replay();
  }
});

function drawWaveform() {
  const clip = activeClip();
  if (!clip) return;
  const canvas = el('wave-canvas');
  const w = canvas.clientWidth, h = canvas.clientHeight;
  if (!w || !h) return;
  const dpr = window.devicePixelRatio || 1;
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
  }
  const ctx = canvas.getContext('2d');
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  const elapsed = position(), duration = clip.buffer.duration;
  el('time-readout').textContent = `${elapsed.toFixed(2)}s / ${duration.toFixed(2)}s`;
  const bars = Math.min(clip.peaks.length, Math.floor(w / 4));
  for (let i = 0; i < bars; i++) {
    let peak = 0;
    for (let j = Math.floor(i * clip.peaks.length / bars); j < (i + 1) * clip.peaks.length / bars; j++) {
      peak = Math.max(peak, clip.peaks[j]);
    }
    const height = Math.max(2, Math.sqrt(peak) * h * .96);
    ctx.fillStyle = i / bars < elapsed / duration ? '#effff9' : '#60eaca';
    ctx.fillRect(Math.round(i * w / bars), (h - height) / 2, 2.4, height);
  }
}
new ResizeObserver(drawWaveform).observe(el('wave-canvas'));

function drawFFT() {
  const canvas = el('fft-canvas');
  const ctx = canvas.getContext('2d');
  const data = new Uint8Array(state.analyser.frequencyBinCount);
  state.analyser.getByteFrequencyData(data);
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  ctx.fillStyle = '#63f2cb';
  for (let i = 0; i < 88; i++) {
    const bin = Math.floor((i / 88) ** 2 * data.length);
    ctx.fillRect(i * 5, canvas.height, 3, -data[bin] / 255 * canvas.height);
  }
}
function updateTelemetry(result) {
  const a = result.analysis;
  const badge = el('qa-badge');
  badge.hidden = false;
  badge.classList.toggle('pass', a.verdict === 'pass');
  badge.querySelector('span').textContent = a.verdict.toUpperCase();
  badge.title = `Generated sound · ${a.clipping_samples} clipped samples`;
  el('render-stats').textContent = `${result.render_ms.toFixed(1)} ms · ${Math.round(result.wav_bytes / 1024)} KB WAV`;
  const metrics = {
    Integrated: `${a.integrated_lufs.toFixed(1)} LUFS`, Peak: `${a.peak_dbfs.toFixed(1)} dBFS`,
    Centroid: `${Math.round(a.spectral_centroid_hz)} Hz`, Crest: `${a.crest_factor_db.toFixed(1)} dB`,
    Stereo: a.stereo_correlation.toFixed(2), Clipped: a.clipping_samples,
  };
  el('metrics').replaceChildren(...Object.entries(metrics).map(([label, value]) => {
    const row = document.createElement('div'), span = document.createElement('span');
    span.textContent = value;
    row.append(label, span);
    return row;
  }));
  const b = a.bands_db;
  const bands = { SUB:b.sub_20_60hz, BASS:b.bass_60_250hz, LM:b.low_mid_250_500hz, MID:b.mid_500_2khz, HM:b.high_mid_2k_6khz, AIR:b.air_6k_20khz };
  el('band-meters').replaceChildren(...Object.entries(bands).map(([name, db]) => {
    const band = document.createElement('div'), meter = document.createElement('i');
    band.className = 'band';
    meter.style.height = `${Math.max(3, Math.min(65, db + 80))}%`;
    band.append(db <= -100 ? '−∞' : db.toFixed(0), meter, name);
    return band;
  }));
  el('qa-notes').textContent = a.notes.join(' · ');
}

// WAV → code, with the source retained only in this tab for A/B.
async function reverseWav(file) {
  if (!state.sona || !file) return;
  if (!/\.wav$/i.test(file.name) && !/audio\/(x-)?wav/.test(file.type)) return status('Choose a WAV file.', true);
  toggleAdvanced(true);
  stopAudio();
  const job = ++state.job;
  status(`Turning ${file.name} into editable code…`);
  try {
    const data = new Uint8Array(await file.arrayBuffer());
    const buffer = await audio().decodeAudioData(data.slice().buffer).catch(() => null);
    if (job !== state.job) return;
    const result = state.sona.reverse(data, el('reverse-mode').value);
    if (result.error) throw Error(result.error);
    if (location.hash) history.replaceState(null, '', location.pathname + location.search);
    loadPatch({ name: file.name.replace(/\.wav$/i, '') + '-reversed', code: result.code, baseline: null });
    if (buffer) {
      const peaks = new Float32Array(300);
      for (let ch = 0; ch < buffer.numberOfChannels; ch++) {
        const samples = buffer.getChannelData(ch);
        for (let i = 0; i < samples.length; i++) {
          const bin = Math.floor(i * peaks.length / samples.length);
          peaks[bin] = Math.max(peaks[bin], Math.abs(samples[i]));
        }
      }
      state.original = { buffer, peaks };
    }
    if (!await renderAndPlay(true)) return;
    if (result.diff_png_base64) {
      state.render.result.png_base64 = result.diff_png_base64;
      showProof();
    }
    if (!buffer) status('Generated code loaded. This browser cannot play the original WAV for comparison.');
    else el('ab-bar').scrollIntoView({ block: 'nearest' });
  } catch (error) { status(`WAV import failed: ${error.message}`, true); }
}
el('open-wav').onclick = el('btn-reverse').onclick = () => el('wav-file-input').click();
el('wav-file-input').onchange = e => {
  reverseWav(e.target.files[0]);
  e.target.value = '';
};
window.addEventListener('dragover', e => {
  e.preventDefault();
  if (e.dataTransfer.types.includes('Files')) document.body.classList.add('dragging');
});
window.addEventListener('dragleave', e => { if (!e.relatedTarget) document.body.classList.remove('dragging'); });
window.addEventListener('drop', e => {
  e.preventDefault();
  document.body.classList.remove('dragging');
  reverseWav(e.dataTransfer.files[0]);
});
window.addEventListener('paste', e => {
  if (e.clipboardData.files.length) {
    e.preventDefault();
    reverseWav(e.clipboardData.files[0]);
  }
});

// Export the generated patch even when auditioning the original WAV.
function downloadBlob(blob, name) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url; a.download = name; a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
async function download(png) {
  if (editor.value !== state.render?.code && !await renderAndPlay(false)) return;
  const data = png ? state.render.result.png_base64 : state.render.result.wav_base64;
  downloadBlob(new Blob([bytes(data)], { type: png ? 'image/png' : 'audio/wav' }), state.name + (png ? '-proof.png' : '.wav'));
}
el('btn-dl-wav').onclick = () => download(false);
el('btn-dl-png').onclick = () => download(true);

function share() {
  const hash = encodePatch({ c: editor.value, n: state.name, s: Number(el('seed-input').value), r: Number(el('sample-rate').value), v: {} });
  history.replaceState(null, '', hash);
  saveDraft();
  return location.href;
}
function copyButton(id, text) {
  const button = el(id), label = button.querySelector('span');
  const original = label.textContent;
  let timer;
  button.onclick = async () => {
    try {
      const content = text(editor.value);
      await navigator.clipboard.writeText(content);
      clearTimeout(timer);
      label.textContent = 'Copied!';
      button.classList.add('copied');
      timer = setTimeout(() => { label.textContent = original; button.classList.remove('copied'); }, 1400);
    } catch {
      status(id === 'btn-share' ? 'Copy the link from the address bar.' : 'Clipboard unavailable. Allow clipboard access on HTTPS or localhost.', true);
    }
  };
}
copyButton('btn-copy-sona', code => code);
copyButton('btn-copy-js', browserSnippet);
copyButton('btn-copy-agent', agentPrompt);
copyButton('btn-share', share);

function openSharedPatch(patch) {
  const name = typeof patch.n === 'string' && /^[\w-]{1,64}$/.test(patch.n) ? patch.n : 'shared-patch';
  loadPatch({ name, code: patch.c, seed: patch.s, rate: patch.r, vars: patch.v });
  return renderAndPlay(false);
}
window.addEventListener('hashchange', () => {
  const shared = state.sona && decodePatch(location.hash);
  if (shared) openSharedPatch(shared);
});

async function boot() {
  try {
    state.sona = await loadSona('./sona.wasm');
    state.presets = state.sona.presets();
    el('preset-select').replaceChildren(...state.presets.map(p => new Option(soundName(p.name), p.name)));
    const shared = decodePatch(location.hash);
    const brokenLink = !shared && location.hash.startsWith('#patch=');
    const wanted = new URLSearchParams(location.search).get('preset');
    if (resumeSession()) await renderAndPlay(false);
    else if (shared) await openSharedPatch(shared);
    else {
      await selectPreset(state.presets.find(p => p.name === wanted) || state.presets[0], false);
      if (brokenLink) status('This link is incomplete. A preset was loaded instead.', true);
    }
  } catch (error) { status('Could not load the sound engine: ' + error.message, true); }
}
boot();
