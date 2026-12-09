const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (s) => document.querySelector(s);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

const CATEGORY = {
  'docker': 'Docker',
  'package-caches': 'Package caches',
  'build-artifacts': 'Build output',
  'xcode': 'Xcode',
  'app-caches': 'App caches',
  'logs': 'Logs',
  'downloads': 'Old downloads',
  'trash': 'Trash',
  'dropbox': 'Dropbox · make online-only',
  'device-backups': 'iPhone & iPad backups',
  'system': 'System',
};
const RISK = { safe: 'Safe', review: 'Review', careful: 'Careful' };
// Words and separators for this OS; replaced at boot from the backend.
let PLAT = { os: 'macos', fileManager: 'Finder', trash: 'Trash', sep: '/' };
const IS_MAC = () => PLAT.os === 'macos';
const OS_NAME = () => ({ macos: 'macOS', windows: 'Windows', linux: 'Linux' }[PLAT.os] ?? 'the system');
// Mirrors PROTECTED_TREES in rules.rs; the backend enforces it regardless.
const PROTECTED_BY_OS = {
  macos: ['Library/CloudStorage', 'Library/Mobile Documents', 'Library/Containers/com.docker.docker', 'Library/Group Containers', 'Library/Keychains', '.dropbox', '.ssh', '.gnupg'],
  windows: ['iCloudDrive', 'AppData/Local/Packages', 'AppData/Local/Docker', 'AppData/Local/Microsoft', 'AppData/Roaming/Microsoft', 'AppData/Roaming/Dropbox', 'AppData/Local/Dropbox', '.ssh', '.gnupg'],
  linux: ['.dropbox', '.dropbox-dist', '.local/share/keyrings', '.local/share/docker', '.mozilla', '.ssh', '.gnupg', 'snap'],
};
const PROTECTED = () => PROTECTED_BY_OS[PLAT.os] ?? [];
const basename = (p) => String(p).split(/[\\/]/).pop();

const state = {
  disk: null,
  scan: null,
  settings: null,
  tab: 'suggestions',
  sel: new Set(),       // suggestion ids
  selLarge: new Set(),  // file paths
  selDups: new Set(),   // duplicate file paths
  selApps: new Set(),   // app paths
  apps: null,
  appsLoading: false,
  dups: null,
  growth: null,
  growthDays: 7,
  history: [],
  dupProgress: null,    // non-null while a duplicate search runs
  folderStack: [],
  filter: '',
  scanning: false,
  trashed: 0,
  trashProgress: null,
};

// ---------- formatting ----------
function fmt(b) {
  if (b >= 1e12) return (b / 1e12).toFixed(2) + ' TB';
  if (b >= 1e9) return (b / 1e9).toFixed(b >= 1e11 ? 0 : 1) + ' GB';
  if (b >= 1e6) return Math.round(b / 1e6) + ' MB';
  if (b >= 1e3) return Math.round(b / 1e3) + ' KB';
  return b + ' B';
}
function fmtCount(n) {
  if (n >= 1e6) return (n / 1e6).toFixed(1) + 'M';
  if (n >= 1e3) return Math.round(n / 1e3) + 'K';
  return String(n);
}
function ago(secs) {
  const d = Date.now() / 1000 - secs;
  if (d < 60) return 'just now';
  if (d < 3600) return Math.floor(d / 60) + ' min ago';
  if (d < 86400) return Math.floor(d / 3600) + ' h ago';
  if (d < 86400 * 2) return '1 day ago';
  if (d < 86400 * 60) return Math.floor(d / 86400) + ' days ago';
  if (d < 86400 * 365) return Math.floor(d / 86400 / 30) + ' mo ago';
  return (d / 86400 / 365).toFixed(1) + ' yr ago';
}
const home = () => state.scan?.root ?? '';
const tilde = (p) => (p && home() && p.startsWith(home() + PLAT.sep) ? '~' + p.slice(home().length) : p);
// relative to home, always with '/' so it compares with the lists above
const rel = (p) => (p.startsWith(home() + PLAT.sep) ? p.slice(home().length + 1).split(PLAT.sep).join('/') : null);
const isProtected = (p) => { const r = rel(p); return r !== null && PROTECTED().some((t) => r === t || r.startsWith(t + '/') || (PLAT.os === 'windows' && t === 'iCloudDrive' && r.startsWith('OneDrive'))); };
const inDropbox = (p) => p.startsWith(home() + PLAT.sep + 'Dropbox' + PLAT.sep);
const matches = (...fields) => !state.filter || fields.some((f) => f && f.toLowerCase().includes(state.filter));

let toastTimer;
function toast(msg, error = false) {
  const t = $('#toast');
  t.textContent = msg;
  t.className = 'toast' + (error ? ' error' : '');
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), error ? 7000 : 4000);
}

// ---------- hero ----------
function reclaimable() {
  return (state.scan?.suggestions ?? []).reduce((a, s) => a + s.bytes, 0);
}

function renderDisk() {
  const d = state.disk;
  if (!d) return;
  const free = $('.free');
  $('#free-num').textContent = fmt(d.free);
  const pct = d.total ? Math.round((d.used / d.total) * 100) : 0;
  $('#disk-sub').textContent = `of ${fmt(d.total)} · ${pct}% used`;
  const thr = (state.settings?.thresholdGb ?? 10) * 1e9;
  free.classList.toggle('low', d.free < thr);
  free.classList.toggle('warn', d.free >= thr && d.free < thr * 2);

  renderSegbar(d);
}

function renderSegbar(d) {
  const sc = state.scan;
  const rec = sc ? Math.min(reclaimable(), d.used) : 0;
  const homeBytes = sc ? Math.min(sc.totalBytes, d.used) : 0;
  const parts = sc
    ? [
        { k: 'sys', name: 'System & apps', v: Math.max(0, d.used - homeBytes), hint: `${OS_NAME()}, applications and everything outside your home folder` },
        { k: 'mine', name: 'Your files', v: Math.max(0, homeBytes - rec), hint: 'Your home folder, minus what can be freed' },
        { k: 'rec', name: 'Can be freed', v: rec, hint: 'Total of all suggestions' },
        { k: 'free', name: 'Free', v: d.free },
      ]
    : [{ k: 'sys', name: 'Used', v: d.used }, { k: 'free', name: 'Free', v: d.free }];
  const bar = $('#bar');
  const width = bar.clientWidth || 600;
  const avail = width - 2 * (parts.length - 1);
  const shown = new Set();
  bar.innerHTML = parts
    .map((p) => {
      const px = (p.v / d.total) * avail;
      const label = fmt(p.v);
      const fits = px >= label.length * 7 + 18;
      if (fits) shown.add(p.k);
      const pct = ((p.v / d.total) * 100).toFixed(1);
      const tip = `<b>${esc(p.name)}</b> · <b>${label}</b> · ${pct}%${p.hint ? `<div class="tm">${esc(p.hint)}</div>` : ''}`;
      return `<div class="part ${p.k}" style="flex:0 0 ${Math.max(px, 2)}px" data-tip="${esc(tip)}">${fits ? label : ''}</div>`;
    })
    .join('');
  bar.setAttribute('aria-label', parts.map((p) => `${p.name} ${fmt(p.v)}`).join(', '));
  // Legend names the parts in block order; it repeats a figure only when its block was too narrow to print it.
  $('#legend').innerHTML =
    parts.map((p) => `<span class="${p.k === 'rec' ? 'em' : ''}"><i class="sw ${p.k}"></i>${esc(p.name)}${shown.has(p.k) ? '' : ` <b>${fmt(p.v)}</b>`}</span>`).join('') +
    (sc ? `<span class="legend-note">Home folder ${fmt(sc.totalBytes)}</span>` : '');
}

function renderScanMeta() {
  const s = state.scan;
  $('#scan-meta').textContent = s
    ? `Scanned ${ago(s.finishedAt)} · ${fmtCount(s.files)} files · ${s.updatedUnits != null ? `updated ${s.updatedUnits} folders in ` : ''}${Math.round(s.durationMs / 1000)}s`
    : 'Not scanned yet';
  $('#scan-btn').title = 'Re-reads only folders that changed since the last scan. Option-click for a full scan.';
  $('#scan-btn').textContent = s ? 'Rescan' : 'Scan';
}

// ---------- scanning view ----------
const tween = { shown: 0, target: 0, raf: 0 };
function animateBytes(target) {
  tween.target = target;
  if (tween.raf) return;
  const step = () => {
    const d = tween.target - tween.shown;
    tween.shown += Math.abs(d) < 1e6 ? d : d * 0.18;
    $('#sv-bytes').textContent = fmt(Math.round(tween.shown));
    tween.raf = Math.abs(tween.target - tween.shown) >= 1 ? requestAnimationFrame(step) : 0;
  };
  tween.raf = requestAnimationFrame(step);
}

