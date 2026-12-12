import { loadSona } from './sona-wasm.js';

let engine;
self.onmessage = async ({ data: { soft, hard } }) => {
  try {
    engine ??= await loadSona();
    const takes = await Promise.all([soft.arrayBuffer(), hard.arrayBuffer()]);
    self.postMessage({ code: engine.fitImpact(...takes.map(take => new Uint8Array(take))).code });
  } catch (error) {
    self.postMessage({ error: error.message });
  }
};
