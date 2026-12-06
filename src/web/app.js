"use strict";
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const store = {
  get(k, d) { try { return JSON.parse(localStorage.getItem("yaplite." + k)) ?? d; } catch { return d; } },
  set(k, v) { try { localStorage.setItem("yaplite." + k, JSON.stringify(v)); } catch {} },
};
// snowflakes as text: a longer one is newer, else compare as text
const CHAT = "{{chat}}";
// what loads on first use (chat.js, settings.js, calls.js) fills these in
const H = { settings() {}, sclose: () => false, acKey: () => false, acClose() {}, acUpdate: null, expand: (t) => t, clear() {}, busy() {}, picked() {}, reset() {}, close: () => false };
let chatP, chatCss, setP, setCss, callP, stkP;
const load = (src) => new Promise((ok, no) => { const s = document.createElement("script"); s.src = src; s.onload = ok; s.onerror = no; document.head.append(s); });
const oops = () => toast("Could not load that. Try again.");
const chat = (f) => (chatP ||= load(CHAT).then(() => chatCss, (e) => { chatP = null; throw e; })).then(f, oops);
// the settings panel loads the first time it opens (or at start, when it notifies)
const settings = (tab) => (setP ||= load("{{settings}}").then(() => setCss, (e) => { setP = null; throw e; })).then(() => H.settings(tab), oops);
// a call's part loads on joining one, or when this server already is in one
const calls = (f) => (callP ||= load("{{calls}}").catch((e) => { callP = null; throw e; })).then(() => f && f(), oops);
// the sticker picker and the Lottie player load on first use
const stks = (f) => (stkP ||= load("{{stickers}}").catch((e) => { stkP = null; throw e; })).then(f, oops);
const newer = (a, b) => a.length !== b.length ? a.length > b.length : a > b;

// ---------- state
const S = {
  lists: { me: null, guilds: [], dms: [], status: "connecting" },
  chans: {},                       // guild id -> channels
  open: new Set(),                 // servers shown open; the saved state below loads with the lists
  dmsOpen: true,
  favs: [],                        // pinned rows, oldest pin first: a DM's id, or "server:channel"
  unreadOnly: false,
  cur: null,                       // { id, name, guild, topic, can_send, lastRead }
  msgs: [],                        // oldest first
  more: false,
  loading: false,
  reply: null,
  sel: null,                       // the message tapped on a phone, which offers Reply
  epoch: 0,                        // bumps on each channel switch, to drop stale answers
  filter: "",
  pics: store.get("pics", true),  // show pictures in messages as small previews (switch off for text only)
  people: [],
  editing: null,                   // the id of the message being edited
  files: [],                       // { file, url } waiting in the composer
  typers: new Map(),               // who is typing here: id -> { name, until }
  lim: {},                         // guild id -> the largest file it takes
};
// what the sidebar remembers, per account: two accounts on one browser don't mix
let acct = "";
const mine = { get: (k, d) => store.get(acct + "." + k, d), set: (k, v) => store.set(acct + "." + k, v) };
function loadMine(id) {
  if (acct === id) return;
  acct = id;
  const list = (k) => { const v = mine.get(k, []); return Array.isArray(v) ? v.filter((x) => typeof x === "string") : []; };
  S.open = new Set(list("open")); S.favs = list("favs");
  S.dmsOpen = mine.get("dmsOpen", true) !== false; S.unreadOnly = mine.get("unreadOnly", false) === true;
  $("uo").setAttribute("aria-pressed", S.unreadOnly);
}
// the last channels seen, shown at once when opened again while the newest page loads
const seen = new Map();
const SEEN = 12, KEEP = 300;
function remember() {
  if (!S.cur || S.loading) return;
  seen.delete(S.cur.id);
  seen.set(S.cur.id, { msgs: S.msgs.slice(-KEEP), more: S.more || S.msgs.length > KEEP });
  if (seen.size > SEEN) seen.delete(seen.keys().next().value);
}

async function api(path, opts) {
  const r = await fetch(path, { credentials: "same-origin", ...opts });
  if (r.status === 404 && !path.startsWith("/api/channels/") && !path.startsWith("/api/profile/")) { location.href = "/"; }
  const body = r.status === 204 ? null : await r.json().catch(() => null);
  if (!r.ok) throw new Error((body && body.error) || "request failed (" + r.status + ")");
  return body;
}

function toast(text) {
  const t = $("toast");
  t.textContent = text; t.style.display = "block";
  clearTimeout(toast.t); toast.t = setTimeout(() => { t.style.display = "none"; }, 5000);
}

// ---------- pictures: always through the backend, at the size they show
const dpr = () => Math.min(window.devicePixelRatio || 1, 3);
const pic = (url, size) => "/img?u=" + encodeURIComponent(url) + "&s=" + size;
// the smallest of the sizes Discord makes that covers css px at this screen's density
const sq = (css) => [16, 32, 64, 128, 256, 512].find((s) => s >= css * dpr()) || 512;
const initial = (name) => ([...String(name || "?").replace(/^[^\p{L}\p{N}]+/u, "")][0] || "?");
function avatar(url, name, cls, css, user) {
  const d = user ? ' data-user="' + esc(user) + '"' : "";
  if (!url) return '<span class="av ini ' + cls + '"' + d + ">" + esc(initial(name)) + "</span>";
  return '<img class="av ' + cls + '"' + d + ' loading="lazy" decoding="async" alt="" data-ini="' + esc(initial(name)) + '" src="' + esc(pic(url, sq(css))) + '">';
}
// a picture that cannot load becomes the person's initial, or its file's link
document.addEventListener("error", (e) => {
  const img = e.target;
  if (!(img instanceof HTMLImageElement)) return;
  if (img.classList.contains("av")) {
    const s = document.createElement("span");
    s.className = img.className + " ini"; s.textContent = img.dataset.ini || "?";
    if (img.dataset.user) s.dataset.user = img.dataset.user;
    img.replaceWith(s);
  } else if (img.parentElement && img.parentElement.classList.contains("thumb")) img.parentElement.classList.add("broken");
}, true);
const hex = (n) => "#" + (n >>> 0).toString(16).padStart(6, "0").slice(-6);
// a message's picture: fits in box css px, asked for at a width Discord's proxy is often asked for
const WIDTHS = [160, 240, 320, 400, 480, 640, 800, 960, 1280, 1600, 1920];
function fit(dims, boxW, boxH) {
  const [w, h] = dims, k = Math.min(1, boxW / w, boxH / h);
  const cw = Math.max(1, Math.round(w * k)), ch = Math.max(1, Math.round(h * k));
  let aw = WIDTHS.find((x) => x >= cw * dpr()) || 1920;
  aw = Math.min(aw, w, 1920);
  let ah = Math.max(16, Math.round(aw * h / w));
  if (ah > 1920) { ah = 1920; aw = Math.max(16, Math.round(ah * w / h)); }
  while (aw * ah > 1920 * 1200) { aw = Math.round(aw * 0.9); ah = Math.round(ah * 0.9); }
  return { cw, ch, aw: Math.max(16, aw), ah };
}
const fitted = (url, f, full) => "/img?u=" + encodeURIComponent(url) + "&w=" + f.aw + "&h=" + f.ah + (full ? "&full=1" : "");