const reduceMotion = matchMedia('(prefers-reduced-motion: reduce)');
function spawnBlip() {
  if (reduceMotion.matches) return;
  const box = $('#blips');
  if (box.childElementCount > 14) box.firstElementChild.remove();
  const a = Math.random() * Math.PI * 2;
  const r = 0.43 + Math.random() * 0.05; // on the outer band, as a fraction of the radar size
  const b = document.createElement('div');
  b.className = 'blip';
  b.style.left = 50 + Math.cos(a) * r * 100 + '%';
  b.style.top = 50 + Math.sin(a) * r * 100 + '%';
  box.appendChild(b);
  setTimeout(() => b.remove(), 1700);
}

function updateScanView(p) {
  animateBytes(p.bytes);
  $('#sv-files').textContent = `${fmtCount(p.files)} files · ${Math.round(p.elapsedMs / 1000)}s`;
  if (p.current) $('#sv-path').textContent = tilde(p.current) || p.current.replace(/^\/Users\/[^/]+/, '~');
  if (Math.random() < 0.7) spawnBlip();

  const list = $('#sv-race');
  const max = Math.max(1, ...p.tops.map((t) => t.bytes));
  const keep = new Set();
  p.tops.forEach((t, i) => {
    const key = 'race-' + t.name;
    keep.add(key);
    let row = document.getElementById(key);
    if (!row) {
      row = document.createElement('div');
      row.id = key;
      row.className = 'race-row enter';
      row.innerHTML = `<span class="rn"></span><div class="rb"><div style="width:0"></div></div><span class="rv"></span>`;
      row.querySelector('.rn').textContent = t.name;
      row.style.transform = `translateY(${8 * 32}px)`;
      list.appendChild(row);
      row.getBoundingClientRect(); // commit the start position so it slides in
      row.classList.remove('enter');
    }
    row.style.transform = `translateY(${i * 32}px)`;
    row.style.zIndex = 10 - i;
    row.querySelector('.rb > div').style.width = (t.bytes / max) * 100 + '%';
    row.querySelector('.rv').textContent = fmt(t.bytes);
  });
  for (const row of [...list.children]) if (!keep.has(row.id) && row.id) row.remove();
  if (!p.tops.length && !list.querySelector('.race-wait')) {
    list.innerHTML = '<div class="race-wait none" style="padding:40px 0;text-align:left">Re-reading only the folders that changed since the last scan…</div>';
  } else if (p.tops.length) list.querySelector('.race-wait')?.remove();
}

function resetScanView() {
  tween.shown = 0;
  $('#sv-bytes').textContent = '0 B';
  $('#sv-files').textContent = 'Starting…';
  $('#sv-path').textContent = '';
  $('#sv-race').innerHTML = '';
  $('#blips').innerHTML = '';
}

function setScanning(on) {
  if (on && !state.scanning) resetScanView();
  state.scanning = on;
  $('#bar').classList.toggle('scanning', on);
  render();
  $('#scan-idle').hidden = on;
  $('#scan-busy').hidden = !on;
  $('#empty-scan-btn').disabled = on;
  if (on) $('#scan-progress').textContent = 'Starting…';
}

// ---------- rows ----------
const revealBtn = (path) =>
  `<button class="icon-btn reveal" data-reveal="${esc(path)}" title="Show in ${PLAT.fileManager}" aria-label="Show in ${PLAT.fileManager}">
     <svg viewBox="0 0 16 16" width="14" height="14"><path fill="currentColor" d="M9 2h5v5h-1.5V4.6L7.3 9.8 6.2 8.7l5.2-5.2H9V2zM3 4h4v1.5H3.5v7h7V9H12v4a1 1 0 01-1 1H3a1 1 0 01-1-1V5a1 1 0 011-1z"/></svg>
   </button>`;

function suggestionRow(s) {
  const actionable = s.action !== 'reveal';
  const checked = state.sel.has(s.id);
  const sub = s.path ? `<div class="path"><bdi>${esc(tilde(s.path))}</bdi></div>` : '';
  const right = s.path ? revealBtn(s.path) : '<span></span>';
  return `<div class="row ${checked ? 'checked' : ''}" data-id="${esc(s.id)}">
    ${actionable ? `<input type="checkbox" data-id="${esc(s.id)}" ${checked ? 'checked' : ''} />` : '<span></span>'}
    <div><div class="title">${esc(s.title)}</div><div class="detail" title="${esc(s.detail)}">${esc(s.detail)}</div>${sub}</div>
    ${actionable ? `<span class="pill ${s.risk}">${RISK[s.risk]}</span>` : `<span class="pill info">In ${PLAT.fileManager}</span>`}
    <div class="size">${s.bytes ? fmt(s.bytes) : '<span style="color:var(--muted);font-weight:500">purgeable</span>'}</div>
    ${right}
  </div>`;
}

function renderSuggestions() {
  const el = $('#view-suggestions');
  const items = state.scan.suggestions.filter((s) => matches(s.title, s.path, s.detail));
  if (!items.length) {
    el.innerHTML = `<div class="none">${state.filter ? 'Nothing matches the filter.' : 'Nothing to suggest. Nice and tidy.'}</div>`;
    return;
  }
  const groups = new Map();
  for (const s of items) {
    if (!groups.has(s.category)) groups.set(s.category, []);
    groups.get(s.category).push(s);
  }
  const ordered = [...groups.entries()]
    .map(([cat, list]) => ({ cat, list, total: list.reduce((a, s) => a + s.bytes, 0) }))
    .sort((a, b) => (a.cat === 'dropbox') - (b.cat === 'dropbox') || b.total - a.total);

  const actionable = ordered.filter((g) => g.cat !== 'dropbox' && g.total > 0).sort((a, b) => b.total - a.total);
  const max = Math.max(1, ...ordered.map((g) => g.total));
  const card = `<div class="card">
      <div class="card-head"><span class="card-title">Where the space can come from</span>
        <span class="card-meta">${fmt(items.reduce((a, s) => a + s.bytes, 0))} in ${items.length} items</span></div>
      ${[...actionable, ...ordered.filter((g) => g.cat === 'dropbox')]
        .map((g) => `<div class="rank ${g.cat === 'dropbox' ? 'muted' : ''}" data-jump="${g.cat}" data-tip="${esc(`<b>${CATEGORY[g.cat] ?? g.cat}</b> · <b>${fmt(g.total)}</b><div class=tm>${g.list.length} item${g.list.length > 1 ? 's' : ''} · click to jump</div>`)}">
            <span class="rname">${esc(CATEGORY[g.cat] ?? g.cat)}</span>
            <div class="meter"><div style="width:${(g.total / max) * 100}%"></div></div>
            <span class="rval">${fmt(g.total)}</span></div>`)
        .join('')}
    </div>`;
  el.innerHTML = card + ordered
    .map(({ cat, list, total }) => {
      const hasSafe = list.some((s) => s.risk === 'safe' && s.action !== 'reveal');
      const tools = cat === 'dropbox'
        ? ''
        : `<button class="link" data-select-group="${cat}" data-mode="${hasSafe ? 'safe' : 'all'}">${hasSafe ? 'Select safe' : 'Select all'}</button>`;
      return `<div class="group" id="group-${cat}">
        <div class="group-head"><span class="group-title">${CATEGORY[cat] ?? cat}</span>
          <span class="group-meta">${list.length} · ${fmt(total)}</span>${tools}</div>
        <div class="list">${list.map(suggestionRow).join('')}</div>
      </div>`;
    })
    .join('');
}

function renderLarge() {
  const el = $('#view-large');
  const items = state.scan.largeFiles.filter((f) => matches(f.path));
  if (!items.length) {
    el.innerHTML = `<div class="none">${state.filter ? 'Nothing matches the filter.' : 'No files above the size limit.'}</div>`;
    return;
  }
  const maxFile = Math.max(1, ...items.map((f) => f.bytes));
  el.innerHTML = `<div class="list" style="margin-top:14px">${items
    .map((f) => {
      const prot = isProtected(f.path);
      const checked = state.selLarge.has(f.path);
      const name = basename(f.path);
      const dir = tilde(f.path.slice(0, f.path.length - name.length - 1));
      let tag = `<span class="pill info">${ago(f.modified)}</span>`;
      if (prot) tag = '<span class="pill info" title="App data or cloud storage. Clean it from the app that owns it.">Protected</span>';
      else if (inDropbox(f.path)) tag = '<span class="pill review" title="Deleting it here also deletes it from Dropbox. To only free local space, make it online-only in ${PLAT.fileManager}.">Dropbox</span>';
      return `<div class="row ${checked ? 'checked' : ''} ${prot ? 'disabled' : ''}" data-file="${esc(f.path)}">
        ${prot ? '<span></span>' : `<input type="checkbox" data-file="${esc(f.path)}" ${checked ? 'checked' : ''} />`}
        <div><div class="title">${esc(name)}</div><div class="path"><bdi>${esc(dir)}</bdi></div></div>
        ${tag}
        <div class="size">${fmt(f.bytes)}<div class="mini"><div style="width:${(f.bytes / maxFile) * 100}%"></div></div></div>
        ${revealBtn(f.path)}
      </div>`;
    })
    .join('')}</div>`;
}

