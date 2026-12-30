// Stubbed Tauri backend: a fake TV, so the real interface renders without personal data.
(() => {
  const lang = new URLSearchParams(location.search).get('lang') || 'en';
  const N = lang === 'it' ? { home: 'Soggiorno', office: 'Ufficio' } : { home: 'Living room', office: 'Office' };
  const S = {
    tvs: [
      { id: 'home', name: N.home, ip: '192.168.1.50', mac: 'aa:bb:cc:dd:ee:ff', paired: true },
      { id: 'office', name: N.office, ip: '192.168.1.60', mac: 'aa:bb:cc:dd:ee:01', paired: true },
    ],
    active: 'home',
  };
  const cfg = () => {
    const a = S.tvs.find(t => t.id === S.active);
    return { active: S.active, name: a.name, ip: a.ip, mac: a.mac, paired: a.paired, tvs: S.tvs,
      file: '%APPDATA%\\app.tvtray\\config.json', lang: 'auto', lang_effective: lang };
  };
  const apps = ['Netflix', 'YouTube', 'Prime Video', 'Spotify', 'Live TV', 'Web Browser'];
  const H = {
    get_config: cfg, pair: cfg, save_config: cfg, set_language: cfg,
    select_tv: ({ id }) => { S.active = id; return cfg(); },
    get_autostart: () => true, reachable_tvs: () => [S.active], discover_tvs: () => [],
    get_status: () => ({ seq: 0, tv: S.active, link: 'on', volume: S.active === 'home' ? 18 : 12, muted: false }),
    get_update: () => null, install_update: () => null,
    tv_button: () => null, tv_pointer: () => null,
    tv_request: ({ uri }) =>
      uri.endsWith('getVolume') ? { volumeStatus: { volume: S.active === 'home' ? 18 : 12, muteStatus: false } }
      : uri.endsWith('getExternalInputList') ? { devices: [{ id: 'HDMI_1', label: 'HDMI 1', connected: true }, { id: 'HDMI_2', label: 'HDMI 2' }] }
      : uri.endsWith('listLaunchPoints') ? { launchPoints: apps.map((t, i) => ({ id: 'app' + i, title: t })) }
      : {},
  };
  window.__TAURI__ = {
    core: { invoke: async (cmd, args) => { if (!H[cmd]) throw new Error('stub: ' + cmd); return H[cmd](args || {}); } },
    event: { listen: async (name, fn) => { (window.__listeners ??= {})[name] = fn; return () => {}; } },
    app: { getVersion: async () => '0.5.1' },
  };
})();
