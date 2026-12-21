// Read-only share viewer. Mirrors the editor's sidebar, canvas chrome and properties panel.
// Its one write is leaving a comment (COMMENT_ADD), which the server checks and stamps with the viewer's name.
const D = JSON.parse(document.getElementById('data').textContent), PAGES = D.pages;
const $ = q => document.querySelector(q), stage = $('#stage'), app = $('#app'), body = document.body;
const esc = v => String(v).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const num = v => { const n = Math.round(v * 100) / 100; return Object.is(n, -0) ? 0 : n; };
const ic = (name, cls = '') => `<span class="ic ${cls}">${D.icons[name] || ''}</span>`;
document.querySelectorAll('.ic[data-i]').forEach(e => e.innerHTML = D.icons[e.dataset.i] || '');

let pi = 0, s = 1, tx = 0, ty = 0, sel = null, hov = null, tool = 'select', space = false;
const { COMMENT_ADD, COMMENT_RESULT, FILE_EDIT, FILE_EDIT_BATCH } = D.msg;
let stale = false, nodes = [], byId = {}, kids = {}, labels = [], open = new Set(), comments = D.comments, pop = null, sock = null;

// ---- view ----
const key = 'share-view' + location.pathname;
function save() { try { sessionStorage.setItem(key, JSON.stringify({ pi, s, tx, ty, sel, open: [...open], left: !app.classList.contains('no-left') })) } catch (e) {} }
function apply() { const w = $('#world-' + pi); if (w) w.style.transform = `translate(${tx}px,${ty}px) scale(${s})`; $('#pct').textContent = Math.round(s * 100) + '%'; overlay(); save(); }
const scr = n => ({ l: n.x * s + tx, t: n.y * s + ty, w: n.w * s, h: n.h * s });
function place(el, n) { if (!n) { el.style.display = 'none'; return } const r = scr(n); Object.assign(el.style, { display: 'block', left: r.l + 'px', top: r.t + 'px', width: r.w + 'px', height: r.h + 'px' }); }
const mode = v => v == null || typeof v === 'string' && v.trim() !== '100%' && isNaN(parseFloat(v)) ? 'Fit' : String(v).trim() === '100%' ? 'Fill' : 'Fixed';
function overlay() {
  for (const [el, n] of labels) { const r = scr(n); Object.assign(el.style, { left: r.l + 'px', top: (r.t - 25) + 'px', maxWidth: Math.max(r.w, 30) + 'px' }); el.classList.toggle('on', sel === n.id); }
  const n = byId[sel]; place($('#sel'), n); place($('#hover'), hov && hov !== sel ? byId[hov] : null);
  if (n) { const w = k => mode(n.styles[k]) === 'Fixed' ? '' : mode(n.styles[k]) + ' '; $('#badge').textContent = `${w('width')}${num(n.w)} × ${w('height')}${num(n.h)}`; }
  pins(); placePop();
}
function zoomTo(ns, cx, cy) { ns = Math.min(256, Math.max(.02, ns)); tx = cx - (cx - tx) * ns / s; ty = cy - (cy - ty) * ns / s; s = ns; apply(); }
const mid = () => { const r = stage.getBoundingClientRect(); return [r.width / 2, r.height / 2]; };
function fit() {
  const rs = nodes.filter(n => !n.parent), r = stage.getBoundingClientRect(), pad = 64;
  if (!rs.length) { s = 1; tx = ty = pad; return apply(); }
  const x = Math.min(...rs.map(n => n.x)), y = Math.min(...rs.map(n => n.y)), w = Math.max(...rs.map(n => n.x + n.w)) - x, h = Math.max(...rs.map(n => n.y + n.h)) - y;
  s = Math.min(1, Math.max(.02, Math.min((r.width - pad * 2) / w, (r.height - pad * 2) / h)));
  tx = (r.width - w * s) / 2 - x * s; ty = (r.height - h * s) / 2 - y * s; apply();
}
function hit(cx, cy) { const r = stage.getBoundingClientRect(), x = (cx - r.left - tx) / s, y = (cy - r.top - ty) / s; for (let i = nodes.length - 1; i >= 0; i--) { const n = nodes[i]; if (x >= n.x && y >= n.y && x <= n.x + n.w && y <= n.y + n.h) return n.id } return null; }