function renderFolders() {
  const el = $('#view-folders');
  if (!state.folderStack.length) state.folderStack = [state.scan.tree];
  const cur = state.folderStack[state.folderStack.length - 1];
  const crumbs = state.folderStack
    .map((n, i) => `<button data-crumb="${i}">${esc(i === 0 ? '~' : n.name)}</button>`)
    .join('<span>/</span>');
  const big = cur.children.filter((c) => c.bytes >= MIN_FOLDER);
  const kids = big.filter((c) => matches(c.name));
  const shown = big.reduce((a, c) => a + c.bytes, 0);
  const rest = cur.bytes - shown;
  const max = Math.max(cur.bytes, 1);
  const rows = kids.map((c, i) => `<div class="frow ${c.children.some((g) => g.bytes >= MIN_FOLDER) ? 'drill' : ''}" data-child="${cur.children.indexOf(c)}">
      <div class="fname" title="${esc(tilde(c.path))}">${esc(c.name)}</div>
      <div class="fbar"><div style="width:${(c.bytes / max) * 100}%"></div></div>
      <div class="size">${fmt(c.bytes)}</div>
      ${revealBtn(c.path)}
    </div>`);
  if (rest > 0 && !state.filter) {
    rows.push(`<div class="frow"><div class="fname" style="color:var(--muted)">Files and smaller folders</div>
      <div class="fbar"><div style="width:${(rest / max) * 100}%;opacity:.3"></div></div>
      <div class="size">${fmt(rest)}</div><span></span></div>`);
  }
  el.innerHTML = `<div class="crumbs">${crumbs}<span style="margin-left:auto">${fmt(cur.bytes)} · ${fmtCount(cur.files)} files</span></div>
    <div class="treemap" id="treemap"></div>
    <div class="list">${rows.join('') || '<div class="none">Empty</div>'}</div>`;
}

const MIN_FOLDER = 25e6; // smaller folders are summed into "Files and smaller folders"

// Squarified treemap (Bruls et al.). items: [{v, ...}] sorted desc.
function squarify(items, x, y, w, h) {
  const total = items.reduce((a, i) => a + i.v, 0);
  if (!total || w <= 0 || h <= 0) return [];
  const scale = (w * h) / total;
  let rest = items.map((i) => ({ ...i, a: i.v * scale }));
  const out = [];
  while (rest.length) {
    const short = Math.min(w, h);
    const worst = (row) => {
      const s = row.reduce((a, r) => a + r.a, 0);
      const mx = Math.max(...row.map((r) => r.a));
      const mn = Math.min(...row.map((r) => r.a));
      return Math.max((short * short * mx) / (s * s), (s * s) / (short * short * mn));
    };
    let n = 1;
    while (n < rest.length && worst(rest.slice(0, n + 1)) <= worst(rest.slice(0, n))) n++;
    const row = rest.slice(0, n);
    const s = row.reduce((a, r) => a + r.a, 0);
    if (w >= h) {
      const cw = s / h;
      let cy = y;
      for (const r of row) { out.push({ ...r, x, y: cy, w: cw, h: r.a / cw }); cy += r.a / cw; }
      x += cw; w -= cw;
    } else {
      const rh = s / w;
      let cx = x;
      for (const r of row) { out.push({ ...r, x: cx, y, w: r.a / rh, h: rh }); cx += r.a / rh; }
      y += rh; h -= rh;
    }
    rest = rest.slice(n);
  }
  return out;
}

function renderTreemap(cur) {
  const box = $('#treemap');
  if (!box) return;
  const W = box.clientWidth, H = box.clientHeight;
  const big = cur.children.filter((c) => c.bytes >= MIN_FOLDER);
  const kids = big.filter((c) => matches(c.name));
  const items = kids.map((c) => ({ v: c.bytes, node: c, idx: cur.children.indexOf(c) }));
  const rest = cur.bytes - big.reduce((a, c) => a + c.bytes, 0);
  if (rest > cur.bytes * 0.004 && !state.filter) items.push({ v: rest, rest: true });
  items.sort((a, b) => b.v - a.v);
  const max = Math.max(1, ...items.filter((i) => !i.rest).map((i) => i.v));
  const G = 2; // surface gap between cells
  box.innerHTML = squarify(items, 0, 0, W + G, H + G)
    .map((r) => {
      const w = r.w - G, h = r.h - G;
      if (w < 1 || h < 1) return '';
      const pct = ((r.v / cur.bytes) * 100).toFixed(1);
      if (r.rest) {
        return `<div class="cell rest" style="left:${r.x}px;top:${r.y}px;width:${w}px;height:${h}px${w > 90 && h > 36 ? '' : ';padding:0'}"
          data-tip="${esc(`<b>Files and smaller folders</b> · <b>${fmt(r.v)}</b> · ${pct}%`)}">${w > 90 && h > 36 ? `<div class="cn">Other</div><div class="cv">${fmt(r.v)}</div>` : ''}</div>`;
      }
      // sequential: bigger → stronger step
      const step = Math.min(5, Math.floor(Math.sqrt(r.v / max) * 6));
      const darkInk = step <= 1 && !matchMedia('(prefers-color-scheme: dark)').matches;
      const c = r.node;
      const drill = c.children.some((g) => g.bytes >= MIN_FOLDER);
      const tip = `<b>${esc(c.name)}</b> · <b>${fmt(c.bytes)}</b> · ${pct}%<div class="tm">${fmtCount(c.files)} files${drill ? ' · click to open' : ''}</div>`;
      const label = w > 70 && h > 36 ? `<div class="cn">${esc(c.name)}</div><div class="cv">${fmt(c.bytes)}</div>` : w > 50 && h > 20 ? `<div class="cn">${esc(c.name)}</div>` : '';
      return `<div class="cell ${drill ? 'drill' : ''} ${darkInk ? 'dark-ink' : ''}" data-child="${r.idx}"
        style="left:${r.x}px;top:${r.y}px;width:${w}px;height:${h}px;background:var(--seq-${step})${label ? '' : ';padding:0'}" data-tip="${esc(tip)}">${label}</div>`;
    })
    .join('');
}

function render() {
  renderDisk();
  renderScanMeta();
  const has = !!state.scan && !state.scanning;
  $('#scanview').hidden = !state.scanning;
  $('#empty').hidden = has || state.scanning;
  $('.tabs').hidden = !has;
  for (const t of ['suggestions', 'growth', 'large', 'apps', 'folders', 'dups']) $('#view-' + t).hidden = !has || state.tab !== t;
  if (!has) { $('#trash-banner').hidden = true; return renderActionBar(); }
  $('#count-suggestions').textContent = fmt(reclaimable());
  $('#count-large').textContent = state.scan.largeFiles.length || '';
  $('#count-dups').textContent = state.dups && state.dups.groups.length ? fmt(dupWasted()) : '';
  if (state.tab === 'suggestions') renderSuggestions();
  if (state.tab === 'large') renderLarge();
  if (state.tab === 'dups') renderDups();
  if (state.tab === 'growth') renderGrowth();
  if (state.tab === 'apps') renderApps();
  $('#count-apps').textContent = state.apps ? fmt(state.apps.reduce((a, x) => a + x.bytes, 0)) : '';
  const gd = state.growth ? state.growth.current.diskUsed - state.growth.base.diskUsed : null;
  $('#count-growth').textContent = gd == null ? '' : (gd >= 0 ? '+' : '−') + fmt(Math.abs(gd));
  if (state.tab === 'folders') { renderFolders(); renderTreemap(state.folderStack[state.folderStack.length - 1]); }
  renderActionBar();
  renderTrashBanner();
}

// ---------- selection & actions ----------
function selectedItems() {
  if (state.tab === 'suggestions') {
    return state.scan.suggestions.filter((s) => state.sel.has(s.id));
  }
  if (state.tab === 'large') {
    return state.scan.largeFiles
      .filter((f) => state.selLarge.has(f.path))
      .map((f) => ({ id: f.path, path: f.path, bytes: f.bytes, action: 'trash', permanentOk: false, title: basename(f.path) }));
  }
  if (state.tab === 'apps' && state.apps) {
    return state.apps.filter((a) => state.selApps.has(a.path)).map((a) => ({ id: a.path, path: a.path, bytes: a.bytes, action: 'app', title: a.name, app: a }));
  }
  if (state.tab === 'dups' && state.dups) {
    return state.dups.groups.flatMap((g) =>
      g.files.filter((f) => state.selDups.has(f.path)).map((f) => ({ id: f.path, path: f.path, bytes: g.size, action: 'dup', permanentOk: false })));
  }
  return [];
}

