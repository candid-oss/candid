// 三份样张共用：图标（对应 SF Symbols）、Candid 标、版本切换。内容全部是合成数据。
const P = {
  mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>', // mic
  wave: '<path d="M4 10v4M8 6v12M12 9v6M16 4v16M20 10v4"/>', // waveform
  rec: '<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="3.8" fill="currentColor" stroke="none"/>', // record.circle
  shot: '<path d="M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16"/><rect x="8" y="8.5" width="8" height="7" rx="1"/>', // viewfinder
  note: '<path d="M11 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5"/><path d="M17.5 3.5a2.1 2.1 0 0 1 3 3L12 15l-4 1 1-4z"/>', // square.and.pencil
  pause: '<path d="M9 5.5v13M15 5.5v13" stroke-width="2.2"/>',
  play: '<path d="M7.5 4.8v14.4L19 12z" fill="currentColor"/>',
  stop: '<rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="currentColor" stroke="none"/>',
  cal: '<rect x="3.5" y="5" width="17" height="15" rx="2.5"/><path d="M3.5 10h17M8 3v4M16 3v4"/>',
  reply: '<path d="M20 12a8 8 0 0 1-11.6 7.1L4 20l1-4A8 8 0 1 1 20 12z"/>',
  chev: '<path d="M9.5 5.5l6.5 6.5-6.5 6.5"/>',
  back: '<path d="M14.5 5.5L8 12l6.5 6.5"/>',
  down: '<path d="M6 9.5l6 6 6-6"/>',
  x: '<path d="M7 7l10 10M17 7L7 17"/>',
  gear: '<circle cx="12" cy="12" r="3"/><path d="M12 3v2.6M12 18.4V21M3 12h2.6M18.4 12H21M5.6 5.6l1.9 1.9M16.5 16.5l1.9 1.9M5.6 18.4l1.9-1.9M16.5 7.5l1.9-1.9"/>',
  up: '<path d="M12 19V5.5M6.5 11L12 5.5 17.5 11"/>',
  more: '<circle cx="6" cy="12" r="1.4" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none"/><circle cx="18" cy="12" r="1.4" fill="currentColor" stroke="none"/>',
  search: '<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>',
  doc: '<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5M9 13h6M9 17h4"/>',
  photo: '<rect x="3.5" y="5" width="17" height="14" rx="2.5"/><circle cx="9" cy="10" r="1.6"/><path d="M20 16l-5-5-8 8"/>',
  dl: '<path d="M12 4v11M7 10.5l5 5 5-5M5 20h14"/>',
  pencil: '<path d="M16.5 4.5a2.1 2.1 0 0 1 3 3L8 19l-4 1 1-4z"/>',
  trash: '<path d="M4.5 7h15M10 7V4.5h4V7M6.5 7l1 13h9l1-13"/>',
  warn: '<path d="M12 4.5l8.5 15h-17z"/><path d="M12 10.5v4M12 17.3v.1"/>',
  open: '<rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M10 14l6-6M11 8h5v5"/>',
  people: '<circle cx="9" cy="8.5" r="3.2"/><path d="M3.5 19a5.5 5.5 0 0 1 11 0"/><circle cx="16.5" cy="9.5" r="2.5"/><path d="M15.5 14.2A4.5 4.5 0 0 1 20.5 19"/>',
  clock: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
  spark: '<path d="M12 3.5l1.7 5L19 10.2l-5.3 1.7L12 17l-1.7-5.1L5 10.2l5.3-1.7z"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7"/>',
  text: '<path d="M4 6h16M4 10.5h16M4 15h10M4 19.5h7"/>', // text.alignleft
  finder: '<path d="M4 7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z"/>',
  bolt: '<path d="M13 3L5 13.5h6L10 21l8-10.5h-6z"/>',
  lock: '<rect x="5" y="10.5" width="14" height="10" rx="2"/><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5"/>',
};
const ico = (n, s = 15, sw) => `<svg class="i" viewBox="0 0 24 24" style="width:${s}px;height:${s}px${sw ? `;stroke-width:${sw}` : ''}">${P[n]}</svg>`;

// Candid 标：开口的 c，开口处一个点（CandidMark.swift 的同一几何）。
// dot: rec 珊瑚点 · idle 灰点 · pause 两条竖线 · alert 琥珀空心环 · none 不画
function mark(dot = 'idle', size = 18, color = 'currentColor') {
  const d = {
    rec: '<circle cx="15" cy="9" r="2.4" fill="#ff6b4a"/>',
    idle: '<circle cx="15" cy="9" r="2.2" fill="var(--t3)"/>',
    pause: '<path d="M14 7.2v3.6M16.2 7.2v3.6" stroke="var(--t2)" stroke-width="1.3" stroke-linecap="round"/>',
    alert: '<circle cx="15" cy="9" r="2.3" fill="none" stroke="#e08a00" stroke-width="1.4"/>',
    none: '',
  }[dot];
  return `<svg viewBox="0 0 18 18" style="width:${size}px;height:${size}px;display:block;flex:none"><path d="M12.73 5.71A5.6 5.6 0 1 0 12.73 12.29" fill="none" stroke="${color}" stroke-width="2.1" stroke-linecap="round"/>${d}</svg>`;
}

