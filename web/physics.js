import { loadSona } from './sona-wasm.js';

const get = id => document.getElementById(id);
const clamp = (value, min, max) => Math.max(min, Math.min(max, value));
const room = () => Number(get('room').value);
const materials = new Map([
  ['Metal',   { hz: 340, decay: .32, damping: .85, color: '#60dfbe' }],
  ['Wood',    { hz: 170, decay: .16, damping: 1.45, color: '#f3b980' }],
  ['Glass',   { hz: 720, decay: .29, damping: .75, color: '#8fdcff' }],
  ['Ceramic', { hz: 420, decay: .23, damping: 1.15, color: '#d3afff' }],
  ['Stone',   { hz: 105, decay: .12, damping: 1.85, color: '#bac6d9' }],
]);

function source(name, { hz, decay }) {
  return `# ${name} / modal impact
duration 0.34s
seed 51
param force = 0.5 (0..1.5)
param damping = 1 (0.5..4)
param size = 1 (0.75..1.5)
param room = 0.08 (0..0.35)
modal(${hz} / size, "${name.toLowerCase()}", ${decay} / damping, force)
  |> reverb(0.35, 0.55, room)
  |> normalize(-14LUFS) |> limit(-1.2dB)
`;
}

const buttons = new Map();
let selected = 'Metal';
let sona, context, master;
const voices = new Set();

function installMaterial(name, material) {
  material.draft = material.code;
  const button = document.createElement('button');
  button.textContent = name;
  button.setAttribute('aria-pressed', 'false');
  button.onclick = () => selectMaterial(name);
  get('surfaces').append(button);
  buttons.set(name, button);
}

function selectMaterial(name) {
  const material = materials.get(name);
  try {
    sona?.compileImpact(material.code);
  } catch (error) {
    get('status').textContent = error.message;
    return;
  }
  selected = name;
  for (const [label, button] of buttons) button.setAttribute('aria-pressed', label === name);
  get('code').value = material.draft;
  get('material-name').textContent = name;
  if (sona) reportCodeState();
}

function reportCodeState() {
  const { code, draft } = materials.get(selected);
  get('status').textContent = draft === code ? 'Active on the impact surface.' : 'Draft edited. Apply code to activate.';
}

for (const [name, material] of materials) {
  material.code = source(name, material);
  installMaterial(name, material);
}
selectMaterial(selected);

get('code').oninput = () => {
  materials.get(selected).draft = get('code').value;
  if (sona) reportCodeState();
};
get('apply').onclick = () => {
  const material = materials.get(selected);
  try {
    sona.compileImpact(material.draft);
    material.code = material.draft;
    reportCodeState();
  } catch (error) {
    get('status').textContent = error.message;
  }
};

async function enableAudio() {
  if (!context) {
    context = new AudioContext({ latencyHint: 'interactive' });
    master = context.createGain();
    master.gain.value = 0.48;
    master.connect(context.destination);
    context.onstatechange = () => {
      get('audio').textContent = context.state === 'running' ? 'Mute sound' : 'Enable sound';
    };
  }
  await context.resume();
}

function play(force, damping, size, x) {
  if (!sona || context?.state !== 'running' || voices.size >= 8) return;
  const start = performance.now();
  try {
    const pcm = sona.triggerImpact(force, damping, size, room());
    const audio = context.createBuffer(2, pcm.left.length, pcm.sampleRate);
    audio.copyToChannel(pcm.left, 0);
    audio.copyToChannel(pcm.right, 1);
    const voice = context.createBufferSource();
    voice.buffer = audio;
    const level = context.createGain();
    level.gain.value = .20 * Math.pow(clamp(force / 1.25, 0, 1), .78);
    const pan = context.createStereoPanner();
    pan.pan.value = clamp((x / width - .5) * 1.5, -.75, .75);
    voice.connect(level).connect(pan).connect(master);
    voices.add(voice);
    voice.onended = () => {
      voices.delete(voice);
      voice.disconnect();
      level.disconnect();
      pan.disconnect();
    };
    voice.start();
    get('latency').textContent = `${(performance.now() - start).toFixed(2)} ms`;
  } catch (error) {
    get('status').textContent = error.message;
  }
}

get('audio').onclick = async () => {
  try {
    if (context?.state === 'running') {
      await context.suspend();
      for (const voice of voices) voice.stop();
      get('latency').textContent = '—';
    } else {
      await enableAudio();
    }
  } catch (error) {
    get('status').textContent = error.message;
  }
};
get('preview').onclick = async () => {
  try {
    await enableAudio();
    play(.8, materials.get(selected).damping, 1, width / 2);
  } catch (error) {
    get('status').textContent = error.message;
  }
};
get('room').oninput = () => { get('room-value').value = room().toFixed(2); };