function renderActionBar() {
  const items = state.scan && !state.scanning ? selectedItems() : [];
  $('#actionbar').hidden = !items.length;
  if (!items.length) return;
  $('#sel-count').textContent = items.length;
  $('#clean-btn').textContent = state.tab === 'apps' ? 'Uninstall…' : 'Clean up';
  $('#perm-wrap').hidden = state.tab === 'apps';
  $('#sel-size').textContent = fmt(items.reduce((a, s) => a + s.bytes, 0));
  const canPerm = items.some((s) => s.action === 'trash' && s.permanentOk);
  $('#perm').disabled = !canPerm;
  if (!canPerm) $('#perm').checked = false;
  $('#perm-wrap').classList.toggle('off', !canPerm);
}

function renderTrashBanner() {
  if (state.trashProgress) return showTrashProgress(state.trashProgress);
  $('#trash-banner').hidden = state.trashed <= 0;
  $('#trash-banner').classList.remove('busy');
  $('#trash-banner-text').textContent = `${fmt(state.trashed)} moved to the ${PLAT.trash} this session. Empty it to get the space back.`;
  const b = $('#empty-trash-btn');
  b.disabled = false;
  b.textContent = `Empty ${PLAT.trash}`;
}

// Live progress while the Trash is emptied, from the button or from a clean-up that includes it.
function showTrashProgress(p) {
  const banner = $('#trash-banner');
  banner.hidden = false;
  banner.classList.add('busy');
  const b = $('#empty-trash-btn');
  if (!b.disabled) {
    b.disabled = true;
    b.innerHTML = '<span class="spinner" aria-hidden="true"></span>Emptying…';
  }
  const pct = p.totalBytes ? Math.min(100, Math.round((p.bytes / p.totalBytes) * 100)) : 0;
  $('#trash-banner-text').innerHTML = p.measuring
    ? `<span>Measuring the ${PLAT.trash}… <b>${fmtCount(p.totalFiles)}</b> items · <b>${fmt(p.totalBytes)}</b></span><div class="tbar indeterminate"><div></div></div>`
    : `<span>Emptying the ${PLAT.trash}… <b>${pct}%</b> · ${fmt(p.bytes)} of ${fmt(p.totalBytes)} · ${fmtCount(p.files)} of ${fmtCount(p.totalFiles)} items</span><div class="tbar"><div style="width:${pct}%"></div></div>`;
}

function trashFinished(r) {
  state.trashProgress = null;
  state.trashed = 0;
  if (state.scan) state.scan.suggestions = state.scan.suggestions.filter((s) => s.action !== 'empty-trash');
  return r;
}

function plan() {
  const items = selectedItems();
  const perm = $('#perm').checked;
  const p = { trash: [], del: [], cmd: [], dup: [], empty: null };
  for (const s of items) {
    if (s.action === 'command') p.cmd.push(s);
    else if (s.action === 'empty-trash') p.empty = s;
    else if (s.action === 'dup') p.dup.push(s);
    else if (s.action === 'trash') (perm && s.permanentOk ? p.del : p.trash).push(s);
  }
  return p;
}

const sum = (l) => l.reduce((a, s) => a + s.bytes, 0);

async function cleanUp() {
  if (state.tab === 'apps') return uninstallMany(selectedItems().map((s) => s.app));
  const p = plan();
  const lines = [];
  if (p.trash.length) lines.push([`Move ${p.trash.length} item${p.trash.length > 1 ? 's' : ''} to the ${PLAT.trash}`, sum(p.trash)]);
  if (p.del.length) lines.push([`Delete ${p.del.length} item${p.del.length > 1 ? 's' : ''} permanently`, sum(p.del)]);
  for (const c of p.cmd) lines.push([c.title, c.bytes]);
  if (p.dup.length) lines.push([`Move ${p.dup.length} duplicate cop${p.dup.length > 1 ? 'ies' : 'y'} to the ${PLAT.trash}`, sum(p.dup)]);
  if (p.empty) lines.push([`Empty the ${PLAT.trash}`, p.empty.bytes]);
  const notes = [];
  if (p.del.length || p.empty) notes.push('Permanently deleted items cannot be restored.');
  if (p.trash.length || p.dup.length) notes.push(`Items in the ${PLAT.trash} still take space until it is emptied.`);
  if (p.dup.length) notes.push('Each copy is checked again and only moved if it is still identical to the one you keep.');
  if (p.cmd.length) notes.push('Docker commands run in Docker; images are pulled again when needed.');
  const total = sum(p.trash) + sum(p.del) + sum(p.cmd) + sum(p.dup) + (p.empty?.bytes ?? 0);
  if (!(await ask(`Free up ${fmt(total)}?`, lines, notes.join(' '), !!(p.del.length || p.empty)))) return;

  $('#clean-btn').disabled = true;
  $('#clean-btn').textContent = 'Working…';
  const reports = [];
  try {
    if (p.trash.length) {
      const r = await invoke('trash_paths', { paths: p.trash.map((s) => s.path) });
      const done = new Set(r.done);
      state.trashed += p.trash.filter((s) => done.has(s.path)).reduce((a, s) => a + s.bytes, 0);
      reports.push(r);
    }
    if (p.del.length) reports.push(await invoke('delete_paths', { paths: p.del.map((s) => s.path) }));
    for (const c of p.cmd) reports.push(await invoke('run_command', { id: c.id }));
    if (p.dup.length) {
      const r = await invoke('trash_duplicates', { paths: p.dup.map((s) => s.path) });
      const done = new Set(r.done);
      state.trashed += p.dup.filter((s) => done.has(s.path)).reduce((a, s) => a + s.bytes, 0);
      reports.push(r);
    }
    if (p.empty) {
      state.trashProgress = { measuring: true, files: 0, totalFiles: 0, bytes: 0, totalBytes: 0 };
      showTrashProgress(state.trashProgress);
      try {
        reports.push(trashFinished(await invoke('empty_trash')));
      } finally {
        state.trashProgress = null;
      }
    }
  } catch (e) {
    toast(String(e), true);
  }
  $('#clean-btn').disabled = false;
  $('#clean-btn').textContent = 'Clean up';

  const done = reports.reduce((a, r) => a + r.done.length, 0);
  const freed = reports.reduce((a, r) => a + r.freedBytes, 0);
  const failed = reports.flatMap((r) => r.failed);
  state.sel.clear();
  state.selLarge.clear();
  state.selDups.clear();
  state.dups = await invoke('last_duplicates');
  state.scan = (await invoke('last_scan')) ?? state.scan;
  state.disk = await invoke('disk');
  render();
  if (failed.length) {
    toast(`${failed.length} item${failed.length > 1 ? 's' : ''} failed: ${failed[0][1]}`, true);
  } else {
    toast(`Done. ${done} item${done === 1 ? '' : 's'} cleaned${freed ? ` · ${fmt(freed)} freed` : ''}.`);
  }
}

function ask(title, lines, note, danger) {
  $('#confirm-title').textContent = title;
  $('#confirm-list').innerHTML = lines.map(([t, b]) => `<li><span>${esc(t)}</span><b>${b == null ? '' : fmt(b)}</b></li>`).join('');
  $('#confirm-note').textContent = note;
  $('#confirm-note').classList.toggle('danger', danger);
  const dlg = $('#confirm');
  dlg.returnValue = '';
  dlg.showModal();
  return new Promise((r) => dlg.addEventListener('close', () => r(dlg.returnValue === 'ok'), { once: true }));
}

async function emptyTrash() {
  if (state.trashProgress) return;
  if (!(await ask(`Empty the ${PLAT.trash}?`, [[`Everything in the ${PLAT.trash}`, null]], 'This cannot be undone.', true))) return;
  state.trashProgress = { measuring: true, files: 0, totalFiles: 0, bytes: 0, totalBytes: 0 };
  showTrashProgress(state.trashProgress);
  let r;
  try {
    r = trashFinished(await invoke('empty_trash'));
  } catch (e) {
    state.trashProgress = null;
    renderTrashBanner();
    return toast(`Couldn't empty the ${PLAT.trash}: ${e}`, true);
  }
  state.disk = await invoke('disk');
  render();
  if (r.failed.length) toast(`Freed ${fmt(r.freedBytes)}. ${r.failed.length} item${r.failed.length > 1 ? 's' : ''} stayed: ${r.failed[0][1]}`, true);
  else toast(`${PLAT.trash} emptied · ${fmt(r.freedBytes)} freed.`);
}

