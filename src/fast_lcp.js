// Prints a page's Largest Contentful Paint in ms, using an already running Chrome.
// Usage: node -e "<this file>" PORT URL
const [port, url] = process.argv.slice(1);
const fail = (e) => { console.error(e.message ?? e); process.exit(1); };
process.on("unhandledRejection", fail);
setTimeout(() => fail("page did not load within 60s"), 60000);

(async () => {
  const base = `http://127.0.0.1:${port}/json`;
  const tab = await (await fetch(`${base}/new?about:blank`, { method: "PUT" })).json();
  const ws = new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });

  const pending = new Map();
  let loaded;
  const load = new Promise((ok) => (loaded = ok));
  ws.onmessage = ({ data }) => {
    const { id, method, result, error } = JSON.parse(data);
    if (method === "Page.loadEventFired") loaded();
    if (id) error ? pending.get(id).no(error) : pending.get(id).ok(result);
  };
  const send = (method, params = {}) => new Promise((ok, no) => {
    pending.set(pending.size + 1, { ok, no });
    ws.send(JSON.stringify({ id: pending.size, method, params }));
  });

  // Same starting point every time: no cache, cookies or storage, Lighthouse's desktop size.
  await send("Network.enable");
  await send("Network.setCacheDisabled", { cacheDisabled: true });
  await send("Storage.clearDataForOrigin", { origin: new URL(url).origin, storageTypes: "all" });
  await send("Emulation.setDeviceMetricsOverride", { width: 1350, height: 940, deviceScaleFactor: 1, mobile: false });
  await send("Page.enable");
  const { errorText } = await send("Page.navigate", { url });
  if (errorText) throw new Error(errorText);
  await load;

  const { result } = await send("Runtime.evaluate", {
    awaitPromise: true,
    returnByValue: true,
    expression: `new Promise((ok) => {
      new PerformanceObserver((l) => ok(l.getEntries().at(-1).startTime))
        .observe({ type: "largest-contentful-paint", buffered: true });
      setTimeout(() => ok(null), 2000);
    })`,
  });
  await fetch(`${base}/close/${tab.id}`);
  if (typeof result.value !== "number") throw new Error("Chrome reported no LCP");
  console.log(result.value);
  process.exit(0);
})();