// ---------- sidebar
function badge(n) { return n > 0 ? '<span class="badge">' + (n > 99 ? "99+" : n) + "</span>" : ""; }
function rowClass(base, o, id) {
  return "row " + base + (o.unread ? " unread" : "") + (o.muted ? " muted" : "") + (S.cur && S.cur.id === id ? " cur" : "");
}
const mark = (o) => badge(o.mentions) + (o.unread && !o.mentions ? '<span class="pip"></span>' : "");
const isNew = (o) => o.unread || o.mentions > 0;
const star = (on) => '<span class="star' + (on ? " on" : "") + '" role="button" tabindex="-1" aria-label="' + (on ? "Unpin" : "Pin") + '" title="' + (on ? "Unpin" : "Pin (F)") + '">' + (on ? "&#9733;" : "&#9734;") + "</span>";
function renderNav() {
  const f = S.filter.toLowerCase(), hit = (n) => !f || n.toLowerCase().includes(f), uo = S.unreadOnly;
  const out = [], pinned = new Set(S.favs);
  const dmRow = (d, cls) => '<button class="' + rowClass(cls, d, d.id) + '" data-chan="' + d.id + '" data-name="' + esc(d.name) + '" data-fav="' + d.id + '">' + avatar(d.avatar, d.name, "sm", 24) + '<span class="name">' + esc(d.name) + (d.request ? " (request)" : "") + (d.call ? " &#128222;" : "") + "</span>" + mark(d) + star(pinned.has(d.id)) + "</button>";
  const chanRow = (c, g, cls) => '<button class="' + rowClass(cls, c, c.id) + '" data-chan="' + c.id + '" data-name="' + esc(c.name) + '" data-guild-of="' + g.id + '" data-fav="' + g.id + ":" + c.id + '"><span class="name"># ' + esc(c.name) + (cls === "fav" ? ' <small>' + esc(g.name) + "</small>" : "") + "</span>" + mark(c) + star(pinned.has(g.id + ":" + c.id)) + "</button>";
  // a voice channel joins on click; who is in it shows under it
  const vcRow = (c, g) => '<button class="row chan vc' + (c.can_send ? "" : " muted") + '" data-vc="' + c.id + '" data-guild-of="' + g.id + '" data-name="' + esc(c.name) + '"><span class="name">&#128266; ' + esc(c.name) + "</span></button>" + (c.people || []).map((p) => '<div class="vp" data-vu="' + p.id + '">' + avatar(p.avatar, p.name, "sm", 24) + "<span>" + esc(p.name) + "</span>" + (p.deaf ? "<i>&#127911;</i>" : p.muted ? "<i>&#128263;</i>" : "") + "</div>").join("");
  const favs = [];
  for (const k of S.favs) {
    const [gid, cid] = k.split(":");
    if (cid === undefined) { const d = S.lists.dms.find((d) => d.id === k); if (d && hit(d.name)) favs.push(dmRow(d, "fav")); continue; }
    const g = S.lists.guilds.find((g) => g.id === gid), c = g && S.chans[gid] && S.chans[gid].find((c) => c.id === cid);
    if (c && (hit(c.name) || hit(g.name))) favs.push(chanRow(c, g, "fav"));
  }
  if (favs.length) out.push('<div class="sect">Favorites</div>', ...favs);
  const dms = S.lists.dms.filter((d) => hit(d.name) && (!uo || isNew(d) || (S.cur && S.cur.id === d.id)));
  if (!uo || dms.length) {
    out.push('<button class="sect' + (S.dmsOpen ? " open" : "") + '" data-act="dms" aria-expanded="' + S.dmsOpen + '"><span class="caret">&#9656;</span>Direct messages</button>');
    if (S.dmsOpen || f) {
      for (const d of dms) out.push(dmRow(d, "dm"));
      if (!dms.length) out.push('<div class="empty">' + (f ? "No match" : "No conversations") + "</div>");
    }
  }
  const servers = [];
  for (const g of S.lists.guilds) {
    const chans = S.chans[g.id], open = S.open.has(g.id) || (f && chans);
    let shown = chans ? chans.filter((c) => hit(c.name) || hit(g.name)) : [];
    if (uo) {
      shown = shown.filter((c) => isNew(c) || (S.cur && S.cur.id === c.id));
      if (!isNew(g) && !shown.length) continue;
    }
    if (f && !hit(g.name) && !shown.length) continue;
    servers.push('<button class="' + rowClass("guild" + (open ? " open" : ""), g, "") + '" data-guild="' + g.id + '" aria-expanded="' + !!open + '"><span class="caret">&#9656;</span>' + avatar(g.icon, g.name, "sm sq", 24) + '<span class="name">' + esc(g.name) + "</span>" + mark(g) + "</button>");
    if (open) {
      if (!chans) { servers.push('<div class="empty">Loading</div>'); continue; }
      let cat;
      for (const c of shown) {
        if (c.category !== cat) { cat = c.category; if (cat) servers.push('<div class="cat">' + esc(cat) + "</div>"); }
        servers.push(c.voice ? vcRow(c, g) : chanRow(c, g, "chan"));
      }
      if (!shown.length) servers.push('<div class="empty">No text channels</div>');
    }
  }
  if (!uo || servers.length) out.push('<div class="sect">Servers</div>', ...servers);
  if (uo && !favs.length && !dms.length && !servers.length) out.push('<div class="empty caught">' + (f ? "No match" : "All caught up") + "</div>");
  const nav = $("nav"), keep = nav.scrollTop, ae = document.activeElement, focused = ae && nav.contains(ae) ? ae.dataset : null, wasFav = ae && ae.classList && ae.classList.contains("fav");
  nav.innerHTML = out.join("");
  nav.scrollTop = keep;
  if (focused) {
    const one = (sel) => nav.querySelector(sel);
    const again = focused.chan ? one('[data-chan="' + focused.chan + '"]' + (wasFav ? ".fav" : ":not(.fav)")) || one('[data-chan="' + focused.chan + '"]') : focused.guild ? one('[data-guild="' + focused.guild + '"]') : one("[data-act]");
    if (again) again.focus({ preventScroll: true });
  }
  const unread = S.lists.dms.reduce((n, d) => n + (d.muted ? 0 : d.mentions), 0) + S.lists.guilds.reduce((n, g) => n + g.mentions, 0);
  document.title = (unread ? "(" + unread + ") " : "") + (S.cur ? (S.cur.guild ? "#" : "") + S.cur.name + " - " : "") + "yaplite";
}
function toggleFav(k) {
  const i = S.favs.indexOf(k);
  if (i < 0) S.favs.push(k); else S.favs.splice(i, 1);
  mine.set("favs", S.favs); renderNav();
}
function setUnreadOnly(on) {
  S.unreadOnly = on; mine.set("unreadOnly", on);
  $("uo").setAttribute("aria-pressed", on); renderNav();
}

async function loadLists() {
  try {
    const was = S.lists;
    S.lists = await api("/api/lists");
    loadMine(S.lists.me && S.lists.me.id || "-");
    $("who").textContent = S.lists.me ? S.lists.me.name || "me" : "yaplite";
    setStatus(S.lists.status);
    if (S.lists.call || S.lists.dms.some((d) => d.ring)) calls();
    renderNav();
    if (S.note) S.note(was);
    for (const id of new Set([...S.open, ...S.favs.filter((k) => k.includes(":")).map((k) => k.split(":")[0])])) loadChans(id, true);
  } catch (e) { setStatus("offline"); }
}
async function loadChans(id, quiet) {
  try {
    const r = await api("/api/guilds/" + id + "/channels");
    S.chans[id] = r.channels; S.lim[id] = r.upload_limit;
    if (S.cur && S.cur.guild === id) {
      const c = r.channels.find((c) => c.id === S.cur.id);
      if (c) {
        S.cur.react = c.react || "any"; S.cur.attach = !c.no_attach;
        setComposer(c.can_send);
        if (!S.cur.topic && c.topic) { S.cur.topic = c.topic; $("topic").innerHTML = linked(c.topic); }
      }
    }
    renderNav();
  } catch (e) { if (!quiet) toast(e.message); }
}
function setStatus(s) { const d = $("dot"); d.className = s; d.title = s; }
function toggleGuild(id, open) {
  if (open === undefined) open = !S.open.has(id);
  if (!open) S.open.delete(id); else { S.open.add(id); if (!S.chans[id]) loadChans(id); }
  mine.set("open", [...S.open]); renderNav();
}
const rowInfo = (b) => ({ id: b.dataset.chan, name: b.dataset.name, guild: b.dataset.guildOf || null, dm: !b.dataset.guildOf });