const takes = {};
let fitting = false;
function updateFit() {
  get('fit').disabled = !sona || fitting || !takes.soft || !takes.hard;
}
for (const kind of ['soft', 'hard']) {
  const input = get(kind);
  const label = input.parentElement;
  function accept(file) {
    if (!file) return;
    if (file.size > 4 * 1024 * 1024 || !/\.wav$/i.test(file.name)) {
      get('fit-status').textContent = 'Choose a WAV file up to 4 MiB.';
      return;
    }
    takes[kind] = file;
    label.querySelector('span').textContent = file.name;
    get('fit-status').textContent = '';
    updateFit();
  }
  input.onchange = () => { accept(input.files[0]); input.value = ''; };
  label.ondragover = event => { event.preventDefault(); label.dataset.over = ''; };
  label.ondragleave = () => { delete label.dataset.over; };
  label.ondrop = event => {
    event.preventDefault();
    delete label.dataset.over;
    accept(event.dataTransfer.files[0]);
  };
}

get('fit').onclick = () => {
  fitting = true;
  updateFit();
  get('fit-status').textContent = 'Fitting resonances and strike response…';
  let worker;
  function finish(error) {
    worker?.terminate();
    fitting = false;
    updateFit();
    get('fit-status').textContent = error || 'Custom material active.';
  }
  try {
    worker = new Worker('./physics-fit.js', { type: 'module' });
    worker.onmessage = ({ data }) => {
      try {
        if (data.error) throw new Error(data.error);
        sona.compileImpact(data.code);
        const material = { damping: 1, color: '#ff92ae', code: data.code, draft: data.code };
        if (!materials.has('Custom')) installMaterial('Custom', material);
        materials.set('Custom', material);
        selectMaterial('Custom');
        finish();
      } catch (error) {
        finish(error.message);
      }
    };
    worker.onerror = () => finish('The fit worker could not load.');
    worker.postMessage(takes);
  } catch (error) {
    finish(error.message);
  }
};

const canvas = document.querySelector('canvas');
const ctx = canvas.getContext('2d');
const { width, height } = canvas;
const floor = 419;
const bodies = [];
const rings = [];
let drag, paused = false;

function addBody(shape, x, y, radius) {
  if (bodies.length >= 12) {
    bodies.splice(bodies.findIndex(body => body !== drag?.body), 1);
  }
  bodies.push({ shape, x, y, radius, vx: 0, vy: 0, trail: [] });
}

function reset() {
  if (drag && canvas.hasPointerCapture(drag.id)) canvas.releasePointerCapture(drag.id);
  drag = null;
  bodies.length = 0;
  rings.length = 0;
  for (const id of ['velocity', 'force', 'body-values', 'latency']) get(id).textContent = '—';
  addBody('ball', 244, 128, 31);
  addBody('block', 405, 230, 24);
  addBody('ball', 590, 302, 16);
}

for (const shape of ['ball', 'block']) {
  get(shape).onclick = () => {
    addBody(shape, 100 + Math.random() * (width - 200), 65, 16 + Math.random() * 19);
  };
}
get('reset').onclick = reset;
get('motion').onclick = () => {
  paused = !paused;
  get('motion').textContent = paused ? 'Resume' : 'Pause';
  get('motion').setAttribute('aria-pressed', paused);
};

function point(event) {
  const rect = canvas.getBoundingClientRect();
  return { x: (event.clientX - rect.left) * width / rect.width, y: (event.clientY - rect.top) * height / rect.height };
}

canvas.onpointerdown = event => {
  if (event.button !== 0 || drag) return;
  const { x, y } = point(event);
  const body = bodies.findLast(body => body.shape === 'ball'
    ? Math.hypot(body.x - x, body.y - y) <= body.radius + 4
    : Math.max(Math.abs(body.x - x), Math.abs(body.y - y)) <= body.radius + 4);
  if (!body) return;
  drag = { body, id: event.pointerId, offsetX: body.x - x, offsetY: body.y - y, time: event.timeStamp };
  body.vx = 0;
  body.vy = 0;
  canvas.setPointerCapture(event.pointerId);
};

function moveDrag(event) {
  const { body, offsetX, offsetY, time } = drag;
  const { x, y } = point(event);
  const nextX = clamp(x + offsetX, body.radius, width - body.radius);
  const nextY = clamp(y + offsetY, body.radius, floor - body.radius);
  const dt = clamp((event.timeStamp - time) / 1000, .008, .1);
  body.vx = clamp((nextX - body.x) / dt * .65 + body.vx * .35, -1600, 1600);
  body.vy = clamp((nextY - body.y) / dt * .65 + body.vy * .35, -1600, 1600);
  body.x = nextX;
  body.y = nextY;
  drag.time = event.timeStamp;
}

canvas.onpointermove = event => { if (drag?.id === event.pointerId) moveDrag(event); };
function endDrag(event) {
  if (drag?.id !== event.pointerId) return;
  if (event.type !== 'pointerup' || event.timeStamp - drag.time > 90) {
    drag.body.vx = 0;
    drag.body.vy = 0;
  }
  drag = null;
}
canvas.onpointerup = canvas.onpointercancel = canvas.onlostpointercapture = endDrag;

