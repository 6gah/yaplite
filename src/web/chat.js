// The parts of chatting that most visits never use: the emoji picker,
// suggestions for @ # and :ab, editing, the question before a delete, and the
// files waiting in the composer. The page loads this (and its style) the
// first time one of them is asked for; it is kept for good under a name made
// of its hash. It shares the page's names ($, S, api, ...) and hands what the
// page calls back through H.
(() => {
"use strict";
const css = document.createElement("link");
css.rel = "stylesheet"; css.href = "{{chatcss}}";
chatCss = new Promise((ok) => { css.onload = css.onerror = ok; });
document.head.append(css);
const EMOJI = "{{emoji}}";
const JSON_H = { "content-type": "application/json" };
const phone = matchMedia("(max-width: 760px)");
document.body.insertAdjacentHTML("beforeend",
  '<div id="picker" role="dialog" aria-label="Emoji"><input id="psearch" type="search" placeholder="Find an emoji" autocomplete="off" aria-label="Find an emoji"><div id="ptabs"></div><div id="pbody"></div></div>' +
  '<div id="confirm" class="scrim2" role="dialog" aria-label="Delete message"><div class="sheet"><h2>Delete message</h2><p>Are you sure you want to delete this message?</p><div id="cprev"></div><div class="btns"><button type="button" id="cno">Cancel</button><button type="button" id="cyes">Delete</button></div></div></div>');
$("composer").insertAdjacentHTML("afterbegin", '<div id="ac" role="listbox" aria-label="Suggestions"></div>');
$("box").insertAdjacentHTML("beforebegin", '<div id="tray" aria-label="Files to send"></div>');
const text = $("text");
text.setAttribute("role", "combobox"); text.setAttribute("aria-controls", "ac"); text.setAttribute("aria-autocomplete", "list"); text.setAttribute("aria-expanded", "false");

// ---------- editing and deleting your own messages
const rawOf = (m) => m.raw != null ? m.raw : m.text;
function startEdit(m) {
  if (S.editing && S.editing !== m.id) { const o = mById(S.editing); S.editing = null; if (o) rerender(o, true); }
  S.editing = m.id; rerender(m, true);
  const ta = $("edit"); if (!ta) return;
  ta.value = rawOf(m); grow(ta); ta.focus(); ta.setSelectionRange(ta.value.length, ta.value.length);
  ta.closest(".msg").scrollIntoView({ block: "nearest" });
}
function stopEdit(refocus) {
  const m = mById(S.editing); S.editing = null;
  if (m) rerender(m, true);
  if (refocus && !text.disabled) text.focus();
}
async function saveEdit() {
  const m = mById(S.editing), ta = $("edit");
  if (!m || !ta || ta.disabled) return;
  const t = ta.value.trim();
  if (t === rawOf(m).trim()) { stopEdit(true); return; }
  if (!t && !m.files.length) { stopEdit(false); askDelete(m); return; }
  ta.disabled = true;
  try {
    const r = await api(msgPath(m), { method: "PATCH", headers: JSON_H, body: JSON.stringify({ content: t }) });
    upsert(r, false, false); S.editing = null; rerender(mById(r.id) || r, true);
    if (!text.disabled) text.focus();
  } catch (err) { ta.disabled = false; toast(err.message); ta.focus(); }
}
$("msgs").addEventListener("input", (e) => { if (e.target.id === "edit") grow(e.target); });
$("msgs").addEventListener("keydown", (e) => {
  if (e.target.id !== "edit") return;
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); saveEdit(); }
  else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); stopEdit(true); }
});
let delId = null, delFrom = null;
function askDelete(m, skip) {
  if (skip) { doDelete(m); return; }
  delId = m.id; delFrom = document.activeElement;
  $("cprev").innerHTML = "<b>" + esc(m.author) + "</b>" + esc((unemo(m.text) || "(attachment)").slice(0, 300));
  $("confirm").classList.add("on"); $("cyes").focus();
}
function closeConfirm(back) {
  delId = null; $("confirm").classList.remove("on");
  if (back) { const f = delFrom && document.contains(delFrom) ? delFrom : text; if (!f.disabled) f.focus(); }
}
async function doDelete(m) {
  try {
    await api(msgPath(m), { method: "DELETE" });
    const near = nearEnd($("msgs"), 80);
    S.msgs = S.msgs.filter((x) => x.id !== m.id); renderMsgs(near);
  } catch (err) { toast(err.message); }
}
$("confirm").addEventListener("click", (e) => {
  if (e.target.id === "cyes") { const m = mById(delId); closeConfirm(true); if (m) doDelete(m); }
  else if (e.target.id === "confirm" || e.target.id === "cno") closeConfirm(true);
});
H.startEdit = startEdit; H.askDelete = askDelete;
H.action = (b, shift) => {
  const d = b.dataset;
  if (d.esave !== undefined) saveEdit();
  else if (d.ecancel !== undefined) stopEdit(true);
  else { const m = mById(d.addreact || d.edit || d.del); if (!m) return; if (d.addreact) pickReaction(m, b); else if (d.edit) startEdit(m); else askDelete(m, shift); }
};