// ---------- events ----------
document.addEventListener('click', async (e) => {
  const t = e.target;
  const reveal = t.closest('[data-reveal]');
  if (reveal) {
    e.stopPropagation();
    invoke('reveal', { path: reveal.dataset.reveal }).catch((err) => toast(String(err), true));
    return;
  }
  const tab = t.closest('.tab');
  if (tab) {
    state.tab = tab.dataset.tab;
    document.querySelectorAll('.tab').forEach((b) => b.classList.toggle('active', b === tab));
    return render();
  }
  const unb = t.closest('[data-uninstall]');
  if (unb) {
    e.stopPropagation();
    return uninstallOne(state.apps.find((a) => a.path === unb.dataset.uninstall));
  }
  const arow = t.closest('.app-row[data-app]');
  if (arow) {
    const p = arow.dataset.app;
    state.selApps.has(p) ? state.selApps.delete(p) : state.selApps.add(p);
    return render();
  }
  if (t.closest('#dup-start')) return startDups();
  if (t.closest('#dup-cancel')) return invoke('cancel_duplicates');
  if (t.closest('#dup-select-all')) {
    for (const g of state.dups.groups) g.files.forEach((f, i) => { if (i !== g.keep) state.selDups.add(f.path); });
    return render();
  }
  const dsel = t.closest('[data-dup-select]');
  if (dsel) {
    const g = state.dups.groups.find((x) => x.id === dsel.dataset.dupSelect);
    g.files.forEach((f, i) => { if (i !== g.keep) state.selDups.add(f.path); });
    return render();
  }
  const drow = t.closest('.row[data-dup]');
  if (drow) {
    const path = drow.dataset.dup;
    if (state.selDups.has(path)) state.selDups.delete(path);
    else {
      const g = state.dups.groups.find((x) => x.id === drow.dataset.gid);
      if (g.files.every((f) => f.path === path || state.selDups.has(f.path))) return toast('Keep at least one copy.', true);
      state.selDups.add(path);
    }
    return render();
  }
  const range = t.closest('[data-days]');
  if (range) {
    state.growthDays = +range.dataset.days;
    await loadGrowth();
    return render();
  }
  const jump = t.closest('[data-jump]');
  if (jump) {
    document.getElementById('group-' + jump.dataset.jump)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    return;
  }
  const cell = t.closest('.cell.drill');
  if (cell) {
    const cur = state.folderStack[state.folderStack.length - 1];
    state.folderStack.push(cur.children[+cell.dataset.child]);
    $('#filter').value = state.filter = '';
    hideTip();
    return render();
  }
  const group = t.closest('[data-select-group]');
  if (group) {
    const { selectGroup: cat, mode } = group.dataset;
    for (const s of state.scan.suggestions) {
      if (s.category === cat && s.action !== 'reveal' && (mode === 'all' || s.risk === 'safe') && matches(s.title, s.path, s.detail)) state.sel.add(s.id);
    }
    return render();
  }
  const row = t.closest('.row[data-id]');
  if (row && !row.querySelector('input')) {
    return; // Dropbox rows: reveal only
  }
  if (row) {
    const id = row.dataset.id;
    state.sel.has(id) ? state.sel.delete(id) : state.sel.add(id);
    return render();
  }
  const frow = t.closest('.row[data-file]');
  if (frow && frow.querySelector('input')) {
    const p = frow.dataset.file;
    state.selLarge.has(p) ? state.selLarge.delete(p) : state.selLarge.add(p);
    return render();
  }
  const child = t.closest('.frow.drill');
  if (child) {
    const cur = state.folderStack[state.folderStack.length - 1];
    state.folderStack.push(cur.children[+child.dataset.child]);
    $('#filter').value = state.filter = '';
    return render();
  }
  const crumb = t.closest('[data-crumb]');
  if (crumb) {
    state.folderStack = state.folderStack.slice(0, +crumb.dataset.crumb + 1);
    return render();
  }
});
// Checkbox clicks bubble to the row handler; stop the native toggle so state stays the source of truth.
document.addEventListener('click', (e) => { if (e.target.matches('.row input[type=checkbox], .app-row input[type=checkbox]')) e.preventDefault(); }, true);

$('#filter').addEventListener('input', (e) => { state.filter = e.target.value.trim().toLowerCase(); render(); });
$('#scan-btn').onclick = $('#empty-scan-btn').onclick = (e) => startScan(e.altKey);
$('#cancel-btn').onclick = () => invoke('cancel_scan');
$('#clean-btn').onclick = cleanUp;
$('#clear-sel').onclick = () => { state.sel.clear(); state.selLarge.clear(); state.selDups.clear(); state.selApps.clear(); render(); };
$('#empty-trash-btn').onclick = emptyTrash;
$('#perm').onchange = renderActionBar;
$('#fda-btn').onclick = () => invoke('open_full_disk_access');

document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !document.querySelector('dialog[open]')) { state.sel.clear(); state.selLarge.clear(); state.selDups.clear(); render(); }
  if (modKey(e) && e.key === 'f') { e.preventDefault(); $('#filter').focus(); }
  if (modKey(e) && e.key === 'r') { e.preventDefault(); if (!state.scanning) startScan(); }
  if (modKey(e) && e.key === 'w') { e.preventDefault(); window.__TAURI__.window.getCurrentWindow().hide(); }
});

const modKey = (e) => (IS_MAC() ? e.metaKey : e.ctrlKey);

// The banner reflects the permission right now; a scan made before it was granted is redone in full.
function renderAccessStatus() {
  const ok = state.fullDiskAccess;
  $('#fda-status').innerHTML = ok
    ? '<span class="ok">✓ Full Disk Access is on.</span> Spacewise can measure the Trash, Mail and app data.'
    : "Full Disk Access is off. Some folders (the Trash, Mail, Safari, other apps' data) can't be measured.";
  $('#fda-btn').textContent = ok ? 'Privacy settings' : 'Turn on';
}

async function checkAccess() {
  if (!IS_MAC()) return; // only macOS hides folders behind a permission
  try {
    const ok = await invoke('full_disk_access');
    const was = !$('#fda-banner').hidden;
    $('#fda-banner').hidden = ok;
    state.fullDiskAccess = ok;
    renderAccessStatus();
    if (ok && was) toast('Full Disk Access is on. Rescan to include the Trash and app data.');
  } catch { /* older backend */ }
}

async function startScan(full = false) {
  try {
    setScanning(true);
    await invoke('start_scan', { full: !!full });
  } catch (e) {
    toast(String(e), true);
    setScanning(false);
  }
}

// settings
$('#settings-btn').onclick = () => {
  const f = $('#settings-form');
  for (const [k, v] of Object.entries(state.settings)) {
    const input = f.elements[k];
    if (!input) continue;
    if (input.type === 'checkbox') input.checked = v;
    else input.value = v;
  }
  $('#settings').returnValue = '';
  checkAccess();
  $('#settings').showModal();
};
$('#settings').addEventListener('close', async () => {
  if ($('#settings').returnValue !== 'ok') return;
  const f = $('#settings-form');
  const next = { ...state.settings };
  for (const k of Object.keys(next)) {
    const input = f.elements[k];
    if (!input) continue;
    next[k] = input.type === 'checkbox' ? input.checked : Math.max(1, Number(input.value) || next[k]);
  }
  try {
    await invoke('set_settings', { settings: next });
    const rescan = next.staleDays !== state.settings.staleDays || next.largeFileMb !== state.settings.largeFileMb || next.dropboxDays !== state.settings.dropboxDays;
    state.settings = next;
    render();
    toast(rescan ? 'Saved. Rescan to apply the new limits.' : 'Saved.');
  } catch (e) {
    toast(String(e), true);
  }
});

// ---------- duplicates ----------
const KIND = [
  ['Videos', /\.(mp4|mov|mkv|avi|m4v|webm|wmv)$/i],
  ['Images', /\.(jpe?g|png|heic|gif|tiff?|webp|psd|raw|cr2|nef|dng|svg)$/i],
  ['Audio', /\.(mp3|m4a|wav|flac|aac|ogg|aiff?)$/i],
  ['Archives & installers', /\.(zip|tar|gz|tgz|rar|7z|dmg|iso|pkg|xip|bz2|xz)$/i],
  ['Documents', /\.(pdf|docx?|xlsx?|pptx?|key|pages|numbers|txt|csv|json|md|rtf|epub)$/i],
];
const kindOf = (p) => (KIND.find(([, re]) => re.test(p)) ?? ['Other'])[0];
const dupWasted = () => (state.dups?.groups ?? []).reduce((a, g) => a + g.wasted, 0);

async function startDups() {
  try {
    state.dupProgress = { phase: 'Starting', done: 0, total: 0, elapsedMs: 0 };
    render();
    await invoke('start_duplicates');
  } catch (e) {
    state.dupProgress = null;
    toast(String(e), true);
    render();
  }
}

function dupProgressText(p) {
  const secs = Math.round(p.elapsedMs / 1000) + 's';
  if (p.phase === 'Listing files') return `Listing files · ${fmtCount(p.done)} · ${secs}`;
  if (p.phase === 'Comparing') return `Comparing ${fmtCount(p.done)} of ${fmtCount(p.total)} same-size files · ${secs}`;
  if (p.phase === 'Verifying contents') return `Verifying contents · ${fmt(p.done)} of ${fmt(p.total)} · ${secs}`;
  return p.phase + '…';
}