// 合成应用图标（字母块，不用真实商标）
const APPS = { 腾讯会议: ['#3d8bfd', '#1663e0', '会'], 微信: ['#3fd16a', '#1aa34a', '微'], Figma: ['#a77bff', '#7444e0', 'F'], Chrome: ['#f4c542', '#e08a1e', 'C'], 邮件: ['#5aa9ff', '#2d7ff0', '✉'], Xcode: ['#3d8bfd', '#1663e0', '⌘'], 备忘录: ['#ffd84d', '#f2b51c', '备'] };
const appIcon = (a, sz = 18) => `<span class="app" style="width:${sz}px;height:${sz}px;font-size:${Math.round(sz * .5)}px;background:linear-gradient(180deg,${APPS[a][0]},${APPS[a][1]})">${APPS[a][2]}</span>`;

// 说话人：中性灰阶区分，不用彩虹色
const PEOPLE = { 我: '#6e6e73', 林舟: '#3a3a3c', 周夏: '#9a9aa0' };
const av = (n, sz = 18) => `<span class="av" style="width:${sz}px;height:${sz}px;background:${PEOPLE[n] || '#8e8e93'};font-size:${Math.round(sz * .5)}px">${n.slice(-1)}</span>`;

const store = {
  get(k) { try { return localStorage.getItem(k); } catch (e) { return null; } },
  set(k, v) { try { localStorage.setItem(k, v); } catch (e) {} },
};

// 页面骨架：版本切换 + 明暗 +（可选）放大。versions: [{id, name, why, beyond?:{solves, costs}}]
function setupPage({ key, title, versions, render, zoom = false }) {
  const meta = document.querySelector('.meta');
  const why = document.querySelector('.why');
  let v = store.get(key + ':v') || versions[0].id;
  if (!versions.some(x => x.id === v)) v = versions[0].id;
  let theme = store.get(key + ':theme') || 'auto';
  let z = store.get(key + ':zoom') === '2';
  meta.innerHTML = `<h1>${title}</h1>
    <div class="seg" id="vseg">${versions.map(x => `<button data-v="${x.id}">${x.name}</button>`).join('')}</div>
    <span class="sp"></span>
    ${zoom ? '<div class="seg" id="zseg"><button data-z="1">实际大小</button><button data-z="2">放大 2 倍</button></div>' : ''}
    <div class="seg" id="tseg"><button data-t="auto">跟随系统</button><button data-t="light">浅色</button><button data-t="dark">深色</button></div>`;
  const apply = () => {
    if (theme === 'auto') document.documentElement.removeAttribute('data-theme'); else document.documentElement.setAttribute('data-theme', theme);
    document.querySelectorAll('#vseg button').forEach(b => b.classList.toggle('on', b.dataset.v === v));
    document.querySelectorAll('#tseg button').forEach(b => b.classList.toggle('on', b.dataset.t === theme));
    document.querySelectorAll('#zseg button').forEach(b => b.classList.toggle('on', (b.dataset.z === '2') === z));
    document.body.classList.toggle('zoom2', z);
    const cur = versions.find(x => x.id === v);
    why.innerHTML = `<div>${cur.beyond ? '<span class="beyond">超出你提的范围</span>' : ''}<b>${cur.name}</b>：${cur.why}</div>` +
      (cur.beyond ? `<div class="sub">解决：${cur.beyond.solves}</div><div class="sub">代价：${cur.beyond.costs}</div>` : '');
    render(v);
  };
  meta.addEventListener('click', e => {
    const b = e.target.closest('button'); if (!b) return;
    if (b.dataset.v) { v = b.dataset.v; store.set(key + ':v', v); }
    if (b.dataset.t) { theme = b.dataset.t; store.set(key + ':theme', theme); }
    if (b.dataset.z) { z = b.dataset.z === '2'; store.set(key + ':zoom', z ? '2' : '1'); }
    apply();
  });
  apply();
}

// 一格桌面：w×h 为真实点数；放大时外框跟着变大
function cell(label, spec, w, h, inner, extra = '') {
  const z = document.body.classList.contains('zoom2') ? 2 : 1;
  return `<div class="cell"><div class="lab"><b>${label}</b><span class="spec">${spec || ''}</span></div>
    <div class="desk" style="width:${w * z}px;height:${h * z}px${extra}"><div class="desk-inner" style="position:absolute;left:0;top:0;width:${w}px;height:${h}px">${inner}</div></div></div>`;
}