// ---- sidebar ----
function pagesList() {
  $('#pages').innerHTML = $('#pages-toggle').getAttribute('aria-expanded') === 'false' ? '' : PAGES.map((p, i) => `<button class="row page-row${i === pi ? ' on' : ''}" data-p="${i}">${ic('file')}<span class="name">${esc(p.label)}</span>${ic('mk-check', 'tick')}</button>`).join('');
}
function tree() {
  const row = (n, depth) => {
    const has = (kids[n.id] || []).length, isOpen = open.has(n.id), inside = sel && n.id !== sel && within(n.id, sel);
        return `<div class="row${sel === n.id ? ' on' : inside ? ' inside' : ''}" role="treeitem" data-id="${esc(n.id)}" style="padding-left:${6 + depth * 16}px"${has ? ` aria-expanded="${isOpen}"` : ''}><span class="caret">${has ? ic(isOpen ? 'mk-caret-down' : 'mk-caret-right', 'chev') : ''}</span><span class="kind${n.kind === 'component' || n.kind === 'diamond' ? ' linked' : ''}">${ic(n.kind)}</span><span class="name">${esc(n.label)}</span>${n.locked ? `<span class="lockmark">${ic('mk-lock')}</span>` : ''}</div>`
      + (has && isOpen ? kids[n.id].map(c => row(byId[c], depth + 1)).join('') : '');
  };
  $('#tree').innerHTML = nodes.filter(n => !n.parent).map(n => row(n, 0)).join('');
}
// Is `id` inside `anc` (or `anc` itself)?
function within(id, anc) { for (let n = byId[id]; n; n = byId[n.parent]) if (n.id === anc) return true; return false; }