function impact(body, velocity) {
  const material = materials.get(selected);
  const force = clamp(velocity / 850, .05, 1.5);
  const size = clamp(body.radius / 24, .75, 1.5);
  rings.push({ x: body.x, age: 0, force, color: material.color });
  if (rings.length > 24) rings.shift();
  get('velocity').textContent = `${Math.round(velocity)} px/s`;
  get('force').textContent = force.toFixed(2);
  get('body-values').textContent = `${size.toFixed(2)} / ${material.damping.toFixed(2)}`;
  get('latency').textContent = '—';
  play(force, material.damping, size, body.x);
}

function step(dt) {
  for (const body of bodies) {
    if (body === drag?.body) continue;
    const { radius } = body;
    const resting = body.y === floor - radius && body.vy === 0;
    if (!resting) body.vy += 1230 * dt;
    body.x += body.vx * dt;
    body.y += body.vy * dt;
    if (body.x < radius || body.x > width - radius) {
      body.x = clamp(body.x, radius, width - radius);
      body.vx *= -.58;
    }
    if (body.y < radius) {
      body.y = radius;
      body.vy = Math.abs(body.vy) * .45;
    }
    if (body.y >= floor - radius && body.vy >= 0) {
      const speed = body.vy;
      body.y = floor - radius;
      body.vy = speed > 56 ? -speed * (body.shape === 'ball' ? .64 : .43) : 0;
      body.vx *= resting ? Math.exp(-5 * dt) : .76;
      if (speed > 56) impact(body, speed);
    }
  }
  for (let i = rings.length - 1; i >= 0; i--) {
    rings[i].age += dt;
    if (rings[i].age > .42) rings.splice(i, 1);
  }
}

function draw() {
  const { color } = materials.get(selected);
  ctx.clearRect(0, 0, width, height);
  ctx.fillStyle = '#243248';
  for (let y = 28; y < floor; y += 25) {
    for (let x = 25; x < width; x += 25) ctx.fillRect(x, y, 1.5, 1.5);
  }

  const gradient = ctx.createLinearGradient(0, floor, 0, height);
  gradient.addColorStop(0, color + '36');
  gradient.addColorStop(1, '#0d1420');
  ctx.fillStyle = gradient;
  ctx.fillRect(0, floor, width, height - floor);
  ctx.fillStyle = color;
  ctx.fillRect(0, floor, width, 2);
  ctx.font = '700 14px monospace';
  ctx.fillText(selected.toUpperCase() + ' SURFACE', 24, 462);

  for (const ring of rings) {
    const progress = ring.age / .42;
    ctx.globalAlpha = (1 - progress) * .9;
    ctx.strokeStyle = ring.color;
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.ellipse(ring.x, floor, 8 + progress * (55 + 55 * ring.force), 3 + progress * 25, 0, 0, Math.PI * 2);
    ctx.stroke();
  }
  ctx.globalAlpha = 1;
  for (const body of bodies) {
    const { x, y, radius, shape, trail } = body;
    if (!paused || body === drag?.body) {
      trail.push([x, y]);
      if (trail.length > 9) trail.shift();
    }
    const tint = shape === 'ball' ? '#7eecda' : '#bba3ff';
    ctx.fillStyle = tint;
    trail.forEach(([tx, ty], i) => {
      ctx.globalAlpha = i / 100;
      ctx.beginPath();
      ctx.arc(tx, ty, radius * .66, 0, Math.PI * 2);
      ctx.fill();
    });
    ctx.globalAlpha = 1;
    const fill = ctx.createLinearGradient(x - radius, y - radius, x + radius, y + radius);
    fill.addColorStop(0, tint);
    fill.addColorStop(.42, shape === 'ball' ? '#327775' : '#635296');
    fill.addColorStop(1, '#172236');
    ctx.fillStyle = fill;
    ctx.strokeStyle = tint;
    ctx.lineWidth = body === drag?.body ? 3 : 1.4;
    ctx.beginPath();
    if (shape === 'ball') ctx.arc(x, y, radius, 0, Math.PI * 2);
    else ctx.roundRect(x - radius, y - radius, radius * 2, radius * 2, 5);
    ctx.fill();
    ctx.stroke();
  }
}

reset();
let last, accumulator = 0;
const timestep = 1 / 120;
function frame(now) {
  accumulator += paused ? 0 : Math.min((now - (last ?? now)) / 1000, .05);
  last = now;
  while (accumulator >= timestep) {
    step(timestep);
    accumulator -= timestep;
  }
  draw();
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);

try {
  const engine = await loadSona();
  engine.compileImpact(materials.get(selected).code);
  sona = engine;
  for (const id of ['audio', 'apply', 'preview']) get(id).disabled = false;
  reportCodeState();
  updateFit();
} catch (error) {
  get('status').textContent = `Could not load sona.wasm: ${error.message}`;
}
