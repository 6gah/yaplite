// The sticker picker and the player for moving stickers, which the page loads
// the first time either is used. The list of stickers is asked for when the
// picker opens, and its pictures load as they scroll into view. A Lottie
// sticker is a still picture until it is clicked: then the player (its own
// file) and the animation load, once. It shares the page's names ($, S, api,
// ...) and hands what the page calls back through H.
(() => {
"use strict";
const css = document.createElement("link");
css.rel = "stylesheet"; css.href = "{{stkcss}}";
const cssP = new Promise((ok) => { css.onload = css.onerror = ok; });
document.head.append(css);
document.body.insertAdjacentHTML("beforeend",
  '<div id="spicker" role="dialog" aria-label="Stickers"><input id="ssearch" type="search" placeholder="Find a sticker" autocomplete="off" aria-label="Find a sticker"><div id="sbody"></div></div>');
const el = $("spicker"), body = $("sbody"), search = $("ssearch");
const phone = matchMedia("(max-width: 760px)");
const LISTS = {};
let on = false, from = null, anchor = null, sets = [];
const small = () => dpr() > 1.25 ? 160 : 96;

// ---------- the picker
const tile = (s) => '<button type="button" data-s="' + s[0] + '" title="' + esc(s[1]) + '" aria-label="' + esc(s[1]) + '"><img loading="lazy" decoding="async" alt="" width="72" height="72" src="/img?k=' + s[0] + "&f=" + s[2] + "&s=" + small() + '"></button>';
function render() {
  const q = search.value.trim().toLowerCase();
  const h = sets.map((x) => {
    const l = q ? x.stickers.filter((s) => (s[1] + " " + s[3]).toLowerCase().includes(q)) : x.stickers;
    return l.length ? '<div class="ssec"><h3>' + esc(x.name) + '</h3><div class="sgrid">' + l.map(tile).join("") + "</div></div>" : "";
  }).join("");
  body.innerHTML = h || '<div class="empty">' + (q ? "No stickers found" : "No stickers here") + "</div>";
}
// the list is per server (what this account may send differs), kept until the page reloads
function list() {
  const k = S.cur.guild || "@me";
  return LISTS[k] || (LISTS[k] = api("/api/channels/" + S.cur.id + "/stickers").then((r) => r.sets).catch(() => { delete LISTS[k]; return null; }));
}
async function open(btn) {
  if (on && anchor === btn) { close(true); return; }
  close(false);
  await cssP;
  on = true; from = document.activeElement; anchor = btn;
  if (!phone.matches) {
    const r = btn.getBoundingClientRect(), w = 352, h = Math.min(380, innerHeight - 16);
    el.style.width = w + "px"; el.style.height = h + "px";
    el.style.left = Math.max(8, Math.min(r.right - w, innerWidth - w - 8)) + "px";
    el.style.top = Math.max(8, r.bottom + 6 + h > innerHeight - 8 ? r.top - h - 6 : r.bottom + 6) + "px";
  } else el.style.cssText = "";
  el.classList.add("on"); search.value = ""; body.innerHTML = '<div class="empty">Loading</div>'; search.focus();
  const id = S.cur.id, got = await list();
  if (!on || !S.cur || S.cur.id !== id) return;
  if (!got) { body.innerHTML = '<div class="empty">Stickers did not load</div>'; return; }
  sets = got; render();
}
function close(back) {
  if (!on) return;
  on = false; el.classList.remove("on");
  if (back) { const f = from && document.contains(from) ? from : $("text"); if (!f.disabled) f.focus(); }
}
async function send(id) {
  const c = S.cur, reply = S.reply; if (!c) return;
  close(true);
  try {
    await api("/api/channels/" + c.id + "/sticker", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ sticker: id, reply_to: reply ? reply.id : null }) });
    if (S.reply === reply) { S.reply = null; showReply(); }
  } catch (err) { toast(err.message); }
}
search.addEventListener("input", render);
el.addEventListener("click", (e) => { const b = e.target.closest("[data-s]"); if (b) send(b.dataset.s); });
el.addEventListener("keydown", (e) => {
  const k = e.key, cells = [...body.querySelectorAll(".sgrid button")], i = cells.indexOf(document.activeElement);
  if (!/^Arrow/.test(k) || !cells.length) return;
  if (e.target === search) { if (k === "ArrowDown") { e.preventDefault(); cells[0].focus(); } return; }
  if (i < 0) return;
  e.preventDefault();
  const cols = Math.max(1, Math.round(body.querySelector(".sgrid").clientWidth / cells[0].offsetWidth));
  if (k === "ArrowUp" && i < cols) { search.focus(); return; }
  cells[Math.max(0, Math.min(cells.length - 1, i + ({ ArrowLeft: -1, ArrowRight: 1, ArrowUp: -cols, ArrowDown: cols })[k]))].focus();
});
document.addEventListener("mousedown", (e) => { if (on && !e.target.closest("#spicker") && !(anchor && anchor.contains(e.target))) close(false); });
// Escape closes the picker before anything else does
document.addEventListener("keydown", (e) => { if (on && e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(true); } }, true);
H.stickers = open;

// ---------- moving stickers: a GIF is asked for moving, a Lottie one is played
let lot = null;
const live = new Set();
const stop = (b) => {
  const a = b._a; delete b.dataset.on;
  if (a) { a.destroy(); live.delete(a); b.lastElementChild.remove(); b.firstElementChild.hidden = false; b._a = null; }
  else { const i = b.firstElementChild; i.src = i.src.replace("&a=1", ""); }
};
H.play = async (b) => {
  for (const a of live) if (!a.container.isConnected) { a.destroy(); live.delete(a); }
  if (b.dataset.on) { stop(b); return; }
  const [f, id] = b.dataset.stk.split(":"), img = b.firstElementChild;
  b.dataset.on = "1";
  if (f === "4") { img.src += "&a=1"; return; }
  try {
    lot ||= load("{{lottie}}").then(() => window.lottie);
    const [L, data] = await Promise.all([lot, fetch("/img?k=" + id + "&f=3&j=1", { credentials: "same-origin" }).then((r) => { if (!r.ok) throw 0; return r.json(); })]);
    if (!b.dataset.on || !b.isConnected) return;
    const box = document.createElement("div");
    img.hidden = true; b.append(box);
    b._a = L.loadAnimation({ container: box, renderer: "canvas", loop: true, autoplay: true, animationData: data, rendererSettings: { clearCanvas: true } });
    b._a.container = box; live.add(b._a);
  } catch { lot = null; delete b.dataset.on; toast("Could not play that sticker."); }
};
})();