// ---- properties (props.rs, read-only) ----
const field = (p, v, end, sw) => `<div class="f">${sw ? `<span class="sw" style="background:${esc(sw)}"></span>` : p ? (p.startsWith('<') ? p : `<span class="p">${p}</span>`) : ''}<span class="v" title="${esc(v)}">${esc(v)}</span>${end ? `<span class="end">${esc(end)}</span>` : ''}</div>`;
const sec = (title, inner, action = '') => `<div class="sec"><div class="sec-title">${title}${action}</div>${inner}</div>`;
const r = (...xs) => `<div class="r">${xs.join('')}</div>`;
const check = (label, on) => `<div class="check"><span class="box16${on ? ' on' : ''}">${on ? ic('mk-check') : ''}</span>${label}</div>`;
const color = v => /^#?[0-9a-f]{3,8}$/i.test(v) ? v.replace('#', '').toUpperCase() : v;
const alpha = v => { const m = /^#?[0-9a-f]{8}$/i.test(v) && v.replace('#', '').slice(6); return m ? Math.round(parseInt(m, 16) / 2.55) + '%' : '100%'; };
const px = v => v == null ? 0 : typeof v === 'number' ? num(v) : String(v).replace(/px$/, '');
const WEIGHT = { 100: 'Thin', 200: 'Extra Light', 300: 'Light', 400: 'Regular', 500: 'Medium', 600: 'Semibold', 700: 'Bold', 800: 'Extra Bold', 900: 'Black' };
const fillKind = v => /radial-gradient/.test(v) ? 'Radial' : /gradient/.test(v) ? 'Linear' : /url\(/.test(v) ? 'Image' : 'Solid';
function props() {
  if (tool === 'comment') return commentList();
  const n = byId[sel], el = $('#props');
  if (!n) { const bg = PAGES[pi]?.bg || '#282828'; el.innerHTML = sec('Page', field('', color(bg), '100%', bg)); return; }
  const st = n.styles || {}, rs = n.resolved || {}, text = n.kind === 'mk-layer-text', flex = st.display === 'flex', root = !n.parent;
  const size = k => mode(st[k]) === 'Fixed' ? num(n[k[0]]) : mode(st[k]);
  const clip = !text && (st.overflow === 'hidden' || (root && st.overflow == null));
  let h = sec('Layout', r(field('X', num(n.rx)), field('Y', num(n.ry)), field(ic('angle', 'p'), (parseFloat(st.rotate) || 0) + '°'))
    + r(field('W', size('width')), field('H', size('height')))
    + (root ? '' : check('Absolute position', st.position === 'absolute'))
    + (!flex && !text ? check('Clip content', clip) : ''));
  if (flex) {
    const col = st.flexDirection === 'column', idx = v => v === 'center' ? 1 : v === 'flex-end' || v === 'end' ? 2 : 0;
    const [m, c] = [idx(st.justifyContent), idx(st.alignItems)], [gx, gy] = col ? [c, m] : [m, c];
    const grid = `<div class="grid3">${[0, 1, 2].flatMap(y => [0, 1, 2].map(x => `<span>${x === gx && y === gy ? '<b>Aa</b>' : '<i></i>'}</span>`)).join('')}</div>`;
    const pad = String(st.padding ?? 0).trim().split(/\s+/).map(px), [pt, pr] = [pad[0], pad[1] ?? pad[0]];
    h += sec('Flex', `<div class="r">${grid}<div style="display:flex;flex-direction:column;gap:8px">`
      + `<div class="seg"><span class="${col ? 'on' : ''}">${ic('arrow-down')}</span><span class="${col ? '' : 'on'}">${ic('arrow-right')}</span></div>${field(ic('columns-3', 'p'), px(st.gap))}</div></div>`
      + r(field(ic('mk-pad-x', 'p'), st.paddingLeft ?? pr), field(ic('mk-pad-y', 'p'), st.paddingTop ?? pt)) + (text ? '' : check('Clip content', clip)));
  }
  if (!text) { const rad = px(st.borderRadius), max = Math.min(n.w, n.h) / 2 || 1; h += sec('Radius', r(`<div class="track" style="flex:1.6;align-self:center"><i style="width:${Math.min(100, (parseFloat(rad) || 0) / max * 100)}%"></i></div>`, field('', rad))); }
  if (text) {
    const ta = { center: 'center', right: 'end', end: 'end' }[st.textAlign] || 'start';
    h += sec('Typography', r(field('Size', px(st.fontSize ?? 16)), `<span class="pill" style="flex:.8">${WEIGHT[st.fontWeight ?? 400] || st.fontWeight}</span>`)
      + (st.fontFamily ? field('', st.fontFamily) : '')
      + r(field('Line', st.lineHeight ?? 'Auto'), field('Spacing', st.letterSpacing ?? 0))
      + `<div class="aligns">${Object.entries({ start: 'text-align-start', center: 'text-align-center', end: 'text-align-end' }).map(([a, icon]) => `<span class="${a === ta ? 'on' : ''}">${ic(icon)}</span>`).join('')}</div>`);
  }
  h += sec('Blending', r(field(ic('mk-checker', 'p'), Math.round((st.opacity ?? 1) * 100) + '%'), field(ic('droplet', 'p'), cap(st.mixBlendMode || 'normal'))));
  const fill = text ? st.color : st.background ?? st.backgroundImage;
  if (fill != null) { const sw = text ? rs.color : rs.background ?? rs.backgroundImage; h += sec('Fill', (text ? '' : `<span class="pill" style="align-self:flex-start">${fillKind(fill)}</span>`) + field('', color(fill), alpha(sw || ''), sw || fill)); }
  for (const [k, t] of [['border', 'Border'], ['outline', 'Outline'], ['boxShadow', 'Shadow']]) if (st[k]) h += sec(t, field('', st[k]));
  const used = {};
  for (const m of nodes) if (within(m.id, n.id)) for (const k of ['background', 'color']) { const v = m.styles?.[k]; if (typeof v === 'string' && !/gradient|url\(/.test(v)) (used[v] ??= { n: 0, sw: m.resolved?.[k] || v }).n++; }
  const cols = Object.entries(used);
  if (cols.length) h += sec('Selection colors', cols.map(([v, u]) => r(field('', color(v), alpha(u.sw), u.sw), `<span class="pill" style="flex:none;background:none;color:var(--muted)">${u.n}</span>`)).join(''));
  el.innerHTML = h;
}
const cap = v => v.charAt(0).toUpperCase() + v.slice(1).replace(/-/g, ' ');

// ---- selection ----
function select(id, reveal) {
  sel = id && byId[id] ? id : null; body.classList.toggle('has-sel', !!sel);
  if (sel) for (let n = byId[byId[sel].parent]; n; n = byId[n.parent]) open.add(n.id);
  tree(); props(); overlay(); save();
  if (sel && reveal) {
    const q = scr(byId[sel]), b = stage.getBoundingClientRect();
    if (q.l + q.w < 0 || q.l > b.width || q.t + q.h < 0 || q.t > b.height) { tx += b.width / 2 - (q.l + q.w / 2); ty += b.height / 2 - (q.t + q.h / 2); apply(); }
  }
  document.querySelector(`.row[data-id="${CSS.escape(sel || '')}"]`)?.scrollIntoView({ block: 'nearest' });
}
function showPage(i, view) {
  pi = i; const p = PAGES[i];
  document.querySelectorAll('.world').forEach((w, k) => w.hidden = k !== i);
  stage.style.background = p ? p.bg : '';
  nodes = p ? p.nodes : []; byId = Object.fromEntries(nodes.map(n => [n.id, n])); kids = {};
  for (const n of nodes) if (n.parent) (kids[n.parent] ??= []).push(n.id);
  open = new Set(view?.open ?? nodes.filter(n => !n.parent).map(n => n.id));
  $('#labels').innerHTML = '';
  labels = nodes.filter(n => !n.parent && n.kind !== 'mk-layer-text').map(n => { const el = document.createElement('div'); el.className = 'flabel'; el.textContent = n.label; el.onclick = () => select(n.id); $('#labels').append(el); return [el, n]; });
  pagesList(); hov = null; pop = null;
  if (view) { s = view.s; tx = view.tx; ty = view.ty; } else fit();
  select(view?.sel); apply();
  if (!PAGES.length) stage.insertAdjacentHTML('beforeend', '<div class="empty">Nothing to show</div>');
}

// ---- input ----
function setTool(t) {
  tool = t; for (const k of ['select', 'hand', 'comment']) $('#t-' + k).classList.toggle('on', t === k);
  stage.classList.toggle('hand', t === 'hand'); stage.classList.toggle('comment', t === 'comment');
  if (t !== 'comment' && pop?.kind === 'new') closePop();
  props();
}
$('#tree').onclick = e => {
  const row = e.target.closest('.row'); if (!row) return; const id = row.dataset.id;
  if (e.target.closest('.caret') && kids[id]) { open.has(id) ? open.delete(id) : open.add(id); tree(); save(); return; }
  select(id, true);
};
$('#tree').onpointerover = e => { const row = e.target.closest('.row'); hov = row ? row.dataset.id : null; overlay(); };
$('#tree').onpointerleave = () => { hov = null; overlay(); };
$('#pages').onclick = e => { const b = e.target.closest('[data-p]'); if (b) showPage(+b.dataset.p); };
$('#pages-toggle').onclick = () => { const b = $('#pages-toggle'), o = b.getAttribute('aria-expanded') === 'true'; b.setAttribute('aria-expanded', !o); b.querySelector('.ic').innerHTML = D.icons[o ? 'mk-caret-right' : 'mk-caret-down']; pagesList(); };
const sidebar = on => { app.classList.toggle('no-left', !on); save(); };
$('#collapse').onclick = () => sidebar(false); $('#expand').onclick = () => sidebar(true);
$('#t-select').onclick = () => setTool('select'); $('#t-hand').onclick = () => setTool('hand'); $('#t-comment').onclick = () => setTool('comment');
// A hosted snapshot has no socket to send comments through.
if (!D.live) for (const e of [$('#t-comment'), $('.tools .tsep')]) e.style.display = 'none';
const menu = $('#zoom-menu');
$('#zoom').onclick = e => { e.stopPropagation(); menu.hidden = !menu.hidden; };
menu.onclick = e => { const z = e.target.closest('[data-z]')?.dataset.z; menu.hidden = true; if (z === 'in') zoomTo(s * 1.25, ...mid()); else if (z === 'out') zoomTo(s / 1.25, ...mid()); else if (z === 'fit') fit(); else if (z) zoomTo(+z, ...mid()); };
addEventListener('click', e => { if (!e.target.closest('#zoom-menu')) menu.hidden = true; });
let drag = null;
stage.addEventListener('pointerdown', e => { if (e.target.closest('.flabel,.pin,.pop')) return; drag = { x: e.clientX, y: e.clientY, moved: false, pan: tool === 'hand' || space || e.button === 1 || e.pointerType === 'touch' }; if (drag.pan) { stage.classList.add('panning'); stage.setPointerCapture(e.pointerId); } });
stage.addEventListener('pointermove', e => {
  if (drag) { const dx = e.clientX - drag.x, dy = e.clientY - drag.y; if (Math.abs(dx) + Math.abs(dy) > 3) drag.moved = true; if (drag.pan) { tx += dx; ty += dy; drag.x = e.clientX; drag.y = e.clientY; apply(); } return; }
  if (tool === 'select') { const h = hit(e.clientX, e.clientY); if (h !== hov) { hov = h; overlay(); } }
});
stage.addEventListener('pointerup', e => {
  if (drag && !drag.moved && e.button !== 1 && !space && !drag.pan) {
    if (tool === 'select') select(hit(e.clientX, e.clientY));
    else if (tool === 'comment') { const b = stage.getBoundingClientRect(); newComment((e.clientX - b.left - tx) / s, (e.clientY - b.top - ty) / s, hit(e.clientX, e.clientY)); }
  }
  drag = null; stage.classList.remove('panning');
});
stage.addEventListener('pointerleave', () => { if (hov) { hov = null; overlay(); } });
stage.addEventListener('wheel', e => { e.preventDefault(); const b = stage.getBoundingClientRect(); if (e.ctrlKey || e.metaKey) zoomTo(s * Math.exp(-e.deltaY * .01), e.clientX - b.left, e.clientY - b.top); else { tx -= e.shiftKey && !e.deltaX ? e.deltaY : e.deltaX; ty -= e.shiftKey && !e.deltaX ? 0 : e.deltaY; apply(); } }, { passive: false });
addEventListener('keydown', e => {
  if (e.target.closest?.('input,textarea')) { if (e.key === 'Escape') closePop(); return; }
  if (e.key === 'Escape' && pop) return closePop();
  if ((e.key === 'c' || e.key === 'C') && D.live) setTool('comment');
  else if (e.code === 'Space') { space = true; stage.classList.add('hand'); if (e.target === body) e.preventDefault(); }
  else if (e.key === 'v' || e.key === 'V') setTool('select'); else if (e.key === 'h' || e.key === 'H') setTool('hand');
  else if (e.key === 'Escape') { menu.hidden = true; select(sel && byId[sel].parent || null); }
  else if (e.key === '!' || (e.shiftKey && e.code === 'Digit1')) fit();
  else if (e.key === '=' || e.key === '+') zoomTo(s * 1.25, ...mid()); else if (e.key === '-') zoomTo(s / 1.25, ...mid());
});
addEventListener('keyup', e => { if (e.code === 'Space') { space = false; stage.classList.toggle('hand', tool === 'hand'); } });
addEventListener('resize', overlay);


// ---- comments (app/comments.rs) ----
const NAME = 'marker-share-name';
const getName = () => { try { return localStorage.getItem(NAME) || ''; } catch (e) { return ''; } };
const setName = v => { try { localStorage.setItem(NAME, v); } catch (e) {} };
// Numbered across the whole file, oldest first, like the editor; resolved ones are hidden but keep their slot.
const numbered = () => comments.map((c, i) => [c, i + 1]).filter(([c]) => c.resolved !== true && c.page === PAGES[pi]?.id);
const at = c => { const n = c.node && byId[c.node]; return [(n ? n.x : 0) + (+c.x || 0), (n ? n.y : 0) + (+c.y || 0)]; };
function ago(t) { const d = Math.max(0, Date.now() / 1000 - t); return d < 60 ? 'Just now' : d < 3600 ? Math.floor(d / 60) + 'm ago' : d < 86400 ? Math.floor(d / 3600) + 'h ago' : Math.floor(d / 86400) + 'd ago'; }
function pins() {
  $('#pins').innerHTML = numbered().map(([c, n]) => { const [x, y] = at(c); return `<button class="pin${pop?.id === c.id ? ' on' : ''}" data-c="${esc(c.id)}" style="left:${x * s + tx}px;top:${y * s + ty}px" aria-label="Comment ${n} by ${esc(c.author || 'the designer')}">${n}</button>`; }).join('');
}
function placePop() {
  const el = $('#pop'); if (!pop) { el.hidden = true; return; }
  const [x, y] = pop.kind === 'new' ? [pop.x, pop.y] : (c => c ? at(c) : [0, 0])(comments.find(c => c.id === pop.id));
  const b = stage.getBoundingClientRect(), w = Math.min(340, b.width - 24);
  el.hidden = false; el.style.left = Math.max(12, Math.min(x * s + tx + 32, b.width - w - 12)) + 'px'; el.style.top = Math.max(12, Math.min(y * s + ty - 35, b.height - el.offsetHeight - 12)) + 'px';
}
function closePop() { if (stale) return location.reload(); pop = null; $('#pop').hidden = true; pins(); if (tool === 'comment') props(); }
function newComment(x, y, node) {
  pop = { kind: 'new', x, y, node }; const name = getName();
  $('#pop-body').innerHTML = (name ? '' : '<input id="c-name" placeholder="Your name" maxlength="60" autocomplete="name">')
    + '<textarea id="c-text" rows="3" maxlength="2000" placeholder="Leave a comment"></textarea>'
    + `<div class="pop-actions"><span>${name ? `as ${esc(name)} · <button class="link" id="c-rename">change</button>` : 'The designer sees your name'}</span><button class="btn" id="c-send">Send</button></div><div class="err" id="c-err" hidden></div>`;
  placePop(); pins(); ($('#c-name') || $('#c-text')).focus();
  $('#c-rename')?.addEventListener('click', () => { setName(''); newComment(x, y, node); });
  $('#c-send').onclick = send;
  $('#c-text').onkeydown = e => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); send(); } };
}
function send() {
  const name = ($('#c-name')?.value ?? getName()).trim(), text = $('#c-text').value.trim(), err = $('#c-err');
  const fail = m => { err.textContent = m; err.hidden = false; placePop(); };
  if (!name) return fail('Add your name so the designer knows who it is from.');
  if (!text) return fail('Write a comment first.');
  if (sock?.readyState !== 1) return fail("Not connected to the designer's app. Try again in a moment.");
  setName(name);
  $('#c-send').disabled = true;
  sock.send(JSON.stringify({ $t: COMMENT_ADD, page: PAGES[pi].id, x: pop.node && byId[pop.node] ? pop.x - byId[pop.node].x : pop.x, y: pop.node && byId[pop.node] ? pop.y - byId[pop.node].y : pop.y, node: pop.node || undefined, text, author: name }));
}
// The server's answer to a comment: close the popover, or say why it wasn't saved.
function sent(m) {
  if (pop?.kind !== 'new') return;
  if (!m.error) return closePop();
  $('#c-send').disabled = false; const err = $('#c-err'); err.textContent = m.error; err.hidden = false; placePop();
}
function openThread(id) {
  const c = comments.find(c => c.id === id); if (!c) return;
  pop = { kind: 'open', id };
  $('#pop-body').innerHTML = `<div class="thread"><div class="who"><b>${esc(c.author || 'Designer')}</b><span>${c.at ? ago(c.at) : ''}</span></div><div class="ctext">${esc(c.text || '')}</div></div>`;
  pins(); placePop(); if (tool === 'comment') props();
}
function commentList() {
  const list = numbered();
  $('#props').innerHTML = `<div class="clist">${list.length ? list.map(([c, n]) => `<button class="crow${pop?.id === c.id ? ' on' : ''}" data-c="${esc(c.id)}"><span class="n">${n}</span><b>${esc(c.author || 'Designer')}</b><span class="t">${esc(c.text || '')}</span></button>`).join('') : '<div class="hint">Click anywhere on the canvas to place a new comment</div>'}</div>`;
}
$('#pins').onclick = e => { const p = e.target.closest('.pin'); if (p) openThread(p.dataset.c); };
$('#props').addEventListener('click', e => {
  const r = e.target.closest('.crow'); if (!r) return; const c = comments.find(c => c.id === r.dataset.c); if (!c) return;
  const [x, y] = at(c), b = stage.getBoundingClientRect();
  if (x * s + tx < 0 || x * s + tx > b.width || y * s + ty < 0 || y * s + ty > b.height) { tx = b.width / 2 - x * s; ty = b.height / 2 - y * s; apply(); }
  openThread(c.id);
});
$('#pop-close').onclick = closePop;
// Live updates: comment edits patch the list in place; anything else reloads the page.
function onComment(e) {
  const [, , id, field] = e.path.split('/'), i = comments.findIndex(c => c.id === id);
  if (!field) { if (e.type === 'remove') { if (i >= 0) comments.splice(i, 1); } else if (i >= 0) comments[i] = { ...e.value, id }; else comments.push({ ...e.value, id }); }
  else if (i >= 0) { if (e.type === 'remove') delete comments[i][field]; else comments[i][field] = e.value; }
}
// Each reload re-renders the whole file on the server, for every viewer: wait until the editing pauses
// instead of reloading on every edit of a drag or a typed value.
let reloadTimer;
function reloadSoon() { clearTimeout(reloadTimer); reloadTimer = setTimeout(() => pop?.kind === 'new' || location.reload(), 2000); }
function connect(url) {
  sock = new WebSocket('ws' + location.protocol.slice(4) + '//' + location.host + url);
  sock.onmessage = e => {
    const m = JSON.parse(e.data); if (m.$t === COMMENT_RESULT) return sent(m);
    if (m.$t !== FILE_EDIT && m.$t !== FILE_EDIT_BATCH) return;
    const edits = m.edits || [m.edit];
    // The design changed: reload once editing pauses, but not over a comment that's being written.
    if (!edits.every(x => /^\/comments\/[^/]+/.test(x?.path || ''))) { stale = true; return reloadSoon(); }
    edits.forEach(onComment);
    if (pop?.kind === 'open' && !comments.some(c => c.id === pop.id && c.resolved !== true)) pop = null;
    overlay(); if (tool === 'comment') props();
  };
  // Reconnect while the link works; once it's reset, reload to show that.
  sock.onclose = () => setTimeout(() => fetch(location.href, { method: 'HEAD' }).then(r => r.ok ? connect(url) : location.reload(), () => connect(url)), 2000);
}

let view = null; try { view = JSON.parse(sessionStorage.getItem(key)); } catch (e) {}
if (view ? !view.left : innerWidth <= 800) app.classList.add('no-left');
showPage(view && PAGES[view.pi] ? view.pi : 0, view && PAGES[view.pi] ? view : null);
