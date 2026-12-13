# Screenshots and demo

`render.mjs` redraws the images in `docs/img`: the panel screenshots (`panel`, `mouse`,
`numbers`, `settings`, 680×1400) and the demo GIFs (`demo`, 800×624), in English and Italian.

It serves the real interface (`ui/index.html`) with a stubbed backend (`stub.js`: two sample
TVs with placeholder addresses), so the images contain no personal data, and drives it in
headless Microsoft Edge. The demo runs on a mock-up desktop (`desktop.html`).

Requirements: Windows with Microsoft Edge (or `EDGE` set to another Chromium), Node 22+ and
ffmpeg on `PATH`.

```
node tools/screenshots/render.mjs
```
