// Redraws the panel screenshots and the demo GIFs in docs/img.
//
// The real interface (ui/index.html) is served with a stubbed Tauri backend
// (stub.js: two sample TVs, placeholder addresses) and driven in headless
// Microsoft Edge over the DevTools protocol. Needs Node 22+ and ffmpeg on PATH.
//
//   node tools/screenshots/render.mjs
import { spawn, execFileSync } from 'node:child_process';
import { createServer } from 'node:http';
import { readFileSync, writeFileSync, mkdirSync, rmSync, copyFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '..', '..');
const IMG = join(ROOT, 'docs', 'img');
const WORK = join(tmpdir(), 'tvtray-screenshots');
const EDGE = process.env.EDGE || 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const DEBUG_PORT = 9333;
const sleep = (ms) => new Promise(r => setTimeout(r, ms));

rmSync(WORK, { recursive: true, force: true });
mkdirSync(WORK, { recursive: true });

// ---- Local server: the panel with the stub injected, the desktop mock-up and the stub.
const panel = readFileSync(join(ROOT, 'ui', 'index.html'), 'utf8')
  .replace('<head>', '<head>\n<script src="stub.js"></script>\n<style>html{background:#13151b}</style>');
const files = {
  '/panel.html': ['text/html', panel],
  '/desktop.html': ['text/html', readFileSync(join(HERE, 'desktop.html'), 'utf8')],
  '/stub.js': ['text/javascript', readFileSync(join(HERE, 'stub.js'), 'utf8')],
};
const server = createServer((req, res) => {
  const f = files[new URL(req.url, 'http://x').pathname];
  if (!f) { res.writeHead(404).end(); return; }
  res.writeHead(200, { 'content-type': f[0] + '; charset=utf-8' }).end(f[1]);
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const BASE = `http://127.0.0.1:${server.address().port}/`;

// ---- Headless Edge and a minimal DevTools protocol client.
const edge = spawn(EDGE, ['--headless=new', '--disable-gpu', '--hide-scrollbars', '--no-first-run',
  `--remote-debugging-port=${DEBUG_PORT}`, `--user-data-dir=${join(WORK, 'profile')}`, 'about:blank'], { stdio: 'ignore' });
let targets = [];
for (let i = 0; i < 50 && !targets.some(t => t.type === 'page'); i++) {
  try { targets = await (await fetch(`http://127.0.0.1:${DEBUG_PORT}/json/list`)).json(); } catch { await sleep(200); }
}
const ws = new WebSocket(targets.find(t => t.type === 'page').webSocketDebuggerUrl);
await new Promise(r => ws.addEventListener('open', r, { once: true }));
let seq = 0;
const pending = new Map();
ws.addEventListener('message', (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
});
const cdp = (method, params = {}) => new Promise((res, rej) => {
  const id = ++seq;
  pending.set(id, (m) => m.error ? rej(new Error(`${method}: ${m.error.message}`)) : res(m.result));
  ws.send(JSON.stringify({ id, method, params }));
});
const js = async (expression) => {
  const r = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(`${expression} -> ${r.exceptionDetails.exception?.description}`);
  return r.result.value;
};
const go = async (url, width, height) => {
  await cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: false });
  await cdp('Page.navigate', { url });
  await sleep(1500);
};
const shot = async (file, clip) => {
  const { data } = await cdp('Page.captureScreenshot', { format: 'png', ...(clip && { clip }) });
  writeFileSync(file, Buffer.from(data, 'base64'));
};

await cdp('Page.enable');
for (const lang of ['en', 'it']) {
  // ---- Static screenshots: 340x700 at 2x = 680x1400.
  await go(`${BASE}panel.html?lang=${lang}`, 340, 700);
  await shot(join(IMG, `panel-${lang}.png`));
  await js(`document.getElementById('m-pad').click()`); await sleep(300);
  await shot(join(IMG, `mouse-${lang}.png`));
  await js(`document.getElementById('m-nums').click()`); await sleep(300);
  await shot(join(IMG, `numbers-${lang}.png`));
  await js(`document.getElementById('m-keys').click(); document.getElementById('gear').click()`); await sleep(500);
  await shot(join(IMG, `settings-${lang}.png`));

  // ---- Demo: frames on the desktop mock-up, captured at 2x and scaled to 800x624 by ffmpeg.
  await go(`${BASE}desktop.html?lang=${lang}`, 800, 624);
  await sleep(800);
  const frames = [];
  let cur = [420, 470];
  const frame = async (ms) => {
    const f = join(WORK, `${lang}-${String(frames.length).padStart(3, '0')}.png`);
    await shot(f); frames.push([f, ms]);
  };
  const at = async ([x, y]) => { cur = [x, y]; await js(`cursorAt(${x}, ${y})`); };
  const moveTo = async (selector, steps = 3) => {
    const to = await js(`pos(${JSON.stringify(selector)})`), from = cur;
    for (let i = 1; i <= steps; i++) {
      const e = 1 - Math.pow(1 - i / steps, 2);   // ease out
      await at([Math.round(from[0] + (to[0] - from[0]) * e), Math.round(from[1] + (to[1] - from[1]) * e)]);
      await frame(i === steps ? 300 : 150);
    }
  };
  const click = async (selector, settle, hold) => {
    await js(`ring(true)`); await frame(200);
    await js(`ring(false); P().document.querySelector(${JSON.stringify(selector)}).click()`);
    await sleep(settle);
    await frame(hold);
  };
  await at(cur); await frame(1600);
  await moveTo('#tvswitch .title', 4); await click('#tvswitch', 300, 1400);       // open the TV menu
  await moveTo('#tvmenu button:nth-child(2)'); await click('#tvmenu button:nth-child(2)', 600, 1600);   // second TV
  await moveTo('#m-pad'); await click('#m-pad', 300, 900);
  await moveTo('#m-nums'); await click('#m-nums', 300, 900);
  await moveTo('#m-keys'); await click('#m-keys', 300, 700);
  await moveTo('#gear'); await click('#gear', 600, 3800);                         // settings with the TV name

  // ffmpeg concat list: each frame with its duration (the last file is repeated, as the format requires).
  const list = join(WORK, `${lang}.txt`);
  const esc = (p) => p.replaceAll('\\', '/').replaceAll("'", "'\\''");
  writeFileSync(list, frames.map(([f, ms]) => `file '${esc(f)}'\nduration ${ms / 1000}`).join('\n')
    + `\nfile '${esc(frames.at(-1)[0])}'\n`);
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-f', 'concat', '-safe', '0', '-i', list, '-vf',
    'scale=800:624:flags=lanczos,split[a][b];[a]palettegen=max_colors=256:stats_mode=full[p];'
    + '[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle', '-loop', '0', join(IMG, `demo-${lang}.gif`)]);
}

ws.close();
edge.kill();
server.close();
console.log('docs/img updated');