// a long press on a row pins it (phones have no hover for the star)
let lp = 0, lpDone = false;
$("nav").addEventListener("touchstart", (e) => {
  lpDone = false; clearTimeout(lp);
  const b = e.target.closest("[data-fav]");
  if (b) lp = setTimeout(() => { lpDone = true; if (navigator.vibrate) navigator.vibrate(15); toggleFav(b.dataset.fav); }, 500);
}, { passive: true });
for (const t of ["touchend", "touchmove", "touchcancel"]) $("nav").addEventListener(t, () => { clearTimeout(lp); if (lpDone) setTimeout(() => { lpDone = false; }, 400); }, { passive: true });
$("nav").addEventListener("contextmenu", (e) => { if (e.target.closest("[data-fav]") && matchMedia("(hover: none)").matches) e.preventDefault(); });
$("uo").addEventListener("click", () => setUnreadOnly(!S.unreadOnly));
$("nav").addEventListener("click", (e) => {
  if (lpDone) { lpDone = false; return; }
  const b = e.target.closest("button"); if (!b) return;
  if (e.target.closest(".star")) { toggleFav(b.dataset.fav); return; }
  if (b.dataset.act === "dms") { S.dmsOpen = !S.dmsOpen; mine.set("dmsOpen", S.dmsOpen); renderNav(); }
  else if (b.dataset.guild) toggleGuild(b.dataset.guild);
  else if (b.dataset.vc) calls(() => H.call(b.dataset.guildOf, b.dataset.vc));
  else if (b.dataset.chan) { openChannel(rowInfo(b)); document.body.classList.remove("nav"); }
});
$("filter").addEventListener("input", (e) => {
  S.filter = e.target.value.trim();
  // a search looks in every server's channels
  if (S.filter) for (const g of S.lists.guilds) if (!S.chans[g.id] && !loadChans.asked?.has(g.id)) { (loadChans.asked ||= new Set()).add(g.id); loadChans(g.id, true); }
  renderNav();
});
$("filter").addEventListener("keydown", (e) => {
  if (e.key === "Enter") { e.preventDefault(); const b = $("nav").querySelector("[data-chan]"); if (b) { b.click(); clearFilter(); $("text").focus(); } }
  else if (e.key === "ArrowDown") { e.preventDefault(); const b = $("nav").querySelector("button"); if (b) b.focus(); }
  else if (e.key === "Escape") { clearFilter(); $("filter").blur(); }
});
function clearFilter() { $("filter").value = ""; S.filter = ""; renderNav(); }
$("menu").addEventListener("click", () => document.body.classList.add("nav"));
const narrow = matchMedia("(max-width: 1100px)");
$("scrim").addEventListener("click", () => {
  document.body.classList.remove("nav");
  if (narrow.matches && S.pplOn) { S.pplOn = false; renderPeople(); }
});