// ---------- the emoji list loads the first time a picker or :ab asks for it
let EM = null;
function loadEmoji() {
  return EM || (EM = fetch(EMOJI, { credentials: "same-origin" }).then((r) => r.json()).then((g) => g.map(([name, items]) => ({
    name, items: items.map((s) => { const [h, n] = s.split("|"), sp = h.indexOf(" "), codes = h.slice(sp + 1).split(" "); return { c: h.slice(0, sp), codes, hay: codes.join(" ") + " " + (n || "").toLowerCase() }; }),
  }))).catch(() => { EM = null; return []; }));
}
const CE = {};
function loadCustom() {
  const k = S.cur ? S.cur.guild || "@me" : "@me";
  if (!S.cur) return Promise.resolve([]);
  return CE[k] || (CE[k] = api("/api/channels/" + S.cur.id + "/emojis").then((r) => r.sets.map((x) => ({ name: x.name, emojis: x.emojis.map(([id, name, a]) => ({ id, name, a })) }))).catch(() => { delete CE[k]; return []; }));
}
// what a chosen emoji is: how Discord names it, what the box shows, what is sent
const uni = (c) => ({ api: c, show: c, raw: null, c });
const cus = (e) => ({ api: e.name + ":" + e.id, show: ":" + e.name + ":", raw: "<" + (e.a ? "a" : "") + ":" + e.name + ":" + e.id + ">", e });
const P = { on: false, from: null, anchor: null, onPick: null, G: [], C: [] };
// frequently used: per account, [key, score, day] with the score halving every
// 10 days, kept to 50. A key is the character, or name:id for a server emoji.
const HALF = 10, CAP = 50, day = () => Date.now() / 864e5;
const fkey = () => "freq." + (S.lists.me && S.lists.me.id || "-");
let FQ = null, FQk = "";
const fq = () => (FQk === fkey() && FQ) || (FQk = fkey(), FQ = store.get(fkey(), []).filter((x) => Array.isArray(x) && typeof x[0] === "string" && x[1] > 0 && x[2] > 0));
const fscore = (x) => x[1] * Math.pow(0.5, (day() - x[2]) / HALF);
function bump(k) {
  const l = fq(), x = l.find((y) => y[0] === k), now = day();
  if (x) { x[1] = fscore(x) + 1; x[2] = now; } else l.push([k, 1, now]);
  l.sort((a, b) => fscore(b) - fscore(a)); l.length = Math.min(l.length, CAP);
  store.set(fkey(), l);
}
H.used = bump;
for (const k of store.get("fp", [])) if (typeof k === "string") bump(k);
store.set("fp", []);
const fmap = () => new Map(fq().map((x) => [x[0], fscore(x)]));
const freq = () => fq().slice().sort((a, b) => fscore(b) - fscore(a)).map((x) => x[0]);
const ekey = (it) => it.e ? it.e.name + ":" + it.e.id : it.c;
const pbtn = (it) => it.e
  ? '<button type="button" tabindex="-1" data-x="' + esc(ekey(it)) + '" title=":' + esc(it.e.name) + ':">' + ceImg(it.e.id, it.e.name, 24) + "</button>"
  : '<button type="button" tabindex="-1" data-c="' + esc(it.c) + '" title="' + esc(it.title || "") + '">' + esc(it.c) + "</button>";