function renderDups() {
  const el = $('#view-dups');
  const p = state.dupProgress;
  if (p) {
    el.innerHTML = `<div class="card dup-intro"><div class="empty-title">Looking for duplicates</div>
      <div class="empty-sub" id="dup-progress">${esc(dupProgressText(p))}</div>
      <div class="progress" style="max-width:320px;margin:0 auto 18px"><div></div></div>
      <button class="btn ghost small" id="dup-cancel">Cancel</button></div>`;
    return;
  }
  const d = state.dups;
  if (!d) {
    el.innerHTML = `<div class="card dup-intro"><div class="empty-title">Find duplicate files</div>
      <div class="empty-sub">Compares the contents of your files byte for byte. Skips ~/Library, hidden folders,
        code repositories, app and photo libraries, and online-only cloud files. Nothing is removed without your approval.</div>
      <button class="btn primary" id="dup-start">Find duplicates</button></div>`;
    return;
  }
  const wasted = dupWasted();
  const groups = d.groups.filter((g) => g.files.some((f) => matches(f.path)));
  // wasted space by file type: ranked bars, one hue
  const byKind = new Map();
  for (const g of d.groups) {
    const k = kindOf(g.files[0].path);
    byKind.set(k, (byKind.get(k) ?? 0) + g.wasted);
  }
  const kinds = [...byKind.entries()].sort((a, b) => b[1] - a[1]);
  const kmax = Math.max(1, ...kinds.map((k) => k[1]));
  const LIMIT = 150;
  el.innerHTML = `
    <div class="card">
      <div class="summary">
        <div><div class="big">${fmt(wasted)}</div><div class="meta">in extra copies · ${d.groups.length} groups · ${fmtCount(d.scannedFiles)} files checked · ${ago(d.finishedAt)}</div></div>
        <div class="actions">
          <button class="btn small" id="dup-start">Search again</button>
          ${d.groups.length ? '<button class="btn small primary" id="dup-select-all">Select all extra copies</button>' : ''}
        </div>
      </div>
      ${kinds.map(([k, v]) => `<div class="rank" data-tip="${esc(`<b>${k}</b> · <b>${fmt(v)}</b> in extra copies`)}">
          <span class="rname">${k}</span><div class="meter"><div style="width:${(v / kmax) * 100}%"></div></div>
          <span class="rval">${fmt(v)}</span></div>`).join('')}
    </div>
    ${groups.length ? '' : `<div class="none">${state.filter ? 'Nothing matches the filter.' : 'No duplicates found.'}</div>`}
    ${groups.slice(0, LIMIT).map((g) => {
      const name = basename(g.files[g.keep].path);
      return `<div class="group">
        <div class="group-head"><span class="group-title">${esc(name)}</span>
          <span class="group-meta">${g.files.length} copies · ${fmt(g.size)} each · ${fmt(g.wasted)} extra</span>
          <button class="link" data-dup-select="${esc(g.id)}">Select extra copies</button></div>
        <div class="list">${g.files.map((f, i) => {
          const checked = state.selDups.has(f.path);
          const fname = basename(f.path);
          const dir = tilde(f.path.slice(0, f.path.length - fname.length - 1));
          let tag = i === g.keep
            ? '<span class="pill keep" data-tip="Suggested copy to keep: not in Downloads/Desktop, not named “copy”, oldest">Keep</span>'
            : `<span class="pill info">${ago(f.modified)}</span>`;
          if (f.inRepo) tag = '<span class="pill repo" data-tip="Inside a code repository: removing it changes that project">In repo</span>';
          if (inDropbox(f.path) && i !== g.keep) tag = '<span class="pill review" data-tip="Removing it also removes it from Dropbox">Dropbox</span>';
          return `<div class="row ${checked ? 'checked' : ''}" data-dup="${esc(f.path)}" data-gid="${esc(g.id)}">
            <input type="checkbox" ${checked ? 'checked' : ''} />
            <div><div class="title">${esc(fname)}</div><div class="path"><bdi>${esc(dir)}</bdi></div></div>
            ${tag}
            <div class="size">${fmt(g.size)}</div>
            ${revealBtn(f.path)}
          </div>`;
        }).join('')}</div></div>`;
    }).join('')}
    ${groups.length > LIMIT ? `<div class="more">Showing the ${LIMIT} groups with the most extra space. Use the filter to find others.</div>` : ''}`;
}

// ---------- apps ----------
const STALE_DAYS = 90;
async function loadApps() {
  if (state.appsLoading) return;
  state.appsLoading = true;
  try {
    state.apps = await invoke('list_apps');
  } catch (e) {
    toast(String(e), true);
  }
  state.appsLoading = false;
  render();
}

const usedLabel = (a) => {
  if (!a.lastUsed) return { text: 'No recorded use', stale: true };
  const days = Math.floor((Date.now() / 1000 - a.lastUsed) / 86400);
  return { text: days < 1 ? 'Used today' : 'Used ' + ago(a.lastUsed), stale: days >= STALE_DAYS };
};
const appIcon = (a, cls = 'app-icon') =>
  a.icon ? `<img class="${cls}" src="${a.icon}" alt="" />` : `<span class="${cls} ph">${esc(a.name.slice(0, 1))}</span>`;

function renderApps() {
  const el = $('#view-apps');
  if (!state.apps) {
    el.innerHTML = `<div class="none">${IS_MAC() ? 'Reading your Applications folder…' : 'Reading installed apps…'}</div>`;
    loadApps();
    return;
  }
  const items = state.apps.filter((a) => matches(a.name, a.bundleId, a.path));
  const total = state.apps.reduce((a, x) => a + x.bytes, 0);
  // Windows and .deb apps carry no last-used date, so "unused" only counts apps that have one.
  const tracked = state.apps.filter((a) => a.lastUsed != null || IS_MAC());
  const stale = tracked.filter((a) => usedLabel(a).stale);
  const staleBytes = stale.reduce((a, x) => a + x.bytes, 0);
  const max = Math.max(1, ...items.map((a) => a.bytes));
  el.innerHTML = `
    <div class="card">
      <div class="summary">
        <div class="stat-row">
          <div class="stat"><div class="big">${fmt(total)}</div><div class="meta">${state.apps.length} apps</div></div>
          ${tracked.length ? `<div class="stat"><div class="big">${fmt(staleBytes)}</div><div class="meta">in ${stale.length} apps not opened for ${STALE_DAYS}+ days</div></div>` : ''}
        </div>
        <div class="actions">
          <button class="btn small" id="apps-refresh">Refresh</button>
          ${stale.length ? '<button class="btn small primary" id="apps-select-stale">Select unused</button>' : ''}
        </div>
      </div>
    </div>
    <div class="list" style="margin-top:14px">${items.map((a) => {
      const u = a.lastUsed == null && !IS_MAC() ? null : usedLabel(a);
      const checked = state.selApps.has(a.path);
      const meta = [a.version && 'v' + a.version, a.source || (a.appStore && 'App Store'), IS_MAC() && a.needsAdmin && 'needs your password'].filter(Boolean).join(' · ');
      return `<div class="app-row ${checked ? 'checked' : ''}" data-app="${esc(a.path)}">
        <input type="checkbox" ${checked ? 'checked' : ''} />
        ${appIcon(a)}
        <div><div class="an">${esc(a.name)}</div><div class="am">${esc(meta || a.bundleId)}</div></div>
        ${u ? `<span class="pill ${u.stale ? 'review' : 'info'}">${esc(u.text)}</span>` : '<span></span>'}
        <div class="size">${fmt(a.bytes)}<div class="mini"><div style="width:${(a.bytes / max) * 100}%"></div></div></div>
        <button class="btn small ghost un-btn" data-uninstall="${esc(a.path)}">Uninstall…</button>
        ${a.location || IS_MAC() ? revealBtn(a.location || a.path) : '<span></span>'}
      </div>`;
    }).join('')}</div>`;
  $('#apps-refresh').onclick = () => { state.apps = null; render(); };
  const sel = $('#apps-select-stale');
  if (sel) sel.onclick = () => { stale.forEach((a) => state.selApps.add(a.path)); render(); };
}

// What uninstalling does on this OS.
function uninstallNote(a) {
  if (IS_MAC() || a.source === 'AppImage') return `Everything goes to the ${PLAT.trash}, so you can still put it back.`;
  if (PLAT.os === 'windows') return a.appStore ? 'Windows removes the app and its data.' : `The program's own uninstaller opens; follow its steps. Related folders go to the ${PLAT.trash}.`;
  return `It is removed with ${a.source || 'its package manager'}. Related folders go to the ${PLAT.trash}.`;
}
const adminNote = () => ({ macos: 'macOS will ask for your password.', windows: 'Windows may ask for permission.', linux: 'You may be asked for your password.' }[PLAT.os]);