// ---------- text formatting (Discord's markdown, the common part)
// a masked link, [text](url), or a bare address
const URL_RE = /\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)|https?:\/\/[^\s<>]+/g;
function styles(t) {
  return esc(t)
    .replace(/\*\*([\s\S]+?)\*\*/g, "<b>$1</b>")
    .replace(/__([\s\S]+?)__/g, "<u>$1</u>")
    .replace(/(^|[^*\w])\*(?![\s*])([^*\n]+?)(?<![\s*])\*(?!\*)/g, "$1<i>$2</i>")
    .replace(/(^|[^\w])_(?![\s_])([^_\n]+?)(?<![\s_])_(?!\w)/g, "$1<i>$2</i>")
    .replace(/~~([\s\S]+?)~~/g, "<s>$1</s>")
    .replace(/^&gt; (.*)$/gm, '<span class="q">$1</span>')
    .replace(EMO, (_, a, n, id) => ceImg(id, n, emoPx, a === "a", emoPx > 30 ? " inl big" : " inl"));
}
function linked(t) {
  let out = "", last = 0, m;
  URL_RE.lastIndex = 0;
  while ((m = URL_RE.exec(t))) {
    let url = m[0], tail = "", label;
    if (m[2]) { url = m[2]; label = m[1]; }
    else {
      const trim = url.match(/[.,;:!?)\]'"]+$/);
      if (trim) { tail = trim[0]; url = url.slice(0, -tail.length); }
      label = url;
    }
    out += styles(t.slice(last, m.index)) + '<a href="' + esc(url) + '" target="_blank" rel="noopener noreferrer">' + esc(label) + "</a>" + esc(tail);
    last = m.index + m[0].length;
  }
  return out + styles(t.slice(last));
}
// a quote of a message, without its markup
const plain = (t) => t.replace(/\[([^\]\n]+)\]\(https?:\/\/[^\s)]+\)/g, "$1").replace(/\*\*|__|~~|`/g, "");
function fmt(src) {
  let out = "", last = 0, m;
  const only = src.replace(EMO, "").trim() === "" && (src.match(EMO) || []).length <= 30;
  emoPx = only ? 48 : 22;
  const re = /```(?:[\w+-]*\n)?([\s\S]*?)```|`([^`\n]+)`/g;
  while ((m = re.exec(src))) {
    out += linked(src.slice(last, m.index));
    out += m[1] !== undefined ? "<pre>" + esc(unemo(m[1].replace(/\n$/, ""))) + "</pre>" : "<code>" + esc(unemo(m[2])) + "</code>";
    last = m.index + m[0].length;
  }
  return out + linked(src.slice(last));
}

// ---------- messages
const dayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric", year: "numeric" });
const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const fullFmt = new Intl.DateTimeFormat(undefined, { dateStyle: "full", timeStyle: "short" });
const dayKey = (ms) => { const d = new Date(ms); return d.getFullYear() + "-" + d.getMonth() + "-" + d.getDate(); };
function size(n) { return n == null ? "" : n < 1024 ? n + " B" : n < 1048576 ? Math.round(n / 1024) + " KB" : (n / 1048576).toFixed(1) + " MB"; }
const BOX = () => narrow.matches && innerWidth < 500 ? [Math.min(260, innerWidth - 90), 220] : [360, 260];
function fileHtml(f, m, i) {
  const label = "<i>" + (f.spoiler ? "spoiler " : "") + f.kind + "</i>" + esc(f.name) + (f.size != null ? " (" + size(f.size) + ")" : "");
  // a sticker: a small WebP when it is on screen (a Lottie one a still PNG), moving on a click
  const k = f.kind === "sticker" && /\/stickers\/(\d+)\.(\w+)/.exec(f.url), n = k && ({ json: 3, gif: 4 }[k[2]] || 1);
  if (k && (S.pics || f.open)) return '<button class="stk" data-stk="' + n + ":" + k[1] + '"><img loading="lazy" alt="' + esc(f.name) + '" width="160" height="160" src="/img?k=' + k[1] + "&f=" + n + "&s=" + (dpr() > 1.25 ? 320 : 160) + '"></button>';
  if (f.preview && f.dims && (S.pics || f.open) && (!f.spoiler || f.open)) {
    const [bw, bh] = BOX(), p = fit(f.dims, bw, bh);
    const tag = f.kind === "video" ? "<b>video</b>" : f.animated ? "<b>GIF</b>" : "";
    return '<button class="thumb" data-view="' + m.id + ":" + i + '" aria-label="' + esc(f.alt || f.name) + '"><img loading="lazy" decoding="async" alt="' + esc(f.alt || "") + '" width="' + p.cw + '" height="' + p.ch + '" src="' + esc(fitted(f.preview, p)) + '">' + tag + "</button>";
  }
  if ((f.preview || k) && f.dims) return '<button class="file" data-show="' + m.id + ":" + i + '">' + label + "</button>";
  return '<a class="file" href="' + esc(f.url) + '" target="_blank" rel="noopener noreferrer">' + label + "</a>";
}
const still = matchMedia("(prefers-reduced-motion: reduce)");
const cePic = (id, css, a) => "/img?e=" + id + (a && !still.matches ? "&a=1" : "") + "&s=" + sq(css);
const ceImg = (id, name, css, a, cls) => '<img class="ce' + (cls || "") + '" alt=":' + esc(name) + ':" title=":' + esc(name) + ':" width="' + css + '" height="' + css + '" loading="lazy" decoding="async" src="' + esc(cePic(id, css, a)) + '">';
// custom emoji in message text come from the backend as U+E000 a:name:id U+E001
const EMO = /\uE000([a-]):(\w+):(\d+)\uE001/g;
const emos = (h, px) => h.replace(EMO, (_, a, n, id) => ceImg(id, n, px, a === "a", " inl")).replace(/[\uE000\uE001]/g, "");
const unemo = (t) => t.replace(EMO, ":$2:").replace(/[\uE000\uE001]/g, "");
let emoPx = 22;
// a failed emoji picture shows its :name: as text
addEventListener("error", (e) => { const i = e.target; if (i && i.classList && i.classList.contains("inl")) i.replaceWith(i.alt); }, true);
function reactHtml(r, rc) {
  const i = r.api.indexOf(":");
  return '<button type="button" class="react' + (r.me ? " me" : "") + '" data-api="' + esc(r.api) + '" aria-pressed="' + r.me + '" aria-label="' + esc(r.emoji + ", " + r.count + (r.count === 1 ? " reaction" : " reactions") + (r.me ? ", you reacted" : "")) + '"' + (rc === "none" ? " disabled" : "") + ">" + (i < 0 ? esc(r.api) : ceImg(r.api.slice(i + 1), r.api.slice(0, i), 18)) + "<span>" + r.count + "</span></button>";
}
function msgHtml(m, prev) {
  const sameDay = prev && dayKey(prev.at) === dayKey(m.at);
  const cont = prev && sameDay && !m.system && !prev.system && !m.reply && prev.author_id === m.author_id && m.at - prev.at < 7 * 60000;
  let h = "";
  if (!sameDay) h += '<div class="day">' + esc(dayFmt.format(m.at)) + "</div>";
  if (S.cur && S.cur.lastRead && !S.newShown && !m.mine && newer(m.id, S.cur.lastRead)) { S.newShown = true; h += '<div class="new-line" role="separator" aria-label="New messages"><span>New</span></div>'; }
  h += '<div class="msg' + (cont ? "" : " first") + (m.pending ? " pending" : "") + (S.sel === m.id ? " sel" : "") + '" data-id="' + m.id + '" tabindex="-1">';
  if (!cont && !m.system) h += avatar(m.avatar, m.author, "", innerWidth <= 760 ? 36 : 40, m.author_id);
  if (m.reply) h += '<div class="reply"><b>' + esc(m.reply.author) + "</b>" + emos(esc(plain(m.reply.text)), 16) + "</div>";
  const at = '<time datetime="' + new Date(m.at).toISOString() + '" title="' + esc(fullFmt.format(m.at)) + '">' + timeFmt.format(m.at) + "</time>";
  if (m.system) {
    h += '<div class="sys">' + esc(m.author) + " " + esc(m.system) + " " + at + "</div>";
  } else {
    if (!cont) h += '<div class="head"><button class="author" data-user="' + esc(m.author_id) + '"' + (m.color ? ' style="color:' + hex(m.color) + '"' : "") + ">" + esc(m.author) + "</button>" + (m.bot ? '<span class="tag">bot</span>' : "") + at + "</div>";
    if (m.forwarded) h += '<div class="sys">Forwarded</div>';
    if (S.editing === m.id) h += '<div class="editbox"><textarea id="edit" rows="1" aria-label="Edit message"></textarea><div class="editnote">escape to <button type="button" data-ecancel>cancel</button> &bull; enter to <button type="button" data-esave>save</button></div></div>';
    else if (m.text) h += '<div class="body">' + fmt(m.text) + (m.edited ? '<span class="edited">(edited)</span>' : "") + "</div>";
    if (m.files.length) h += '<div class="files">' + m.files.map((f, i) => fileHtml(f, m, i)).join("") + "</div>";
    if (m.embeds.length) h += '<div class="embeds">' + m.embeds.map((e) => '<div class="embed">' + (e.provider ? '<div class="prov">' + esc(e.provider) + "</div>" : "") + (e.title ? "<div><b>" + (e.url && /^https?:/.test(e.url) ? '<a href="' + esc(e.url) + '" target="_blank" rel="noopener noreferrer">' + esc(e.title) + "</a>" : esc(e.title)) + "</b></div>" : (e.url ? '<div><a href="' + esc(e.url) + '" target="_blank" rel="noopener noreferrer">' + esc(e.url) + "</a></div>" : "")) + (e.text ? '<div class="txt">' + emos(esc(e.text), 22) + "</div>" : "") + "</div>").join("") + "</div>";
    const rc = S.cur ? S.cur.react : "any";
    if (m.reactions.length) h += '<div class="reacts">' + m.reactions.map((r) => reactHtml(r, rc)).join("") + (rc === "any" ? '<button type="button" class="react add" data-addreact="' + m.id + '" aria-label="Add reaction">+</button>' : "") + "</div>";
    const acts = (rc === "any" ? '<button type="button" data-addreact="' + m.id + '" aria-label="Add reaction">+</button>' : "") + (S.cur && S.cur.can_send ? '<button type="button" data-reply="' + m.id + '">Reply</button>' : "") + (m.editable ? '<button type="button" data-edit="' + m.id + '">Edit</button>' : "") + (m.deletable ? '<button type="button" data-del="' + m.id + '">Delete</button>' : "");
    if (!m.pending && acts && S.editing !== m.id) h += '<div class="act" role="toolbar" aria-label="Message actions">' + acts + "</div>";
  }
  return h + "</div>";
}
const nearEnd = (box, px) => box.scrollHeight - box.scrollTop - box.clientHeight < px;
function renderMsgs(keepBottom) {
  const box = $("msgs");
  const near = nearEnd(box, 80);
  let h = S.more ? '<button id="older">Load older messages</button>' : "";
  if (!S.msgs.length && !S.loading) h += '<div id="hint">No messages here yet.</div>';
  S.newShown = false;
  S.msgs.forEach((m, i) => { h += msgHtml(m, S.msgs[i - 1]); });
  box.innerHTML = h;
  if (keepBottom || near) box.scrollTop = box.scrollHeight;
  if (near || keepBottom) $("jump").style.display = "none";
}
// a new message at the end: added, not the whole list again
function appendMsg(m) {
  const box = $("msgs"), prev = S.msgs[S.msgs.length - 2];
  const hint = box.querySelector("#hint"); if (hint) hint.remove();
  box.insertAdjacentHTML("beforeend", msgHtml(m, prev));
}

function scrollToNew(box) {
  const line = box.querySelector(".new-line");
  if (line && line.offsetTop < box.scrollHeight - box.clientHeight) box.scrollTop = Math.max(0, line.offsetTop - 80);
  else box.scrollTop = box.scrollHeight;
}
// a channel row hovered for 150 ms has its newest messages fetched ahead of the click: one request
// at a time, none for a channel already shown, none while the list scrolls, and none for a minute
// after Discord says to slow down. `pre` is the last answer: { id, at, r }
let pre, hv, pfBusy, pfOff = 0, pfScroll = 0;
async function prefetch(id) {
  const t = Date.now();
  if (pfBusy || t < pfOff || t - pfScroll < 300 || seen.has(id) || (S.cur && S.cur.id === id) || (pre && pre.id === id && t - pre.at < 1e4)) return;
  pfBusy = true;
  try {
    const r = await fetch("/api/channels/" + id + "/messages", { credentials: "same-origin" });
    if (r.ok) pre = { id, at: Date.now(), r: await r.json() }; else pfOff = Date.now() + (r.status === 429 ? 6e4 : 1e4);
  } catch { pfOff = Date.now() + 1e4; }
  pfBusy = false;
}
$("nav").addEventListener("scroll", () => { pfScroll = Date.now(); }, { passive: true });
$("nav").addEventListener("pointerover", (e) => { clearTimeout(hv); const b = e.pointerType === "mouse" && e.target.closest("[data-chan]"); if (b) hv = setTimeout(prefetch, 150, b.dataset.chan); });
$("nav").addEventListener("pointerout", () => clearTimeout(hv));
async function openChannel(c) {
  remember();
  const epoch = ++S.epoch;
  const info = c.guild ? (S.chans[c.guild] || []).find((x) => x.id === c.id) : S.lists.dms.find((x) => x.id === c.id);
  S.cur = { id: c.id, name: c.name, guild: c.guild, topic: "", can_send: false, react: "any", attach: true, lastRead: info && info.unread ? info.last_read || "0" : null };
  S.reply = null; S.sel = null; S.people = []; renderPeople();
  S.editing = null; S.typers.clear(); showTyping(); H.reset(); typedAt = 0; H.acClose();
  store.set("last", c);
  document.cookie = "yl=" + c.id + ";path=/;max-age=31536000;samesite=lax";
  if (c.guild && info) { S.cur.topic = info.topic || ""; S.cur.can_send = info.can_send; S.cur.react = info.react || "any"; S.cur.attach = !info.no_attach; }
  if (c.dm) S.cur.can_send = true;
  if (c.guild && !S.chans[c.guild]) loadChans(c.guild, true);
  $("title").textContent = (c.dm ? "" : "# ") + c.name;
  $("dmcall").hidden = !(c.dm && S.lists.dmcall);
  $("topic").innerHTML = linked(S.cur.topic);
  const cached = seen.get(c.id);
  if (cached) {
    S.msgs = cached.msgs; S.more = cached.more; S.loading = false; renderMsgs(true);
  } else {
    S.msgs = []; S.more = false; S.loading = true;
    $("msgs").innerHTML = '<div id="hint">Loading</div>';
  }
  setComposer(S.cur.can_send); showReply(); renderNav();
  wsSend({ op: "view", channel: c.id });
  try {
    const p = pre && pre.id === c.id && Date.now() - pre.at < 1e4 && pre.r; pre = null;
    const r = p || await api("/api/channels/" + c.id + "/messages");
    if (epoch !== S.epoch) return;
    S.msgs = r.messages; S.more = r.more; S.loading = false;
    renderMsgs(true); scrollToNew($("msgs")); markRead();
  } catch (e) {
    if (epoch !== S.epoch) return;
    S.loading = false;
    if (!cached) $("msgs").innerHTML = '<div id="hint">' + esc(e.message) + "</div>"; else toast(e.message);
  }
}
async function loadOlder() {
  if (S.loading || !S.more || !S.msgs.length) return;
  S.loading = true;
  const epoch = S.epoch, box = $("msgs"), before = box.scrollHeight - box.scrollTop;
  try {
    const r = await api("/api/channels/" + S.cur.id + "/messages?before=" + S.msgs[0].id);
    if (epoch !== S.epoch) return;
    S.msgs = r.messages.concat(S.msgs); S.more = r.more;
    S.loading = false; renderMsgs(false);
    box.scrollTop = box.scrollHeight - before;
  } catch (e) { S.loading = false; toast(e.message); }
}
const fileOf = (key) => { const [id, i] = key.split(":"); const m = S.msgs.find((m) => m.id === id); return m && { m, f: m.files[+i] }; };
function rerender(m, force) {
  if (S.editing === m.id && !force) return;
  const node = $("msgs").querySelector('.msg[data-id="' + m.id + '"]'); if (!node) return;
  const i = S.msgs.indexOf(m), t = document.createElement("div"), ae = document.activeElement;
  const at = node.contains(ae) ? [...node.querySelectorAll("button, textarea")].indexOf(ae) : -2;
  S.newShown = true; t.innerHTML = msgHtml(m, S.msgs[i - 1]);
  const fresh = t.querySelector(".msg");
  node.replaceWith(fresh);
  if (ae === node) fresh.focus();
  else if (at > -2) (fresh.querySelectorAll("button, textarea")[at] || fresh).focus({ preventScroll: true });
}
$("msgs").addEventListener("click", (e) => {
  if (e.target.id === "older") { loadOlder(); return; }
  if (mlpDone) { mlpDone = false; return; }
  const rb = e.target.closest(".react[data-api]");
  if (rb) { const m = mOf(rb); if (m) { if (!rb.classList.contains("me")) used(rb.dataset.api); toggleReaction(m, rb.dataset.api); } return; }
  const ab = e.target.closest("[data-addreact], [data-edit], [data-del], [data-esave], [data-ecancel]");
  if (ab) { const shift = e.shiftKey; chat(() => H.action(ab, shift)); return; }
  const show = e.target.closest("[data-show]");
  if (show) { const x = fileOf(show.dataset.show); if (x) { x.f.open = true; rerender(x.m); } return; }
  const stk = e.target.closest("[data-stk]");
  if (stk) { if (stk.dataset.stk[0] > 2) stks(() => H.play(stk)); return; }
  const view = e.target.closest("[data-view]");
  if (view) { const x = fileOf(view.dataset.view); if (x) openViewer(x.f); return; }
  const who = e.target.closest("[data-user]");
  if (who) { openCard(who.dataset.user); return; }
  const tapped = e.target.closest(".msg");
  if (tapped && !e.target.closest("a, button")) {
    S.sel = S.sel === tapped.dataset.id ? null : tapped.dataset.id;
    document.querySelectorAll("#msgs .msg.sel").forEach((n) => n.classList.remove("sel"));
    if (S.sel) tapped.classList.add("sel");
  }
  const r = e.target.closest("[data-reply]");
  if (r) { const m = S.msgs.find((m) => m.id === r.dataset.reply); if (m) { S.reply = m; showReply(); $("text").focus(); } }
});
$("msgs").addEventListener("scroll", () => {
  const box = $("msgs");
  if (box.scrollTop < 300 && S.more && !S.loading) loadOlder();
  if (nearEnd(box, 80)) $("jump").style.display = "none";
}, { passive: true });
$("jump").addEventListener("click", () => { const b = $("msgs"); b.scrollTop = b.scrollHeight; $("jump").style.display = "none"; markRead(); });

// ---------- a picture opened full size, still through the backend
function openViewer(f) {
  if (f.kind === "video") { window.open(f.url, "_blank", "noopener,noreferrer"); return; }
  const v = $("viewer"), p = fit(f.dims, innerWidth * 0.95, innerHeight * 0.85);
  const img = v.querySelector("img");
  img.src = fitted(f.preview, p, true); img.alt = f.alt || f.name; img.width = p.cw; img.height = p.ch;
  v.querySelector("a").href = f.url;
  v.classList.add("on"); v.querySelector("button").focus();
}
function closeViewer() { const v = $("viewer"); v.classList.remove("on"); v.querySelector("img").removeAttribute("src"); }
$("viewer").addEventListener("click", (e) => { if (!e.target.closest("a")) closeViewer(); });

// ---------- profile card, as Discord's popout
const dateFmt = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric" });
let cardFor = null;
async function openCard(user) {
  const scrim = $("card-scrim"), card = $("card");
  cardFor = user;
  const guild = S.cur && S.cur.guild ? S.cur.guild : "@me";
  card.innerHTML = '<button id="card-close" aria-label="Close">&#10005;</button><div class="banner"></div><div class="who"><div class="empty">Loading</div></div>';
  scrim.classList.add("on");
  try {
    const c = await api("/api/profile/" + encodeURIComponent(user) + "?guild=" + encodeURIComponent(guild));
    if (cardFor !== user) return;
    const banner = c.banner ? "background-image:url(" + pic(c.banner, sq(360)) + ")" : c.accent ? "background-color:" + hex(c.accent) : "";
    const tint = c.roles.find((r) => r.color);
    const sec = (title, body) => '<div class="sec">' + (title ? "<h3>" + title + "</h3>" : "") + body + "</div>";
    let h = '<button id="card-close" aria-label="Close">&#10005;</button><div class="banner" style="' + banner + '"></div><div class="who">';
    h += avatar(c.avatar, c.name, "face", 80) + "<h2" + (tint ? ' style="color:' + hex(tint.color) + '"' : "") + ">" + esc(c.name) + (c.bot ? ' <span class="tag">bot</span>' : "") + "</h2>";
    h += '<div class="user">' + esc(c.username) + (c.pronouns ? " &middot; " + esc(c.pronouns) : "") + "</div>";
    if (c.bio) h += sec("About me", '<div class="bio">' + fmt(c.bio) + "</div>");
    if (c.roles.length) h += sec("Roles", '<div class="roles">' + c.roles.map((r) => '<span class="role"><i' + (r.color ? ' style="background:' + hex(r.color) + '"' : "") + "></i>" + esc(r.name) + "</span>").join("") + "</div>");
    let dl = "";
    if (c.joined) dl += "<dt>Joined server</dt><dd>" + dateFmt.format(c.joined) + "</dd>";
    if (c.created) dl += "<dt>Member since</dt><dd>" + dateFmt.format(c.created) + "</dd>";
    if (c.mutual_servers) dl += "<dt>Mutual servers</dt><dd>" + c.mutual_servers + "</dd>";
    if (c.mutual_friends) dl += "<dt>Mutual friends</dt><dd>" + c.mutual_friends + "</dd>";
    if (dl) h += sec("", "<dl>" + dl + "</dl>");
    card.innerHTML = h + "</div>";
    $("card-close").focus();
  } catch (e) {
    if (cardFor !== user) return;
    card.querySelector(".who").innerHTML = '<div class="empty">' + esc(e.message) + "</div>";
  }
}
function closeCard() { cardFor = null; $("card-scrim").classList.remove("on"); }
$("card-scrim").addEventListener("click", (e) => { if (e.target.id === "card-scrim" || e.target.closest("#card-close")) closeCard(); });

// ---------- people of the open channel
S.pplOn = !narrow.matches && store.get("ppl", true);
function renderPeople() {
  document.body.classList.toggle("ppl-on", S.pplOn);
  $("ppl-btn").setAttribute("aria-pressed", S.pplOn ? "true" : "false");
  if (!S.pplOn) return;
  let h = "", group;
  for (const m of S.people) {
    if (m.group !== group) { group = m.group; h += '<div class="grp">' + esc(group) + "</div>"; }
    h += '<button class="row' + (m.online ? "" : " off") + '" data-user="' + esc(m.id) + '">' + avatar(m.avatar, m.name, "sm", 24) + '<span class="name"' + (m.color ? ' style="color:' + hex(m.color) + '"' : "") + ">" + esc(m.name) + "</span>" + (m.bot ? '<span class="tag">bot</span>' : "") + "</button>";
  }
  $("people").innerHTML = h || '<div class="empty">No member list for this channel</div>';
}
$("dmcall").addEventListener("click", () => calls(() => H.call("@me", S.cur.id)));
$("ppl-btn").addEventListener("click", () => { S.pplOn = !S.pplOn; if (!narrow.matches) store.set("ppl", S.pplOn); renderPeople(); });
$("people").addEventListener("click", (e) => { const b = e.target.closest("[data-user]"); if (b) openCard(b.dataset.user); });

// ---------- live events
function upsert(m, isNew, keep) {
  const at = S.msgs.findIndex((x) => x.id === m.id);
  if (at >= 0) {
    m.files.forEach((f, i) => { if (S.msgs[at].files[i]) f.open = S.msgs[at].files[i].open; });
    if (keep) m.reactions = S.msgs[at].reactions;
    S.msgs[at] = m; return "changed";
  }
  if (!isNew) return false;
  // live messages arrive in order; one older than the last goes in its place
  if (S.msgs.length && newer(S.msgs[S.msgs.length - 1].id, m.id)) {
    const i = S.msgs.findIndex((x) => newer(x.id, m.id)); S.msgs.splice(i, 0, m); return "changed";
  }
  S.msgs.push(m); return "added";
}
function onLive(ev) {
  if (pre && ev.message && pre.id === ev.message.channel) pre = null;
  if (!S.cur) return;
  const box = $("msgs"), near = nearEnd(box, 120);
  if (ev.t === "create" || ev.t === "update") {
    if (ev.message.channel !== S.cur.id || S.loading) return;
    const how = upsert(ev.message, ev.t === "create", ev.t === "update");
    if (!how) return;
    if (ev.t === "create" && S.typers.delete(ev.message.author_id)) showTyping();
    if (how === "added") {
      // a long session keeps the newest messages only
      if (near && S.msgs.length > KEEP + 100) { S.msgs = S.msgs.slice(-KEEP); S.more = true; renderMsgs(true); }
      else { appendMsg(ev.message); if (near) box.scrollTop = box.scrollHeight; }
    } else if (ev.t === "update") rerender(ev.message);
    else renderMsgs(near);
    if (how === "added" && !ev.message.mine) {
      if (!near) $("jump").style.display = "block"; else markRead();
    }
  } else if (ev.t === "react" || ev.t === "reactclear") {
    const m = ev.channel === S.cur.id && mById(ev.message);
    if (!m) return;
    if (ev.t === "react") { if (applyReaction(m, ev.key, ev.api, ev.me, ev.added)) rerender(m); }
    else { m.reactions = ev.key ? m.reactions.filter((r) => r.emoji !== ev.key) : []; rerender(m); }
  } else if (ev.t === "typing") {
    if (ev.channel !== S.cur.id) return;
    S.typers.set(ev.user, { name: ev.name, until: Date.now() + 10000 }); showTyping();
  } else if (ev.t === "members") {
    if (ev.channel === S.cur.id) { S.people = ev.members; renderPeople(); }
  } else if (ev.t === "delete") {
    if (ev.channel !== S.cur.id) return;
    S.msgs = S.msgs.filter((x) => x.id !== ev.id); renderMsgs(near);
  }
}
let readTimer;
function markRead() {
  if (!S.cur || document.visibilityState !== "visible") return;
  clearTimeout(readTimer);
  const id = S.cur.id;
  readTimer = setTimeout(() => api("/api/channels/" + id + "/read", { method: "POST" }).catch(() => {}), 400);
}
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") markRead(); });

// ---------- composer
function setComposer(can) {
  if (S.cur) S.cur.can_send = can;
  const t = $("text");
  t.disabled = !can || !S.cur;
  $("send").disabled = t.disabled; $("emo").disabled = $("stk").disabled = t.disabled;
  $("attach").disabled = t.disabled || !S.cur.attach;
  t.placeholder = !S.cur ? "Pick a channel" : can ? "Message " + (S.cur.guild ? "#" : "") + S.cur.name : "You cannot write in this channel";
}
function showReply() {
  const r = $("replying");
  if (!S.reply) { r.style.display = "none"; return; }
  r.style.display = "flex";
  r.firstElementChild.textContent = "Replying to " + S.reply.author + ": " + (unemo(S.reply.text) || "(attachment)").slice(0, 80);
}
$("replying").lastElementChild.addEventListener("click", () => { S.reply = null; showReply(); });
const grow = (t) => { t = t || $("text"); t.style.height = "auto"; t.style.height = Math.min(t.scrollHeight, window.innerHeight * 0.4) + "px"; };
// @ # and :ab ask for suggestions, which load on first use
const acTrig = () => { const t = $("text"); if (H.acUpdate || /(^|\s)(?:[@#][^\s@#:]{0,32}|:[\w+-]{2,32})$/.test(t.value.slice(0, t.selectionStart))) chat(() => H.acUpdate()); };
$("text").addEventListener("input", () => { grow(); sendTyping(); acTrig(); });
$("text").addEventListener("click", acTrig);
$("text").addEventListener("keyup", (e) => { if (/^(Arrow(Left|Right)|Home|End)$/.test(e.key)) acTrig(); });
$("text").addEventListener("blur", () => setTimeout(() => { if (document.activeElement !== $("text")) H.acClose(); }, 100));
const touch = matchMedia("(pointer: coarse)").matches;
$("text").addEventListener("keydown", (e) => {
  if (H.acKey(e)) return;
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing && !touch) { e.preventDefault(); $("composer").requestSubmit(); return; }
  if (e.key === "ArrowUp" && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey && !e.isComposing && !e.target.value && !S.files.length) {
    const m = lastMine();
    if (m) { e.preventDefault(); chat(() => H.startEdit(m)); }
  }
});
let sending = false;
$("composer").addEventListener("submit", async (e) => {
  e.preventDefault();
  const t = $("text"), typed = t.value.trim(), files = S.files;
  if ((!typed && !files.length) || sending || !S.cur || !S.cur.can_send) return;
  sending = true; $("send").disabled = true; H.busy(true);
  const id = S.cur.id, epoch = S.epoch, reply = S.reply, content = H.expand(typed);
  try {
    const m = files.length
      ? await api("/api/channels/" + id + "/files", { method: "POST", headers: { "content-type": "application/octet-stream" }, body: H.pack({ content, reply_to: reply ? reply.id : null }, files) })
      : await api("/api/channels/" + id + "/messages", {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ content, reply_to: reply ? reply.id : null }),
      });
    t.value = ""; grow(); S.reply = null; showReply(); H.picked(); H.clear(); typedAt = 0; H.acClose();
    if (epoch === S.epoch) { S.cur.lastRead = null; const how = upsert(m, true); if (how === "added") { appendMsg(m); $("msgs").scrollTop = $("msgs").scrollHeight; } else if (how) renderMsgs(true); }
  } catch (err) { toast(err.message); }
  sending = false; $("send").disabled = false; H.busy(false); t.focus();
});

// ---------- reactions
const mById = (id) => S.msgs.find((m) => m.id === id);
const mOf = (el) => { const n = el.closest(".msg"); return n && mById(n.dataset.id); };
const msgPath = (m) => "/api/channels/" + m.channel + "/messages/" + m.id;
const keyOf = (em) => { const i = em.indexOf(":"); return i < 0 ? em : ":" + em.slice(0, i) + ":"; };
// as the gateway counts it: one's own reaction counts once, however it comes
function applyReaction(m, key, em, me, added) {
  const i = m.reactions.findIndex((r) => r.api === em);
  if (i < 0) { if (added) m.reactions.push({ emoji: key, api: em, count: 1, me }); return added; }
  const r = m.reactions[i];
  if (me && r.me === added) return false;
  if (added) { r.count++; r.me = r.me || me; }
  else { r.count = Math.max(0, r.count - 1); if (me) r.me = false; if (!r.count) m.reactions.splice(i, 1); }
  return true;
}
async function setReaction(m, em, add) {
  const key = keyOf(em);
  applyReaction(m, key, em, true, add); rerender(m);
  try { await api(msgPath(m) + "/reactions/" + encodeURIComponent(em), { method: add ? "PUT" : "DELETE" }); }
  catch (err) { applyReaction(m, key, em, true, !add); rerender(m); toast(err.message); }
}
// emoji use is counted by chat.js; until it is loaded, wait in the store
const used = (k) => { if (H.used) H.used(k); else store.set("fp", [...store.get("fp", []), k]); };
const toggleReaction = (m, em) => setReaction(m, em, !(m.reactions.find((r) => r.api === em) || {}).me);
// a long press on a message offers the emoji too (phones have no hover)
let mlp = 0, mlpDone = false;
$("msgs").addEventListener("touchstart", (e) => {
  mlpDone = false; clearTimeout(mlp);
  const n = e.target.closest(".msg");
  if (n && !e.target.closest("a, button, textarea") && S.cur && S.cur.react === "any") mlp = setTimeout(() => { const m = mById(n.dataset.id); if (!m) return; mlpDone = true; if (navigator.vibrate) navigator.vibrate(15); chat(() => H.pickReaction(m, n)); }, 500);
}, { passive: true });
for (const t of ["touchend", "touchmove", "touchcancel"]) $("msgs").addEventListener(t, () => { clearTimeout(mlp); if (mlpDone) setTimeout(() => { mlpDone = false; }, 400); }, { passive: true });
$("msgs").addEventListener("contextmenu", (e) => { if (e.target.closest(".msg") && matchMedia("(hover: none)").matches) e.preventDefault(); });
// keyboard: arrows walk the messages; on one, E edits, R replies, A reacts, Delete deletes
$("msgs").addEventListener("keydown", (e) => {
  const k = e.key, t = e.target;
  if (e.altKey || e.ctrlKey || e.metaKey || !(t.id === "msgs" || t.classList.contains("msg"))) return;
  const all = [...$("msgs").querySelectorAll(".msg")], i = all.indexOf(t), m = mById(t.dataset.id);
  const mine = () => { e.preventDefault(); e.stopPropagation(); };
  if (k === "ArrowUp" || k === "ArrowDown") {
    mine();
    const n = t.id === "msgs" ? all[all.length - 1] : all[i + (k === "ArrowUp" ? -1 : 1)];
    if (n) n.focus(); else if (k === "ArrowUp" && S.more) loadOlder();
  } else if (!m) return;
  else if (/^[rR]$/.test(k) && S.cur.can_send) { mine(); S.reply = m; showReply(); $("text").focus(); }
  else if (/^[eE]$/.test(k) && m.editable) { mine(); chat(() => H.startEdit(m)); }
  else if (/^[aA+]$/.test(k) && S.cur.react === "any") { mine(); chat(() => H.pickReaction(m, t)); }
  else if (/^(Delete|Backspace)$/.test(k) && m.deletable) { mine(); const s = e.shiftKey; chat(() => H.askDelete(m, s)); }
});
const lastMine = () => { for (let i = S.msgs.length - 1; i >= 0; i--) if (S.msgs[i].editable && !S.msgs[i].pending) return S.msgs[i]; };
$("emo").addEventListener("click", () => chat(() => H.emojiButton()));
$("stk").addEventListener("click", () => stks(() => H.stickers($("stk"))));

// ---------- who is typing, and that you are
let typedAt = 0;
function sendTyping() {
  if (!S.cur || !S.cur.can_send || !$("text").value.trim()) return;
  const now = Date.now();
  if (now - typedAt < 8000) return;
  typedAt = now;
  api("/api/channels/" + S.cur.id + "/typing", { method: "POST" }).catch(() => {});
}
function showTyping() {
  const now = Date.now();
  for (const [u, t] of S.typers) if (t.until <= now) S.typers.delete(u);
  const n = [...S.typers.values()].map((t) => "<b>" + esc(t.name) + "</b>");
  $("typing").innerHTML = !n.length ? "" : n.length === 1 ? n[0] + " is typing..." : n.length === 2 ? n[0] + " and " + n[1] + " are typing..." : n.length === 3 ? n[0] + ", " + n[1] + ", and " + n[2] + " are typing..." : "Several people are typing...";
  clearTimeout(showTyping.t);
  if (S.typers.size) showTyping.t = setTimeout(showTyping, 1000);
}

// ---------- files: the button, paste and drop; they wait in the composer until sent
const attach = (list) => { const f = [...list]; if (f.length) chat(() => H.addFiles(f)); };
$("attach").addEventListener("click", () => $("pick").click());
$("pick").addEventListener("change", (e) => { const f = [...e.target.files]; e.target.value = ""; attach(f); });
$("text").addEventListener("paste", (e) => { const f = e.clipboardData && e.clipboardData.files; if (f && f.length) { e.preventDefault(); attach(f); } });
let dragN = 0;
const dragging = (e) => e.dataTransfer && [...e.dataTransfer.types].includes("Files");
$("main").addEventListener("dragenter", (e) => { if (dragging(e)) { e.preventDefault(); dragN++; document.body.classList.add("dragging"); } });
$("main").addEventListener("dragover", (e) => { if (dragging(e)) e.preventDefault(); });
$("main").addEventListener("dragleave", (e) => { if (dragging(e) && --dragN <= 0) { dragN = 0; document.body.classList.remove("dragging"); } });
$("main").addEventListener("drop", (e) => { if (!dragging(e)) return; e.preventDefault(); dragN = 0; document.body.classList.remove("dragging"); attach(e.dataTransfer.files); });

// ---------- keyboard
const rows = () => [...$("nav").querySelectorAll("button")];
function step(dir, unreadOnly) {
  const all = [...new Map([...$("nav").querySelectorAll("[data-chan]")].map((b) => [b.dataset.chan, b])).values()];
  if (!all.length) return;
  let i = all.findIndex((b) => S.cur && b.dataset.chan === S.cur.id);
  for (let n = 0; n < all.length; n++) {
    i = (i + dir + all.length) % all.length;
    const b = all[i];
    if (!unreadOnly || b.classList.contains("unread") || b.querySelector(".badge")) { openChannel(rowInfo(b)); b.scrollIntoView({ block: "nearest" }); return; }
  }
}
function closeTop() {
  if (H.sclose() || H.close()) return true;
  if ($("viewer").classList.contains("on")) { closeViewer(); return true; }
  if (cardFor) { closeCard(); return true; }
  if (document.body.classList.contains("nav")) { document.body.classList.remove("nav"); return true; }
  if (S.reply) { S.reply = null; showReply(); return true; }
  return false;
}
document.addEventListener("keydown", (e) => {
  const k = e.key, inText = e.target.closest && e.target.closest("textarea, input, select");
  if ((e.ctrlKey || e.metaKey) && (k === "k" || k === "K")) { e.preventDefault(); if (narrow.matches) document.body.classList.add("nav"); $("filter").focus(); $("filter").select(); return; }
  if ((e.ctrlKey || e.metaKey) && k === "/") { e.preventDefault(); settings("keys"); return; }
  if (e.altKey && e.code === "KeyU") { e.preventDefault(); setUnreadOnly(!S.unreadOnly); return; }
  if (e.altKey && (k === "ArrowUp" || k === "ArrowDown")) { e.preventDefault(); step(k === "ArrowUp" ? -1 : 1, e.shiftKey); return; }
  if (k === "Escape") {
    if (closeTop()) { e.preventDefault(); return; }
    if (e.target.id === "filter") return;
    const b = $("msgs"); b.scrollTop = b.scrollHeight; $("jump").style.display = "none"; markRead(); return;
  }
  if ((k === "PageUp" || k === "PageDown") && (!inText || e.target.id === "text")) {
    e.preventDefault(); const b = $("msgs"); b.scrollBy(0, (k === "PageUp" ? -1 : 1) * b.clientHeight * 0.85); return;
  }
  // in the channel list: arrows move, right and left open and close a server
  if (e.target.closest && e.target.closest("#nav") && !e.altKey) {
    const all = rows(), i = all.indexOf(e.target);
    if (k === "ArrowDown" || k === "ArrowUp") { e.preventDefault(); const n = all[i + (k === "ArrowDown" ? 1 : -1)]; if (n) n.focus(); else if (k === "ArrowUp") $("filter").focus(); return; }
    if (k === "Home") { e.preventDefault(); all[0].focus(); return; }
    if (k === "End") { e.preventDefault(); all[all.length - 1].focus(); return; }
    if ((k === "f" || k === "F") && e.target.dataset.fav && !e.ctrlKey && !e.metaKey) { e.preventDefault(); toggleFav(e.target.dataset.fav); return; }
    const g = e.target.dataset.guild || (e.target.classList.contains("fav") ? "" : e.target.dataset.guildOf);
    if (g && (k === "ArrowRight" || k === "ArrowLeft")) {
      e.preventDefault();
      if (k === "ArrowLeft" && e.target.dataset.guildOf) { const p = $("nav").querySelector('[data-guild="' + g + '"]'); if (p) p.focus(); return; }
      toggleGuild(g, k === "ArrowRight"); return;
    }
  }
  // a letter typed anywhere else starts a message
  if (!inText && !e.ctrlKey && !e.metaKey && !e.altKey && k.length === 1 && k !== " " && !$("text").disabled && !document.querySelector(".scrim2.on") && !(e.target.closest && e.target.closest("#nav"))) $("text").focus();
});
$("set-btn").addEventListener("click", () => settings());
$("me").addEventListener("click", () => settings("status"));

// ---------- theme: the saved choice, else the system's
const sysLight = matchMedia("(prefers-color-scheme: light)");
function theme() {
  let t = ""; try { t = localStorage.getItem("yaplite.theme") || ""; } catch {}
  document.documentElement.dataset.theme = t || (sysLight.matches ? "light" : "dark");
  document.documentElement.classList.toggle("compact", store.get("compact", false) === true);
}
sysLight.addEventListener("change", theme);

// ---------- live socket; long events come gzipped when the browser can read them
let ws, wsTries = 0, wsEverOpen = false, inbox = Promise.resolve();
const gz = typeof DecompressionStream === "function";
function wsSend(o) { if (ws && ws.readyState === 1) ws.send(JSON.stringify(o)); }
function onEvent(text) {
  let ev; try { ev = JSON.parse(text); } catch { return; }
  if (ev.t === "lists" || ev.t === "hello") { setStatus(ev.status); if (ev.t === "lists") loadLists(); }
  else if (ev.t === "resync") { loadLists(); if (S.cur) refreshLatest(); }
  else onLive(ev);
}
function connect() {
  ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/ws" + (gz ? "?z=1" : ""));
  ws.binaryType = "blob";
  ws.onopen = () => {
    wsTries = 0;
    if (S.cur) wsSend({ op: "view", channel: S.cur.id });
    if (wsEverOpen) { loadLists(); if (S.cur) refreshLatest(); }
    wsEverOpen = true;
  };
  ws.onmessage = (e) => {
    // in order, though unzipping takes a moment
    inbox = inbox.then(async () => onEvent(typeof e.data === "string" ? e.data : await new Response(e.data.stream().pipeThrough(new DecompressionStream("gzip"))).text())).catch(() => {});
  };
  ws.onclose = () => {
    setStatus("offline");
    setTimeout(connect, Math.min(1000 * 2 ** wsTries++, 10000));
  };
}
async function refreshLatest() {
  const epoch = S.epoch;
  try {
    const r = await api("/api/channels/" + S.cur.id + "/messages");
    if (epoch !== S.epoch) return;
    S.msgs = r.messages; S.more = r.more; renderMsgs(true); markRead();
  } catch {}
}

// ---------- start: the lists and the last channel at once
(async () => {
  theme();
  if (store.get("notif", false) || store.get("snd", false)) settings("-");
  renderPeople();
  const last = store.get("last", null);
  // the server sent the newest messages of the channel last open with the page
  try { const f = JSON.parse($("fm").textContent); pre = { id: f.c, at: Date.now(), r: f.r }; } catch {}
  const lists = loadLists();
  if (last && last.id) openChannel(last);
  await lists;
  connect();
})();