// a saved key as an item; a server emoji only if this channel can use it
function fromKey(k) {
  if (!k.includes(":")) return uni(k);
  const id = k.split(":")[1];
  for (const s of P.C) for (const e of s.emojis) if (e.id === id) return cus(e);
  return null;
}
function renderPicker() {
  const q = $("psearch").value.trim().toLowerCase().replace(/^:|:$/g, ""), { G, C } = P;
  const sec = (i, name, its) => '<div class="psec" data-sec="' + i + '"><h3>' + esc(name) + '</h3><div class="pgrid">' + its.map(pbtn).join("") + "</div></div>";
  const byCode = (g) => g.items.map((x) => ({ ...uni(x.c), title: ":" + x.codes[0] + ":", hay: x.hay }));
  const tab = (go, label, tip) => '<button type="button" data-go="' + go + '" aria-label="' + esc(tip) + '" title="' + esc(tip) + '">' + esc(label) + "</button>";
  let h = "", tabs = "";
  if (q) {
    const hits = [];
    for (const s of C) for (const e of s.emojis) if (e.name.toLowerCase().includes(q)) hits.push(cus(e));
    for (const g of G) for (const x of byCode(g)) if (x.hay.includes(q)) hits.push(x);
    h = hits.length ? sec(0, "Results", hits.slice(0, 240)) : '<div class="empty">No emoji found</div>';
  } else {
    const cols = Math.max(1, Math.floor($("pbody").clientWidth / (phone.matches ? 40 : 34))), rec = freq().map(fromKey).filter(Boolean).slice(0, cols * 2);
    if (rec.length) h += sec("f", "Frequently used", rec);
    C.forEach((s, i) => { h += sec("c" + i, s.name, s.emojis.map(cus)); tabs += tab("c" + i, initial(s.name), s.name); });
    G.forEach((g, i) => { h += sec(i, g.name, byCode(g)); tabs += tab(i, g.items[0] ? g.items[0].c : g.name[0], g.name); });
  }
  $("pbody").innerHTML = h || '<div class="empty">Emoji are not available</div>'; $("ptabs").innerHTML = tabs;
}
async function openPicker(anchor, onPick) {
  if (P.on && P.anchor === anchor) { closePicker(true); return; }
  closePicker(false);
  Object.assign(P, { on: true, from: document.activeElement, anchor, onPick });
  const el = $("picker");
  if (!phone.matches) {
    const r = anchor.getBoundingClientRect(), w = 352, h = Math.min(380, innerHeight - 16);
    el.style.width = w + "px"; el.style.height = h + "px";
    el.style.left = Math.max(8, Math.min(r.right - w, innerWidth - w - 8)) + "px";
    el.style.top = Math.max(8, r.bottom + 6 + h > innerHeight - 8 ? r.top - h - 6 : r.bottom + 6) + "px";
  } else el.style.cssText = "";
  el.classList.add("on"); $("psearch").value = "";
  $("pbody").innerHTML = '<div class="empty">Loading</div>'; $("ptabs").innerHTML = "";
  $("psearch").focus();
  if (!P.G.length && freq().length) { renderPicker(); }
  [P.G, P.C] = await Promise.all([loadEmoji(), loadCustom()]);
  if (P.on) renderPicker();
}
function closePicker(back) {
  if (!P.on) return;
  P.on = false; $("picker").classList.remove("on");
  if (back) { const f = P.from && document.contains(P.from) ? P.from : text; if (!f.disabled) f.focus(); }
}
function choose(it) {
  bump(ekey(it));
  const cb = P.onPick; closePicker(true); cb(it);
}
const pickReaction = (m, from) => openPicker(from, (it) => toggleReaction(m, it.api));
H.pickReaction = pickReaction;
H.emojiButton = () => openPicker($("emo"), (it) => { insertAt(text.selectionStart, text.selectionEnd, it); text.focus(); });
$("psearch").addEventListener("input", renderPicker);
$("picker").addEventListener("click", (e) => {
  const b = e.target.closest("button"); if (!b) return;
  if (b.dataset.go !== undefined) { const s = $("pbody").querySelector('[data-sec="' + b.dataset.go + '"]'); if (s) $("pbody").scrollTop += s.getBoundingClientRect().top - $("pbody").getBoundingClientRect().top; return; }
  if (b.dataset.c) choose(uni(b.dataset.c));
  else if (b.dataset.x) choose(fromKey(b.dataset.x));
});
$("picker").addEventListener("keydown", (e) => {
  const k = e.key, cells = [...$("pbody").querySelectorAll(".pgrid button")], i = cells.indexOf(document.activeElement);
  if (!/^Arrow/.test(k) || !cells.length) return;
  if (e.target.id === "psearch") { if (k === "ArrowDown") { e.preventDefault(); cells[0].focus(); } return; }
  if (i < 0) return;
  e.preventDefault();
  const cols = Math.max(1, Math.round($("pbody").querySelector(".pgrid").clientWidth / cells[0].offsetWidth));
  if (k === "ArrowUp" && i < cols) { $("psearch").focus(); return; }
  cells[Math.max(0, Math.min(cells.length - 1, i + ({ ArrowLeft: -1, ArrowRight: 1, ArrowUp: -cols, ArrowDown: cols })[k]))].focus();
});
document.addEventListener("mousedown", (e) => { if (P.on && !e.target.closest("#picker") && !(P.anchor && P.anchor.contains(e.target))) closePicker(false); });
// Escape: the question, then the picker
H.close = () => {
  if ($("confirm").classList.contains("on")) { closeConfirm(true); return true; }
  if (P.on) { closePicker(true); return true; }
  return false;
};

