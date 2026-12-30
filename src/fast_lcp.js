// Loads a page in an already running Chrome and prints a JSON array: Largest Contentful Paint
// in ms, then the DevTools network summary: requests, bytes transferred, bytes of resources,
// finish ms, DOMContentLoaded ms, load ms.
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
  const seen = new Set(), inFlight = new Set();
  let requests = 0, transferred = 0, resources = 0;
  let start, finish, domReady, loadTime, lastActivity;
  const done = (p) => {
    inFlight.delete(p.requestId);
    finish = Math.max(finish ?? 0, p.timestamp);
  };
  const on = {
    "Network.requestWillBeSent": (p) => {
      start ??= p.timestamp;
      // A redirect reuses its request id but is a request of its own.
      if (seen.has(p.requestId) && !p.redirectResponse) return;
      seen.add(p.requestId);
      inFlight.add(p.requestId);
      requests++;
      transferred += p.redirectResponse?.encodedDataLength ?? 0;
    },
    "Network.dataReceived": (p) => { resources += p.dataLength; },
    "Network.loadingFinished": (p) => { transferred += p.encodedDataLength; done(p); },
    "Network.loadingFailed": done,
    "Page.domContentEventFired": (p) => { domReady = p.timestamp; },
    "Page.loadEventFired": (p) => { loadTime = p.timestamp; loaded(); },
    // Cross-site iframes and workers run in their own process and report separately.
    "Target.attachedToTarget": ({ sessionId }) => {
      for (const [method, params] of [["Network.enable"], ["Network.setCacheDisabled", { cacheDisabled: true }],
        ["Target.setAutoAttach", autoAttach], ["Runtime.runIfWaitingForDebugger"]]) {
        send(method, params, sessionId).catch(() => {}); // workers lack some of these
      }
    },
  };
  const autoAttach = { autoAttach: true, waitForDebuggerOnStart: true, flatten: true };
  ws.onmessage = ({ data }) => {
    const { id, method, params, result, error, sessionId } = JSON.parse(data);
    if (method?.startsWith("Network.")) lastActivity = Date.now();
    if (method && !(sessionId && method.startsWith("Page."))) on[method]?.(params);
    if (id) error ? pending.get(id).no(error) : pending.get(id).ok(result);
  };
  const send = (method, params = {}, sessionId) => new Promise((ok, no) => {
    pending.set(pending.size + 1, { ok, no });
    ws.send(JSON.stringify({ id: pending.size, method, params, sessionId }));
  });

  // Same starting point every time: no cache, cookies or storage, Lighthouse's desktop size.
  await send("Network.enable");
  await send("Network.setCacheDisabled", { cacheDisabled: true });
  await send("Storage.clearDataForOrigin", { origin: new URL(url).origin, storageTypes: "all" });
  await send("Emulation.setDeviceMetricsOverride", { width: 1350, height: 940, deviceScaleFactor: 1, mobile: false });
  await send("Page.enable");
  await send("Target.setAutoAttach", autoAttach);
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
  // Finish is the last request to end: wait for 500ms of quiet, or 10s if the page never stops.
  const giveUp = Date.now() + 10000;
  while (Date.now() < giveUp && (inFlight.size || Date.now() - lastActivity < 500)) {
    await new Promise((ok) => setTimeout(ok, 50));
  }
  await fetch(`${base}/close/${tab.id}`);
  if (typeof result.value !== "number") throw new Error("Chrome reported no LCP");
  const ms = (t) => (t - start) * 1000;
  console.log(JSON.stringify([result.value, requests, transferred, resources, ms(finish), ms(domReady), ms(loadTime)]));
  process.exit(0);
})();
