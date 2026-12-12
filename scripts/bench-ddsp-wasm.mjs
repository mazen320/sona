import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const chrome = process.argv[2];
if (!chrome) throw new Error('Pass the path to the Chrome or Chromium executable.');
const root = fileURLToPath(new URL('..', import.meta.url));
const fixtures = JSON.parse(execFileSync('cargo', ['run', '--example', 'ddsp_bench', '--release', '--locked'], {
  cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024,
}));
const wasm = readFileSync(join(root, 'web', 'sona.wasm'));

function bench(wasm, fixtures) {
  const decode = (b64) => Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  const instance = new WebAssembly.Instance(new WebAssembly.Module(decode(wasm)));
  const { memory, sona_alloc, sona_free, sona_reverse_mode } = instance.exports;
  const decoder = new TextDecoder();
  const rows = [];
  for (const { name, wav, results } of fixtures) {
    const bytes = decode(wav);
    const ptr = sona_alloc(bytes.length);
    if (!ptr) throw new Error('Failed to allocate input.');
    new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
    try {
      for (const [index, method] of ['Direct', 'Distill'].entries()) {
        const times = [];
        const { code, ...scores } = results[index];
        for (let run = 0; run < 6; run++) {
          const before = performance.now();
          const packed = sona_reverse_mode(ptr, bytes.length, 2 + index);
          times.push(performance.now() - before);
          const resultPtr = Number(packed >> 32n);
          const length = Number(packed & 0xffffffffn);
          const result = JSON.parse(decoder.decode(new Uint8Array(memory.buffer, resultPtr, length)));
          sona_free(resultPtr, length);
          if (!result.ok) throw new Error(name + ': ' + result.error);
          if (result.code !== code) throw new Error(name + ': native/WASM patch mismatch for ' + method);
        }
        const [first, ...warm] = times;
        warm.sort((a, b) => a - b);
        rows.push({ name, method, ...scores, first, median: warm[2], max: Math.max(...times) });
      }
    } finally {
      sona_free(ptr, bytes.length);
    }
  }
  return rows;
}

const tempRoot = realpathSync(tmpdir());
const directory = mkdtempSync(join(tempRoot, 'sona-ddsp-'));
const file = join(directory, 'index.html');
try {
  // Inline fixtures so Chrome can run from file:// without a server.
  writeFileSync(file, '<!doctype html><pre id="result">pending</pre><script>\n' +
    'try { result.textContent = JSON.stringify((' + bench.toString() + ')(' + JSON.stringify(wasm.toString('base64')) + ',' +
    JSON.stringify(fixtures) + ')); } catch (error) { ' +
    'result.textContent = JSON.stringify({error: String(error)}); }</script>');
  const page = execFileSync(chrome, [
    '--headless', '--disable-background-networking', '--no-first-run', '--no-default-browser-check',
    '--user-data-dir=' + join(directory, 'profile'),
    '--dump-dom', pathToFileURL(file).href,
  ], { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, timeout: 90_000, windowsHide: true });
  const match = page.match(/<pre id="result">([^<]+)<\/pre>/);
  if (!match || match[1] === 'pending') throw new Error('Chrome did not complete the benchmark.');
  const rows = JSON.parse(match[1]);
  if (rows.error) throw new Error(rows.error);
  console.log(JSON.stringify({ wasm_bytes: wasm.length, rows }, null, 2));
} finally {
  if (dirname(realpathSync(directory)) === tempRoot) {
    rmSync(directory, { recursive: true, force: true, maxRetries: 3, retryDelay: 150 });
  }
}