async function uninstallOne(a) {
  const left = await invoke('app_leftovers', { path: a.path }).catch((e) => (toast(String(e), true), null));
  if (!left) return;
  $('#un-icon').src = a.icon || '';
  $('#un-icon').hidden = !a.icon;
  $('#un-title').textContent = `Uninstall ${a.name}?`;
  const leftTotal = left.reduce((x, l) => x + l.bytes, 0);
  const where = a.location || a.path;
  $('#un-sub').textContent = `${fmt(a.bytes)} app${left.length ? ` + ${left.length} related item${left.length > 1 ? 's' : ''} (${fmt(leftTotal)})` : ''}`;
  $('#un-list').innerHTML = `<label class="un-item"><input type="checkbox" checked disabled /><div><div class="uk">${esc(a.name)}${IS_MAC() ? '.app' : ''}</div><div class="up"><bdi>${esc(tilde(where))}</bdi></div></div><span class="us">${fmt(a.bytes)}</span></label>` +
    left.map((l, i) => `<label class="un-item"><input type="checkbox" data-left="${i}" ${l.defaultOn ? 'checked' : ''} />
      <div><div class="uk">${esc(l.kind)}${l.defaultOn ? '' : ' <span class="pill review">shared</span>'}</div><div class="up"><bdi>${esc(tilde(l.path))}</bdi></div></div>
      <span class="us">${fmt(l.bytes)}</span></label>`).join('');
  const notes = [uninstallNote(a)];
  if (left.length) notes.push('Related files hold settings and data; untick anything you want to keep for a reinstall.');
  if (a.appStore && IS_MAC()) notes.push('From the App Store: you can reinstall it from your purchases.');
  if (a.needsAdmin) notes.push(adminNote());
  $('#un-note').textContent = notes.join(' ');
  const dlg = $('#uninstall');
  dlg.returnValue = '';
  dlg.showModal();
  const ok = await new Promise((r) => dlg.addEventListener('close', () => r(dlg.returnValue === 'ok'), { once: true }));
  if (!ok) return;
  const chosen = [...$('#un-list').querySelectorAll('input[data-left]')].filter((c) => c.checked).map((c) => left[+c.dataset.left].path);
  const r = await invoke('uninstall_app', { path: a.path, leftovers: chosen }).catch((e) => ({ done: [], failed: [[a.path, String(e)]] }));
  afterUninstall([r], [a]);
}

async function uninstallMany(list) {
  const lefts = await Promise.all(list.map((a) => invoke('app_leftovers', { path: a.path }).catch(() => [])));
  const lines = list.map((a, i) => {
    const on = lefts[i].filter((l) => l.defaultOn);
    return [`${a.name}${on.length ? ` + ${on.length} related` : ''}`, a.bytes + on.reduce((x, l) => x + l.bytes, 0)];
  });
  const total = lines.reduce((x, l) => x + l[1], 0);
  const admin = list.some((a) => a.needsAdmin);
  if (!(await ask(`Uninstall ${list.length} app${list.length > 1 ? 's' : ''} · ${fmt(total)}?`, lines,
    `${IS_MAC() ? `Apps and their related files go to the ${PLAT.trash}.` : `Each app is uninstalled in turn; related files go to the ${PLAT.trash}.`} Shared vendor folders are kept. Use “Uninstall…” on one app to choose files.${admin ? ' ' + adminNote() : ''}`, false))) return;
  $('#clean-btn').disabled = true;
  const reports = [];
  for (let i = 0; i < list.length; i++) {
    reports.push(await invoke('uninstall_app', { path: list[i].path, leftovers: lefts[i].filter((l) => l.defaultOn).map((l) => l.path) })
      .catch((e) => ({ done: [], failed: [[list[i].path, String(e)]] })));
  }
  $('#clean-btn').disabled = false;
  afterUninstall(reports, list);
}

async function afterUninstall(reports, list) {
  const removed = list.filter((a) => reports.some((r) => r.done.includes(a.path)));
  const failed = reports.flatMap((r) => r.failed);
  // On macOS (and for AppImages) the app itself waits in the Trash; elsewhere it is gone.
  state.trashed += removed.filter((a) => IS_MAC() || a.source === 'AppImage').reduce((x, a) => x + a.bytes, 0);
  state.selApps.clear();
  state.apps = state.apps.filter((a) => !removed.includes(a));
  state.disk = await invoke('disk');
  render();
  if (failed.length) toast(`${failed[0][1]}${failed.length > 1 ? ` (+${failed.length - 1} more)` : ''}`, true);
  else toast(IS_MAC() ? `Moved ${removed.map((a) => a.name).join(', ')} to the ${PLAT.trash}.` : `Uninstalled ${removed.map((a) => a.name).join(', ')}.`);
}

// ---------- growth ----------
async function loadGrowth() {
  [state.growth, state.history] = await Promise.all([invoke('growth', { days: state.growthDays }), invoke('history_list')]);
}

const signed = (n) => (n > 0 ? '+' : n < 0 ? '−' : '±') + fmt(Math.abs(n));
const fmtDate = (t) => new Date(t * 1000).toLocaleString(undefined, { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });

function tile(label, delta, sub) {
  const arrow = delta > 0 ? '<span class="arrow up" aria-label="up">▲</span>' : delta < 0 ? '<span class="arrow down" aria-label="down">▼</span>' : '';
  return `<div class="tile"><div class="tl">${label}</div><div class="tv">${arrow}${signed(delta)}</div><div class="ts">${sub}</div></div>`;
}

function renderGrowth() {
  const el = $('#view-growth');
  const g = state.growth;
  const h = state.history;
  const seg = `<div class="segmented" role="tablist">${[1, 7, 30]
    .map((d) => `<button class="${state.growthDays === d ? 'on' : ''}" data-days="${d}">${d === 1 ? '1 day' : d + ' days'}</button>`).join('')}</div>`;

  if (!g) {
    el.innerHTML = `<div class="card dup-intro"><div class="empty-title">Tracking started</div>
      <div class="empty-sub">${h.length ? `First snapshot: ${esc(fmtDate(h[0].at))}. ` : ''}Spacewise ${state.settings.autoScanDaily ? 'scans once a day in the background' : 'records a snapshot each time you scan'}.
      Come back tomorrow to see what changed, or rescan any time.</div></div>`;
    return;
  }
  const days = (g.current.at - g.base.at) / 86400;
  const short = days < state.growthDays - 0.5;
  const span = days >= 1 ? `${Math.round(days)} day${Math.round(days) === 1 ? '' : 's'}` : `${Math.max(1, Math.round(days * 24))} h`;
  const du = g.current.diskUsed - g.base.diskUsed;
  const hd = g.current.home - g.base.home;
  const items = [...g.grew, ...g.shrank].filter((i) => matches(i.path));
  const max = Math.max(1, ...items.map((i) => Math.abs(i.delta)));

  el.innerHTML = `
    <div class="growth-head">${seg}<span class="since">Compared with ${esc(fmtDate(g.base.at))} · ${span}${short ? ' (all the history there is so far)' : ''}</span></div>
    <div class="tiles">
      ${tile('Disk used', du, `${fmt(g.base.diskUsed)} → ${fmt(g.current.diskUsed)}`)}
      ${tile('Home folder', hd, `${fmt(g.base.home)} → ${fmt(g.current.home)}`)}
      ${tile('System & apps', du - hd, 'Everything outside your home folder')}
    </div>
    <div class="charts">
      <div class="card"><div class="card-head"><span class="card-title">Disk used</span><span class="card-meta">each scan</span></div><div id="line-disk"></div></div>
      <div class="card"><div class="card-head"><span class="card-title">Home folder</span><span class="card-meta">each scan</span></div><div id="line-home"></div></div>
    </div>
    <div class="card">
      <div class="card-head"><span class="card-title">What changed</span>
        <span class="card-meta">folders that changed by 50 MB or more</span></div>
      ${items.length ? `<div class="div-head"><span></span><span class="c"><span>shrank</span><span>grew</span></span><span></span><span></span></div>` : ''}
      ${items.map((i) => {
        const w = (Math.abs(i.delta) / max) * 50;
        const tip = `<b>${esc(tilde(i.path))}</b><div class=tm>${fmt(i.before)} → <b>${fmt(i.after)}</b>${i.isNew ? ' · new, or under 25 MB before' : ''}</div>`;
        return `<div class="div-row" data-tip="${esc(tip)}">
          <span class="dname"><span class="dn"><bdi>${esc(tilde(i.path))}</bdi></span>${i.isNew ? '<span class="tag-new">new</span>' : ''}</span>
          <div class="dbar"><div class="${i.delta > 0 ? 'up' : 'down'}" style="width:calc(${w}% - 1px)"></div></div>
          <span class="dv">${signed(i.delta)}</span>
          ${revealBtn(i.path)}
        </div>`;
      }).join('') || '<div class="none" style="padding:18px 0">No folder changed by 50 MB or more.</div>'}
    </div>`;
  renderLine($('#line-disk'), h, 'diskUsed', 'var(--s1)', 'Disk used');
  renderLine($('#line-home'), h, 'home', 'var(--s1)', 'Home folder');
}

