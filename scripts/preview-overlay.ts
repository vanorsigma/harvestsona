// Serves the real OBS overlay statics plus a fake image source and WS relay,
// so the overlay can be tested visually without launching the streamer app.
// Run: bun run scripts/preview-overlay.ts [PORT=8987]
import { join } from "node:path";

const PORT = Number(process.env.PORT ?? process.argv[2] ?? 8987);
const STATICS = join(import.meta.dir, "../apps/streamer/src-tauri/statics");
const TEST_HARVESTSONA = join(import.meta.dir, "../apps/enduser/static/defaultHarvestsona.png");
const SLOW_MS = 1500;

const read = (path: string) => Bun.file(path).arrayBuffer();
const [obsHtml, obsJs, expression, harvestsona] = await Promise.all([
  read(join(STATICS, "obs.html")),
  read(join(STATICS, "obs.js")),
  read(join(STATICS, "expression.gif")),
  read(TEST_HARVESTSONA)
]);

const CONTROL_PAGE = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Overlay preview</title>
  <style>
    body { margin: 0; font: 14px system-ui, sans-serif; background: #111; color: #eee; display: flex; gap: 1.5rem; padding: 1.5rem; }
    iframe { width: 960px; height: 540px; border: 1px solid #333; background: repeating-conic-gradient(#1b1b1b 0% 25%, #2a2a2a 0% 50%) 50% / 40px 40px; }
    .panel { display: flex; flex-direction: column; gap: 0.6rem; width: 320px; }
    button { padding: 0.5rem 0.8rem; font: inherit; cursor: pointer; }
    p { color: #888; line-height: 1.4; }
  </style>
</head>
<body>
  <iframe src="/obs.html"></iframe>
  <div class="panel">
    <button onclick="show('test')">Show (fast image)</button>
    <button onclick="show('slow')">Show (slow image, 1.5s)</button>
    <button onclick="hide()">Hide</button>
    <button onclick="show('slow'); setTimeout(hide, 700)">Repro: slow show, hide at 0.7s</button>
    <p>The last button hides before the slow image loads. The fixed overlay stays hidden; the old bug re-showed it with only expression.gif.</p>
    <p id="status"></p>
  </div>
  <script>
    var ws = new WebSocket("ws://" + location.host + "/ws");
    function send(username, visible) {
      var msg = { side: "left", username: username, show: visible };
      ws.send(JSON.stringify(msg));
      document.getElementById("status").textContent = JSON.stringify(msg);
    }
    function show(username) { send(username, true); }
    function hide() { send("test", false); }
  </script>
</body>
</html>`;

const clients = new Set();
const broadcast = (msg: string) => {
  for (const client of clients) client.send(msg);
};

Bun.serve({
  port: PORT,
  async fetch(req, server) {
    const url = new URL(req.url);
    if (url.pathname === "/ws") {
      return server.upgrade(req) ? undefined : new Response("expected websocket", { status: 400 });
    }
    if (url.pathname === "/") return new Response(CONTROL_PAGE, { headers: { "content-type": "text/html" } });
    if (url.pathname === "/obs.html") return new Response(obsHtml, { headers: { "content-type": "text/html" } });
    if (url.pathname === "/obs.js")
      return new Response(obsJs, { headers: { "content-type": "application/javascript" } });
    if (url.pathname === "/expression.gif")
      return new Response(expression, { headers: { "content-type": "image/gif" } });
    if (url.pathname === "/harvestsona.png")
      return new Response(harvestsona, { headers: { "content-type": "image/png" } });
    if (url.pathname.startsWith("/harvestsona/")) {
      if (url.pathname.includes("slow")) await Bun.sleep(SLOW_MS);
      return new Response(harvestsona, { headers: { "content-type": "image/png" } });
    }
    return new Response("not found", { status: 404 });
  },
  websocket: {
    open(ws) {
      clients.add(ws);
    },
    close(ws) {
      clients.delete(ws);
    },
    message(_ws, message) {
      broadcast(String(message));
    }
  }
});

console.log(`Overlay preview: http://localhost:${PORT}/`);
console.log(`OBS page:        http://localhost:${PORT}/obs.html`);
