// Runs Requara's engine (Go compiled to WebAssembly) off the main thread for
// the personal workspace: OpenAPI import, design edits, lint, change
// detection, docs, mock responses and sending requests with scripts.
importScripts("wasm_exec.js");

const ready = new Promise((resolve, reject) => {
  self.addEventListener("requara-core-ready", () => resolve(), { once: true });
  const go = new Go();
  WebAssembly.instantiateStreaming(fetch("requara-core.wasm"), go.importObject)
    .then(({ instance }) => go.run(instance))
    .catch(reject);
});
// Tell the page when the engine is up, so a send that waits for it can say so (#491).
ready.then(() => self.postMessage({ started: true }), () => {});

self.onmessage = async (e) => {
  const { id, op, input } = e.data;
  try {
    await ready.catch((err) => {
      const why = err?.message || String(err);
      throw { status: 503, message: `Requara's engine couldn't load in this browser (${why}). Check your connection, then send again.` };
    });
    const out = await self.requaraCore.call(op, JSON.stringify(input));
    self.postMessage({ id, ok: JSON.parse(out) });
  } catch (err) {
    self.postMessage({ id, err: { status: err?.status ?? 500, message: err?.message ?? String(err) } });
  }
};