// Small multiple: one series per chart, each with its own scale, so a few GB of change is visible.
function renderLine(box, pts, key, color, name) {
  if (pts.length < 2) {
    box.innerHTML = '<div class="none" style="padding:24px 0">Appears after the second scan.</div>';
    return;
  }
  const W = box.clientWidth || 400, H = 170, L = 52, R = 14, T = 10, B = 22;
  const t0 = pts[0].at, t1 = pts[pts.length - 1].at;
  const vals = pts.map((p) => p[key]);
  let lo = Math.min(...vals), hi = Math.max(...vals);
  const pad = Math.max((hi - lo) * 0.15, 0.5e9);
  lo = Math.max(0, lo - pad); hi += pad;
  const x = (t) => L + ((t - t0) / Math.max(1, t1 - t0)) * (W - L - R);
  const y = (v) => T + (1 - (v - lo) / (hi - lo)) * (H - T - B);
  const step = niceStep((hi - lo) / 3);
  const ticks = [];
  for (let v = Math.ceil(lo / step) * step; v <= hi; v += step) ticks.push(v);
  const dateShort = (t) => new Date(t * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
  const first = pts[0], last = pts[pts.length - 1];
  const line = pts.map((p, i) => `${i ? 'L' : 'M'}${x(p.at).toFixed(1)},${y(p[key]).toFixed(1)}`).join('');
  const area = `${line}L${x(t1).toFixed(1)},${H - B}L${x(t0).toFixed(1)},${H - B}Z`;
  const gid = 'g-' + key;
  box.innerHTML = `<svg class="line-chart" viewBox="0 0 ${W} ${H}" width="${W}" height="${H}" role="img"
      aria-label="${esc(name)} over time: ${fmt(first[key])} on ${dateShort(first.at)}, ${fmt(last[key])} now">
    <defs><linearGradient id="${gid}" x1="0" x2="0" y1="0" y2="1">
      <stop offset="0" stop-color="${color}" stop-opacity=".22"/><stop offset="1" stop-color="${color}" stop-opacity="0"/></linearGradient></defs>
    ${ticks.map((v) => `<line class="grid" x1="${L}" x2="${W - R}" y1="${y(v)}" y2="${y(v)}"/><text x="${L - 8}" y="${y(v) + 4}" text-anchor="end">${fmt(v)}</text>`).join('')}
    <text x="${L}" y="${H - 5}">${dateShort(t0)}</text><text x="${W - R}" y="${H - 5}" text-anchor="end">${dateShort(t1)}</text>
    <path d="${area}" fill="url(#${gid})"/>
    <path class="series" stroke="${color}" d="${line}"/>
    <circle cx="${x(t1)}" cy="${y(last[key])}" r="4" fill="${color}" class="dot"/>
    <g class="cross-g" style="display:none"><line class="cross" y1="${T}" y2="${H - B}"/><circle r="4.5" fill="${color}" class="dot"/></g>
    <rect x="${L}" y="${T}" width="${W - L - R}" height="${H - T - B}" fill="transparent" class="hover-area"/>
  </svg>`;
  const svg = box.querySelector('svg');
  const cross = svg.querySelector('.cross-g');
  const hit = svg.querySelector('.hover-area');
  hit.addEventListener('mousemove', (e) => {
    const r = svg.getBoundingClientRect();
    const mx = ((e.clientX - r.left) / r.width) * W;
    let best = 0;
    pts.forEach((p, i) => { if (Math.abs(x(p.at) - mx) < Math.abs(x(pts[best].at) - mx)) best = i; });
    const p = pts[best];
    cross.style.display = '';
    const ln = cross.querySelector('line');
    ln.setAttribute('x1', x(p.at)); ln.setAttribute('x2', x(p.at));
    const c = cross.querySelector('circle');
    c.setAttribute('cx', x(p.at)); c.setAttribute('cy', y(p[key]));
    const prev = best > 0 ? pts[best - 1] : null;
    hit.dataset.tip = `<b>${esc(fmtDate(p.at))}</b><div>${esc(name)} <b>${fmt(p[key])}</b>${prev ? ` <span class=tm>(${signed(p[key] - prev[key])} vs previous scan)</span>` : ''}</div>`;
  });
  hit.addEventListener('mouseleave', () => { cross.style.display = 'none'; });
}

function niceStep(raw) {
  const p = Math.pow(10, Math.floor(Math.log10(raw)));
  const n = raw / p;
  return (n < 1.5 ? 1 : n < 3 ? 2 : n < 7 ? 5 : 10) * p;
}

// ---------- hover tooltip ----------
const tip = $('#tip');
function hideTip() { tip.hidden = true; }
document.addEventListener('mousemove', (e) => {
  const el = e.target.closest('[data-tip]');
  if (!el) return hideTip();
  if (tip.dataset.src !== el.dataset.tip) { tip.innerHTML = el.dataset.tip; tip.dataset.src = el.dataset.tip; }
  tip.hidden = false;
  const r = tip.getBoundingClientRect();
  let x = e.clientX + 14, y = e.clientY + 16;
  if (x + r.width > innerWidth - 8) x = e.clientX - r.width - 14;
  if (y + r.height > innerHeight - 8) y = e.clientY - r.height - 12;
  tip.style.left = x + 'px';
  tip.style.top = y + 'px';
});
document.addEventListener('mouseleave', hideTip);
let resizeTimer;
addEventListener('resize', () => { clearTimeout(resizeTimer); resizeTimer = setTimeout(render, 80); });

// ---------- boot ----------
// Static text that differs per OS.
function applyPlatform() {
  document.body.classList.add('platform-' + PLAT.os);
  CATEGORY.trash = PLAT.trash;
  $('#empty-trash-btn').textContent = `Empty ${PLAT.trash}`;
  $('#un-ok').textContent = IS_MAC() ? `Move to ${PLAT.trash}` : 'Uninstall';
  const login = document.querySelector('input[name=launchAtLogin]');
  if (login) login.parentElement.lastChild.textContent = IS_MAC() ? ' Open at login (menu bar only)' : ' Open at login (tray only)';
  if (!IS_MAC()) {
    document.querySelector('.fda').hidden = true;
    $('#fda-banner').hidden = true;
  }
}
(async () => {
  PLAT = await invoke('platform_info').catch(() => PLAT);
  applyPlatform();
  [state.settings, state.disk, state.scan, state.dups] = await Promise.all([invoke('get_settings'), invoke('disk'), invoke('last_scan'), invoke('last_duplicates')]);
  await loadGrowth();
  render();

  await listen('disk', (e) => { state.disk = e.payload; renderDisk(); });
  await listen('scan-progress', (e) => {
    if (!state.scanning) setScanning(true);
    const p = e.payload;
    $('#scan-progress').textContent = `${fmtCount(p.files)} files · ${fmt(p.bytes)} · ${Math.round(p.elapsedMs / 1000)}s`;
    updateScanView(p);
  });
  await listen('scan-done', async (e) => {
    checkAccess();
    await loadGrowth();
    state.scan = e.payload;
    state.sel.clear();
    state.selLarge.clear();
    state.folderStack = [];
    setScanning(false);
    render();
    const p = e.payload;
    toast(p.updatedUnits != null
      ? `Updated ${p.updatedUnits} changed folder${p.updatedUnits === 1 ? '' : 's'} in ${(p.durationMs / 1000).toFixed(1)}s · ${fmt(reclaimable())} can be freed.`
      : `Full scan finished · ${fmt(reclaimable())} can be freed.`);
  });
  checkAccess();
  window.addEventListener('focus', checkAccess);
  $('#fda-banner-btn').onclick = () => {
    invoke('open_full_disk_access');
    toast('Turn on Spacewise in the list, then come back. The next scan reads everything again.');
  };

  await listen('trash-progress', (e) => {
    if (!state.trashProgress) return; // a late event after the command returned
    state.trashProgress = e.payload;
    showTrashProgress(e.payload);
  });

  await listen('scan-cancelled', () => { setScanning(false); toast('Scan cancelled.'); });

  await listen('dups-progress', (e) => {
    state.dupProgress = e.payload;
    const el = document.getElementById('dup-progress');
    if (el) el.textContent = dupProgressText(e.payload);
    else if (state.tab === 'dups') render();
  });
  await listen('dups-done', (e) => {
    state.dupProgress = null;
    state.dups = e.payload;
    state.selDups.clear();
    render();
    toast(`Found ${fmt(dupWasted())} in extra copies.`);
  });
  await listen('dups-cancelled', () => { state.dupProgress = null; render(); toast('Duplicate search cancelled.'); });

  setInterval(renderScanMeta, 30_000);
})();