// ---------- @ # and :ab suggest; Enter or Tab picks
// what the box shows -> what Discord is sent
const picks = new Map();
const AC = { on: false, items: [], i: 0, ctx: null, n: 0 };
const known = new Map(), asked = new Set();
H.expand = (t) => {
  if (!picks.size) return t;
  const keys = [...picks.keys()].sort((a, b) => b.length - a.length).map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return t.replace(new RegExp("(?<!\\w)(?:" + keys.join("|") + ")(?!\\w)", "g"), (m) => picks.get(m));
};
H.reset = () => { known.clear(); asked.clear(); };
function ctxOf() {
  if (text.selectionStart !== text.selectionEnd) return null;
  const upto = text.value.slice(0, text.selectionStart); let m;
  if ((m = /(^|\s):([\w+-]{2,32})$/.exec(upto))) return { k: ":", q: m[2], from: upto.length - m[2].length - 1 };
  if ((m = /(^|\s)([@#])([^\s@#:]{0,32})$/.exec(upto))) return { k: m[2], q: m[3], from: upto.length - m[3].length - 1 };
  return null;
}
const rank = (name, q) => { const n = name.toLowerCase(); return n === q ? 0 : n.startsWith(q) ? 1 : n.includes(q) ? 2 : -1; };
const ranked = (list, q, name, max) => list.map((x) => [rank(name(x), q), x]).filter(([r]) => r >= 0).sort((a, b) => a[0] - b[0]).slice(0, max).map(([, x]) => x);
function searchMembers(q) {
  if (!S.cur.guild || !q) return;
  const key = S.cur.id + "|" + q; if (asked.has(key)) return;
  asked.add(key); clearTimeout(searchMembers.t);
  const id = S.cur.id;
  searchMembers.t = setTimeout(async () => {
    try {
      const r = await api("/api/channels/" + id + "/members?q=" + encodeURIComponent(q));
      if (!S.cur || S.cur.id !== id) return;
      for (const p of r) known.set(p.id, p);
      if (AC.ctx && AC.ctx.k === "@") acUpdate();
    } catch {}
  }, 180);
}
function mentionsOf() {
  const c = S.cur; if (!c.guild) return Promise.resolve({ everyone: false, roles: [] });
  return c.men || (c.men = api("/api/channels/" + c.id + "/mentions").catch(() => ({ everyone: false, roles: [] })));
}
async function atItems(q) {
  const lq = q.toLowerCase(), all = new Map(known);
  for (const m of S.msgs) if (!m.system && !all.has(m.author_id)) all.set(m.author_id, { id: m.author_id, name: m.author, avatar: m.avatar, color: m.color });
  for (const p of S.people) all.set(p.id, p);
  searchMembers(lq);
  const men = await mentionsOf();
  const people = ranked([...all.values()], lq, (p) => p.name, 8).map((p) => ({ t: "u", p, show: "@" + p.name, raw: "<@" + p.id + ">" }));
  const roles = ranked(men.roles, lq, (r) => r.name, 4).map((r) => ({ t: "r", r, show: "@" + r.name, raw: "<@&" + r.id + ">" }));
  const every = men.everyone ? ["everyone", "here"].filter((n) => n.startsWith(lq)).map((n) => ({ t: "e", show: "@" + n, raw: null, note: n === "here" ? "Notify online members" : "Notify everyone" })) : [];
  return [...people, ...every, ...roles];
}
const chanItems = (q) => ranked(S.chans[S.cur.guild] || [], q.toLowerCase(), (c) => c.name, 10).map((c) => ({ t: "c", show: "#" + c.name, raw: "<#" + c.id + ">" }));
async function emojiItems(q) {
  const [G, C] = await Promise.all([loadEmoji(), loadCustom()]), lq = q.toLowerCase(), out = [];
  for (const s of C) for (const e of s.emojis) { const r = rank(e.name, lq); if (r >= 0) out.push([r, 0, { t: "m", ...cus(e), name: e.name }]); }
  for (const g of G) for (const x of g.items) {
    const r = Math.min(...x.codes.map((c) => { const v = rank(c, lq); return v < 0 ? 9 : v; }));
    if (r < 9) out.push([r, 1, { t: "m", ...uni(x.c), name: x.codes.find((c) => rank(c, lq) === r) }]);
  }
  const f = fmap(), w = (x) => f.get(ekey(x[2])) || 0;
  return out.sort((a, b) => (w(b) > 0) - (w(a) > 0) || w(b) - w(a) || a[0] - b[0] || a[1] - b[1]).slice(0, 10).map((x) => x[2]);
}
const acRow = (it, i) => {
  const name = (c, n) => '<span class="nm"' + (c ? ' style="color:' + hex(c) + '"' : "") + ">" + esc(n) + "</span>";
  const body = it.t === "u" ? avatar(it.p.avatar, it.p.name, "sm", 24) + name(it.p.color, it.p.name)
    : it.t === "r" ? name(it.r.color, "@" + it.r.name) + "<small>role</small>"
    : it.t === "e" ? name(0, it.show) + "<small>" + it.note + "</small>"
    : it.t === "c" ? name(0, it.show)
    : '<span class="em">' + (it.e ? ceImg(it.e.id, it.e.name, 22) : esc(it.c)) + "</span>" + name(0, ":" + it.name + ":");
  return '<div class="opt" role="option" id="ac' + i + '" data-i="' + i + '" aria-selected="' + (i === AC.i) + '">' + body + "</div>";
};
function acMark() {
  $("ac").querySelectorAll(".opt").forEach((n, i) => n.setAttribute("aria-selected", i === AC.i));
  const n = $("ac").children[AC.i]; if (n) { n.scrollIntoView({ block: "nearest" }); text.setAttribute("aria-activedescendant", n.id); }
}
H.acClose = () => {
  AC.on = false; AC.n++; $("ac").classList.remove("on"); text.setAttribute("aria-expanded", "false"); text.removeAttribute("aria-activedescendant");
};
async function acUpdate() {
  const c = ctxOf(), mine = ++AC.n;
  if (!c || !S.cur || text.disabled || (c.k === "#" && !S.cur.guild)) { H.acClose(); return; }
  const items = c.k === "@" ? await atItems(c.q) : c.k === "#" ? chanItems(c.q) : await emojiItems(c.q);
  if (mine !== AC.n) return;
  if (!items.length) { H.acClose(); return; }
  const same = AC.ctx && AC.ctx.k === c.k && AC.ctx.q === c.q;
  AC.items = items; AC.ctx = c; AC.i = same ? Math.min(AC.i, items.length - 1) : 0; AC.on = true;
  $("ac").innerHTML = items.map(acRow).join(""); $("ac").classList.add("on"); text.setAttribute("aria-expanded", "true"); acMark();
}
H.acUpdate = acUpdate;
function insertAt(from, to, it, ac) {
  if (ac && it.t === "m") bump(ekey(it));
  if (it.raw) picks.set(it.show, it.raw);
  text.value = text.value.slice(0, from) + it.show + " " + text.value.slice(to);
  text.selectionStart = text.selectionEnd = from + it.show.length + 1; grow(); H.acClose(); sendTyping();
}
H.picked = () => picks.clear();
H.acKey = (e) => {
  if (!AC.on) return false;
  const k = e.key;
  if (k === "ArrowDown" || k === "ArrowUp") { e.preventDefault(); AC.i = (AC.i + (k === "ArrowDown" ? 1 : -1) + AC.items.length) % AC.items.length; acMark(); return true; }
  if ((k === "Enter" || k === "Tab") && !e.shiftKey && !e.isComposing) { e.preventDefault(); insertAt(AC.ctx.from, text.selectionStart, AC.items[AC.i], 1); return true; }
  if (k === "Escape") { e.preventDefault(); e.stopPropagation(); H.acClose(); return true; }
  return false;
};
$("ac").addEventListener("mousedown", (e) => {
  const n = e.target.closest(".opt"); if (!n) return;
  e.preventDefault(); insertAt(AC.ctx.from, text.selectionStart, AC.items[+n.dataset.i], 1); text.focus();
});

// ---------- files waiting in the composer, until they are sent
const mb = (n) => (n / 1048576).toFixed(2) + " MB";
const limitHere = () => S.cur && (S.cur.guild ? S.lim[S.cur.guild] : S.lists.me && S.lists.me.upload_limit);
const TOTAL = 100 * 1048576;
H.addFiles = (list) => {
  if (!S.cur || text.disabled) return;
  if (!S.cur.attach) { toast("You can't attach files in this channel."); return; }
  const files = [...list].filter((f) => f.size > 0 || f.type);
  if (!files.length) return;
  if (S.files.length + files.length > 10) { toast("Too many uploads! You can only upload 10 files at a time!"); return; }
  const lim = limitHere(), big = lim && files.find((f) => f.size > lim);
  if (big) { toast(big.name + " is " + mb(big.size) + ", over the limit: max file size is " + mb(lim) + " please." + (lim <= 20 * 1048576 ? " Nitro and server boosts raise it." : "")); return; }
  if (S.files.concat(files.map((file) => ({ file }))).reduce((n, x) => n + x.file.size, 0) > TOTAL) { toast("yaplite sends at most " + mb(TOTAL) + " of files with one message."); return; }
  for (const file of files) S.files.push({ file, url: /^image\/(png|jpe?g|gif|webp|avif)$/.test(file.type) ? URL.createObjectURL(file) : null });
  renderTray(); text.focus();
};
function renderTray() {
  const tray = $("tray");
  tray.classList.toggle("on", S.files.length > 0);
  tray.innerHTML = S.files.map((x, i) => '<div class="chip">' + (x.url ? '<img alt="" src="' + x.url + '">' : '<span class="fic">' + esc((x.file.name.split(".").pop() || "file").slice(0, 4)) + "</span>") + '<span class="meta"><span class="fname">' + esc(x.file.name) + "</span><small>" + size(x.file.size) + '</small></span><button type="button" data-rm="' + i + '" aria-label="Remove ' + esc(x.file.name) + '">&#10005;</button></div>').join("");
}
H.clear = () => { for (const x of S.files) if (x.url) URL.revokeObjectURL(x.url); S.files = []; renderTray(); };
H.busy = (on) => $("tray").classList.toggle("busy", on);
$("tray").addEventListener("click", (e) => {
  const b = e.target.closest("[data-rm]"); if (!b) return;
  const x = S.files.splice(+b.dataset.rm, 1)[0]; if (x && x.url) URL.revokeObjectURL(x.url);
  renderTray(); text.focus();
});
// the body of a message with files: 4 bytes of length, that much JSON, then the files
H.pack = (head, files) => {
  const json = new TextEncoder().encode(JSON.stringify({ ...head, files: files.map((x) => ({ name: x.file.name, size: x.file.size })) }));
  const len = new Uint8Array(4); new DataView(len.buffer).setUint32(0, json.length);
  return new Blob([len, json, ...files.map((x) => x.file)]);
};
})();
