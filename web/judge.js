// One panel for the in-browser engine and the embedded native Studio.
export function mountJudge({ request, state, editor, insertSnippet, stopAudio, volumeFraction, downloadBlob }) {
  const root = document.getElementById('judge');
  root.innerHTML = `
    <style>
      #judge { display:grid; gap:9px; font:11px/1.45 var(--mono); color:var(--muted); }
      #judge .row { display:flex; gap:6px; align-items:center; flex-wrap:wrap; }
      #judge strong { color:var(--text); letter-spacing:.08em; margin-right:auto; }
      #judge button, #judge select { padding:5px 8px; font:inherit; border-radius:5px; }
      #judge button:disabled { opacity:.5; pointer-events:none; }
      #judge .score { flex:1; min-width:72px; text-transform:uppercase; }
      #judge b { display:block; font-size:20px; color:var(--mint); }
      #judge .hint { color:var(--amber); text-align:left; overflow-wrap:anywhere; }
      #judge .blind { border-top:1px solid var(--border); padding-top:9px; }
    </style>
    <div class="row"><strong>JUDGE</strong>
      <select aria-label="Sound role">${['auto','ui-click','kick','snare','sfx-impact','pad','voice','music'].map(r => `<option>${r}</option>`).join('')}</select>
      <button id="judge-run" disabled>Analyze</button>
    </div>
    <div class="row" aria-live="polite">
      <span class="score">Perceptual<b id="j-quality">—</b></span>
      <span class="score"><span id="j-role">Role</span> fit<b id="j-fit">—</b></span>
      <span class="score">Taste<b id="j-taste">—</b></span>
    </div>
    <div id="j-hints" class="row" role="status">Render a patch to analyze it.</div>
    <div class="row blind"><strong>BLIND A/B</strong><button id="j-pin" disabled>Pin render</button>
      <button id="j-export" disabled>Export taste</button></div>
    <div id="j-choices" class="row"></div>
    <div id="j-note" role="status">Pin a render, then render another to compare.</div>`;
  const get = id => root.querySelector('#' + id);
  const role = root.querySelector('select');
  const run = get('judge-run'), pin = get('j-pin'), choices = get('j-choices');
  const hints = get('j-hints'), note = get('j-note');
  const key = 'sona.taste.v1';
  let current, pinned, timer, generation = 0;
  function readTaste() {
    const profile = JSON.parse(localStorage.getItem(key) || '{"version":1,"pairs":[]}');
    if (profile?.version !== 1 || !Array.isArray(profile.pairs)) throw Error('Invalid local taste profile');
    return profile;
  }
  function exportButton(profile) {
    get('j-export').disabled = !profile.pairs.length;
    get('j-export').textContent = `Export taste (${profile.pairs.length})`;
    get('j-export').onclick = () => downloadBlob(new Blob([JSON.stringify(profile)], {type:'application/json'}), 'taste.json');
  }
  function button(parent, label, action) {
    const b = document.createElement('button');
    b.textContent = label;
    b.onclick = action;
    parent.append(b);
    return b;
  }
  function compare(left, right) {
    if (JSON.stringify(left.features) === JSON.stringify(right.features)) {
      note.textContent = 'These renders have identical features. Try a different sound.';
      return;
    }
    const [a, b] = Math.random() < 0.5 ? [left, right] : [right, left];
    const level = Math.min(a.lufs, b.lufs, -16); // attenuate only; never boost a peak
    const heard = new Set();
    note.textContent = 'Shuffled · level matched. Listen to both, then pick one.';
    const play = async (side, clip) => {
      const ctx = state.audioCtx;
      await ctx.resume();
      if (current !== right || pinned !== left) return;
      stopAudio();
      const src = ctx.createBufferSource(), trim = ctx.createGain(), gain = ctx.createGain();
      src.buffer = clip.buffer;
      trim.gain.value = 10 ** ((level - clip.lufs) / 20);
      gain.gain.value = volumeFraction();
      src.connect(trim).connect(gain).connect(ctx.destination);
      state.sourceNode = src;
      state.gainNode = gain;
      src.onended = () => { if (state.sourceNode === src) stopAudio(); };
      src.start();
      heard.add(side);
      pickA.disabled = pickB.disabled = heard.size !== 2;
    };
    const choose = async pick => {
      pickA.disabled = pickB.disabled = true;
      try {
        const taste = readTaste();
        taste.pairs.push({ a:a.features, b:b.features, pick });
        const prediction = await request({ taste, features:right.features });
        if (current !== right || pinned !== left) return;
        localStorage.setItem(key, JSON.stringify(taste));
        exportButton(taste);
        get('j-taste').textContent = Math.round(prediction.taste_score);
        choices.replaceChildren();
        pinned = null;
        pin.textContent = 'Pin render';
        note.textContent = `Pick saved locally · ${taste.pairs.length} total. Taste scores the current render.`;
      } catch (err) {
        note.textContent = `Could not save pick: ${err.message}`;
        pickA.disabled = pickB.disabled = false;
      }
    };
    button(choices, '▶ A', () => play('a', a));
    button(choices, '▶ B', () => play('b', b));
    const pickA = button(choices, 'Pick A', () => choose('a'));
    const pickB = button(choices, 'Pick B', () => choose('b'));
    pickA.disabled = pickB.disabled = true;
  }
  pin.onclick = () => {
    pinned = pinned ? null : current;
    choices.replaceChildren();
    pin.disabled = !pinned && (!current.features || current.silent);
    pin.textContent = pinned ? 'Unpin' : 'Pin render';
    note.textContent = pinned ? 'Pinned. Change a macro or preset and render again.' : 'Pin a render, then render another to compare.';
  };
  async function analyze() {
    clearTimeout(timer);
    if (!current) return;
    const job = ++generation;
    run.disabled = true;
    choices.replaceChildren();
    hints.textContent = 'Checking render and 2× spectrum…';
    try {
      let taste;
      try {
        const profile = readTaste();
        exportButton(profile);
        if (profile.pairs.length) taste = profile;
      } catch (err) { note.textContent = `Local taste unavailable: ${err.message}`; }
      const report = await request({ ...current.body, role:role.value, taste });
      if (job !== generation) return;
      current.features = report.features;
      get('j-quality').textContent = Math.round(report.psychoacoustic_score);
      get('j-role').textContent = report.role;
      get('j-fit').textContent = Math.round(report.role_fit_score);
      get('j-taste').textContent = report.taste_score == null ? '—' : Math.round(report.taste_score);
      hints.textContent = report.defects.length ? 'Insert fix:' : 'No flags. Listen for creative fit.';
      hints.title = `${report.metrics.aliasing_check}. ${report.note}`;
      for (const defect of report.defects) {
        const b = button(hints, `${Math.round(defect.t_start_ms)} ms · ${defect.kind} +`, () => {
          if (editor.value !== current.body.code) {
            hints.textContent = 'Code changed. Render again before applying a hint.';
            return;
          }
          insertSnippet('|> ' + defect.fix, defect.kind);
          hints.textContent = 'Hint inserted. Render to recheck.';
        });
        b.className = 'hint';
        b.title = `${defect.detail} → |> ${defect.fix}`;
      }
      choices.replaceChildren();
      pin.disabled = current.silent && !pinned;
      if (current.silent) note.textContent = 'Render a non-silent patch to compare.';
      else if (pinned && pinned.buffer !== current.buffer) compare(pinned, current);
    } catch (err) {
      if (job === generation) hints.textContent = `Judge: ${err.message}`;
    } finally {
      if (job === generation) run.disabled = false;
    }
  }
  run.onclick = role.onchange = analyze;
  return (body, analysis, buffer) => {
    ++generation;
    clearTimeout(timer);
    current = { body, buffer, lufs:analysis.integrated_lufs, silent:analysis.silent || !Number.isFinite(analysis.integrated_lufs) };
    run.disabled = false;
    pin.disabled = !pinned;
    choices.replaceChildren();
    if (pinned) note.textContent = 'Pinned. Analyze this render to compare.';
    for (const id of ['j-quality','j-fit','j-taste']) get(id).textContent = '—';
    get('j-role').textContent = 'Role';
    // Avoid re-rendering long music at double rate on every macro change.
    hints.textContent = 'Analyze the last render for listening cues.';
    if (analysis.duration_sec <= 6) timer = setTimeout(analyze, 180);
  };
}
