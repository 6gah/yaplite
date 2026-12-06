// The settings panel: looks, notifications, status, access and keys. The page
// loads this (and its style) the first time the panel opens, or at start when
// notifications are on, and it hands back through H. Nothing here edits the
// profile.
(() => {
"use strict";
const css = document.createElement("link");
css.rel = "stylesheet"; css.href = "{{setcss}}";
setCss = new Promise((ok) => { css.onload = css.onerror = ok; });
document.head.append(css);
const JSON_H = { "content-type": "application/json" };
const put = (path, body, method) => api(path, { method: method || "POST", headers: JSON_H, body: JSON.stringify(body) });
const tabs = [["look", "Appearance"], ["note", "Notifications"], ["voice", "Voice"], ["status", "Status"], ["access", "Access"], ["keys", "Keys"]];
let box = null, cur = "look", info = null, from = null;

// ---------- the look
const link = () => document.querySelector('link[href^="/custom.css"]');
function applyCss(v) {
  let l = link();
  if (!v) { if (l) l.remove(); return; }
  if (!l) { l = document.createElement("link"); l.rel = "stylesheet"; document.head.append(l); }
  l.href = "/custom.css?v=" + v;
}
function look(b) {
  const t = (() => { try { return localStorage.getItem("yaplite.theme") || ""; } catch { return ""; } })();
  b.innerHTML = '<h3>Theme</h3><label><select id="s-theme" aria-label="Theme">' + [["", "System"], ["onyx", "Onyx"], ["dark", "Dark"], ["light", "Light"]].map(([v, n]) => '<option value="' + v + '"' + (v === t ? " selected" : "") + ">" + n + "</option>").join("") + "</select></label>" +
    '<h3>Messages</h3><label><input type="checkbox" id="s-pics"' + (S.pics ? " checked" : "") + '> Show pictures in messages</label><label><input type="checkbox" id="s-compact"' + (store.get("compact", false) === true ? " checked" : "") + "> Compact: tighter lists and messages</label>" +
    '<h3>Custom CSS</h3><div class="col"><textarea id="s-css" spellcheck="false" aria-label="Custom CSS" placeholder="/* Paste a theme or your own rules. Saved on the server, for every browser. */"></textarea>' +
    '<div class="row2"><button type="button" class="go" id="s-csave">Save</button><button type="button" class="go quiet" id="s-cclear">Remove</button><span class="note" id="s-cmsg"></span></div>' +
    '<span class="note" id="s-cdir"></span></div>';
  b.querySelector("#s-theme").onchange = (e) => {
    try { if (e.target.value) localStorage.setItem("yaplite.theme", e.target.value); else localStorage.removeItem("yaplite.theme"); } catch {}
    theme();
  };
  b.querySelector("#s-pics").onchange = (e) => { S.pics = e.target.checked; store.set("pics", S.pics); renderMsgs(false); };
  b.querySelector("#s-compact").onchange = (e) => { store.set("compact", e.target.checked); theme(); };
  const ta = b.querySelector("#s-css"), msg = b.querySelector("#s-cmsg");
  ready().then((i) => { ta.value = i.css; b.querySelector("#s-cdir").textContent = i.dir ? "Or put a file named custom.css in " + i.dir + ", or next to the config file." : ""; });
  const save = async (text) => {
    msg.className = "note"; msg.textContent = "Saving...";
    try { const r = await put("/api/settings/css", { css: text }, "PUT"); applyCss(r.v); info.css = text; msg.className = "note ok"; msg.textContent = r.v ? "Saved." : "Removed."; }
    catch (err) { msg.className = "note bad"; msg.textContent = err.message; }
  };
  b.querySelector("#s-csave").onclick = () => save(ta.value);
  b.querySelector("#s-cclear").onclick = () => { ta.value = ""; save(""); };
}

// ---------- notifications: a mention or a DM, while the tab is not in front
let ac = null;
function ping() {
  try {
    ac = ac || new AudioContext();
    const o = ac.createOscillator(), g = ac.createGain(), t = ac.currentTime;
    o.type = "sine"; o.frequency.setValueAtTime(880, t); o.frequency.setValueAtTime(660, t + 0.12);
    g.gain.setValueAtTime(0.0001, t); g.gain.exponentialRampToValueAtTime(0.2, t + 0.02); g.gain.exponentialRampToValueAtTime(0.0001, t + 0.3);
    o.connect(g); g.connect(ac.destination); o.start(t); o.stop(t + 0.32);
  } catch {}
}
const away = () => document.hidden || !document.hasFocus();
// which rooms have something new since the lists last came: [title, body, room to open]
function fresh(was, now) {
  const out = [];
  const w = (list) => new Map((list || []).map((x) => [x.id, x]));
  const wd = w(was.dms), wg = w(was.guilds);
  for (const d of now.dms) {
    const o = wd.get(d.id) || { unread: false, mentions: 0 };
    if (d.muted || d.request) continue;
    if ((d.unread && !o.unread) || d.mentions > o.mentions) if (away() || !S.cur || S.cur.id !== d.id) out.push([d.name, d.group ? "New message in the group" : "New message", d]);
  }
  for (const g of now.guilds) {
    const o = wg.get(g.id);
    if (o && !g.muted && g.mentions > o.mentions) out.push([g.name, "You were mentioned", null]);
  }
  return out;
}
function note(was) {
  if (!was || !was.me || !S.lists.me) return;
  const list = fresh(was, S.lists);
  if (!list.length) return;
  if (store.get("snd", false)) ping();
  if (store.get("notif", false) && away() && typeof Notification === "function" && Notification.permission === "granted") {
    for (const [title, body, room] of list.slice(0, 3)) {
      try {
        const n = new Notification(title, { body, tag: "yaplite-" + (room ? room.id : title), icon: "/favicon.svg" });
        n.onclick = () => { window.focus(); n.close(); if (room) openChannel({ id: room.id, name: room.name, guild: null, dm: true }); };
      } catch {}
    }
  }
}
function wire() { S.note = store.get("notif", false) || store.get("snd", false) ? note : null; }
function notes(b) {
  const can = typeof Notification === "function";
  b.innerHTML = '<h3>Desktop notifications</h3><label><input type="checkbox" id="s-notif"' + (store.get("notif", false) ? " checked" : "") + (can ? "" : " disabled") + '> Notify me of DMs and mentions while this tab is in the background</label>' +
    '<span class="note" id="s-nmsg">' + (can ? (Notification.permission === "denied" ? "The browser blocks notifications for this site: allow them in its site settings." : "The browser asks once.") : "This browser has no notifications.") + "</span>" +
    '<h3>Sound</h3><label><input type="checkbox" id="s-snd"' + (store.get("snd", false) ? " checked" : "") + '> Play a sound for a new DM or mention, a call ringing, and people joining or leaving a call</label><div class="row2"><button type="button" class="go quiet" id="s-test">Test</button></div>' +
    '<span class="note">Notifications work while the page is open in a tab or window, and not when it is closed.</span>';
  const msg = b.querySelector("#s-nmsg");
  b.querySelector("#s-notif").onchange = async (e) => {
    if (e.target.checked && can && Notification.permission !== "granted") {
      const p = await Notification.requestPermission().catch(() => "denied");
      if (p !== "granted") { e.target.checked = false; msg.textContent = "Not allowed: the browser did not give permission."; msg.className = "note bad"; }
    }
    store.set("notif", e.target.checked); wire();
  };
  b.querySelector("#s-snd").onchange = (e) => { store.set("snd", e.target.checked); wire(); if (e.target.checked) ping(); };
  b.querySelector("#s-test").onclick = () => {
    ping();
    if (can && Notification.permission === "granted") try { new Notification("yaplite", { body: "This is a test.", icon: "/favicon.svg" }); } catch {}
  };
}

// ---------- voice: how the microphone opens in a call, and its sensitivity
const KEYNAME = { Backquote: "` (backtick)", Space: "Space", Escape: "Escape" };
const keyName = (c) => KEYNAME[c] || c.replace(/^(Key|Digit)/, "");
const vcGet = () => ({ mode: "vad", key: "Backquote", delay: 200, db: -50, ...store.get("vc", {}) });
let stopMeter = null;
function voice(b) {
  const v = vcGet();
  const save = () => { store.set("vc", v); if (H.voice) H.voice(); };
  b.innerHTML = '<h3>Input mode</h3><label><input type="radio" name="s-vm" value="vad"' + (v.mode === "vad" ? " checked" : "") + '> Voice activity: the microphone opens when you speak</label>' +
    '<label><input type="radio" name="s-vm" value="ptt"' + (v.mode === "ptt" ? " checked" : "") + "> Push to talk: hold a key to speak</label>" +
    '<div class="col" id="s-ptt"><h3>Push to talk key</h3><div class="row2"><button type="button" class="go quiet" id="s-key"></button></div>' +
    '<span class="note">The key works while this page is in front, not while it is in the background or closed. It does not open the microphone while you type in a box, unless it is a function or modifier key.</span>' +
    '<h3>Release delay</h3><label><input type="range" id="s-delay" min="0" max="1000" step="50" class="grow" aria-label="Release delay"><output id="s-dv"></output></label></div>' +
    '<div class="col" id="s-sens"><h3>Input sensitivity</h3><label><input type="range" id="s-db" min="-80" max="-10" step="1" class="grow" aria-label="Input sensitivity"><output id="s-dbv"></output></label>' +
    '<div class="meter" id="s-meter" aria-hidden="true"><i id="s-lvl"></i><b id="s-thr"></b></div>' +
    '<div class="row2"><button type="button" class="go quiet" id="s-mt">Test microphone</button><span class="note" id="s-mm">The microphone opens when the bar passes the mark.</span></div></div>' +
    '<h3>Volume</h3><span class="note">In a call, right-click (or long-press) a person to set their volume from 0 to 200%, or mute them for you only.</span>';
  const $$ = (q) => b.querySelector(q);
  const sync = () => {
    $$("#s-ptt").hidden = v.mode !== "ptt"; $$("#s-sens").hidden = v.mode === "ptt";
    $$("#s-key").textContent = keyName(v.key); $$("#s-delay").value = v.delay; $$("#s-dv").textContent = v.delay + " ms";
    $$("#s-db").value = v.db; $$("#s-dbv").textContent = v.db + " dB";
    $$("#s-thr").style.left = (v.db + 80) / 80 * 100 + "%";
  };
  sync();
  for (const r of b.querySelectorAll("[name=s-vm]")) r.onchange = () => { v.mode = r.value; save(); sync(); };
  $$("#s-delay").oninput = (e) => { v.delay = +e.target.value; save(); sync(); };
  $$("#s-db").oninput = (e) => { v.db = +e.target.value; save(); sync(); };
  $$("#s-key").onclick = () => {
    const k = $$("#s-key"); k.textContent = "Press a key...";
    const on = (e) => { e.preventDefault(); e.stopPropagation(); document.removeEventListener("keydown", on, true); if (e.code !== "Escape") { v.key = e.code; save(); } sync(); };
    document.addEventListener("keydown", on, true);
  };
  $$("#s-mt").onclick = async () => {
    if (stopMeter) { stopMeter(); return; }
    const mm = $$("#s-mm"), lvl = $$("#s-lvl"), thr = $$("#s-thr"), btn = $$("#s-mt");
    let ctx, stream, raf = 0;
    stopMeter = () => { stopMeter = null; cancelAnimationFrame(raf); if (stream) for (const t of stream.getTracks()) t.stop(); if (ctx) ctx.close().catch(() => {}); lvl.style.width = "0"; lvl.classList.remove("on"); btn.textContent = "Test microphone"; };
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 } });
      if (!stopMeter) { for (const t of stream.getTracks()) t.stop(); return; }
      ctx = new AudioContext();
      const an = ctx.createAnalyser(); an.fftSize = 1024;
      ctx.createMediaStreamSource(stream).connect(an);
      const buf = new Float32Array(an.fftSize);
      btn.textContent = "Stop test"; mm.textContent = "The microphone opens when the bar passes the mark.";
      const tick = () => {
        an.getFloatTimeDomainData(buf);
        let p = 0; for (let i = 0; i < buf.length; i++) p += buf[i] * buf[i];
        const db = 10 * Math.log10(Math.max(p / buf.length, 1e-10));
        lvl.style.width = Math.max(0, Math.min(100, (db + 80) / 80 * 100)) + "%";
        lvl.classList.toggle("on", db > v.db);
        raf = requestAnimationFrame(tick);
      };
      tick();
    } catch (e) {
      stopMeter && stopMeter();
      mm.className = "note bad"; mm.textContent = window.isSecureContext ? "No microphone to test." : "The microphone needs HTTPS.";
    }
  };
}

// ---------- status
function status(b) {
  b.innerHTML = '<h3>Status</h3><label><select id="s-st" aria-label="Status"><option value="online">Online</option><option value="idle">Idle</option><option value="dnd">Do not disturb</option><option value="invisible">Invisible</option></select></label>' +
    '<h3>Custom status</h3><input type="text" id="s-tx" maxlength="128" placeholder="What are you up to?" aria-label="Custom status"><div class="row2"><button type="button" class="go" id="s-ssave">Save</button><span class="note" id="s-smsg"></span></div>' +
    '<span class="note">This is your Discord status, on every device.</span>';
  const st = b.querySelector("#s-st"), tx = b.querySelector("#s-tx"), msg = b.querySelector("#s-smsg");
  ready().then((i) => { st.value = i.status; tx.value = i.text; });
  b.querySelector("#s-ssave").onclick = async () => {
    msg.className = "note"; msg.textContent = "Saving...";
    try { const r = await put("/api/status", { status: st.value, text: tx.value }); info.status = r.status; info.text = r.text; msg.className = "note ok"; msg.textContent = "Saved."; }
    catch (err) { msg.className = "note bad"; msg.textContent = err.message; }
  };
}

// ---------- access
function access(b) {
  b.innerHTML = '<h3>Other browsers</h3><div class="col"><span>Log out every other browser, and cancel every login link given out. This browser stays in.</span><div class="row2"><button type="button" class="go" id="s-out">Log out other browsers</button><span class="note" id="s-omsg"></span></div></div>' +
    '<h3>Use on my phone</h3><div class="col" id="s-ph"><span class="note">Loading...</span></div>' +
    '<h3>Start with my PC</h3><div class="col" id="s-au"><span class="note">Loading...</span></div>';
  const omsg = b.querySelector("#s-omsg");
  b.querySelector("#s-out").onclick = async () => {
    if (!confirm("Log out every other browser? Anyone with an old login link needs a new one.")) return;
    try { await put("/api/access/others", {}); omsg.className = "note ok"; omsg.textContent = "Done. Get a new login link with: yaplite login-url"; }
    catch (err) { omsg.className = "note bad"; omsg.textContent = err.message; }
  };
  ready().then((i) => { phone(b.querySelector("#s-ph"), i.phone); auto(b.querySelector("#s-au"), i.autostart); });
}
function phone(el, p) {
  if (!p.installed && p.state === "off") {
    el.innerHTML = '<span>This opens a private web address for a while, so your phone can reach yaplite from anywhere. It needs the free <b>cloudflared</b> program, which is not installed.</span><span class="note">Install it: on Arch <code>pacman -S cloudflared</code>, with Homebrew <code>brew install cloudflared</code>, on Windows <code>winget install Cloudflare.cloudflared</code>, or download it from developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads. Then press the button again.</span><div class="row2"><button type="button" class="go quiet" id="s-ph1">Check again</button></div>';
    el.querySelector("#s-ph1").onclick = () => ready(true).then((i) => phone(el, i.phone));
    return;
  }
  if (p.state === "on") {
    el.innerHTML = '<span>On. Scan this with your phone camera, or open the address:</span><div class="qr">' + (p.qr || "") + '</div><span class="note">Only you can use this link: it logs in whoever opens it, so keep it to yourself. <code>' + esc(p.url) + '</code></span><div class="row2"><button type="button" class="go quiet" id="s-ph1">Turn off</button><span class="note" id="s-pmsg"></span></div>';
    el.querySelector("#s-ph1").onclick = () => phoneSet(el, false);
    return;
  }
  el.innerHTML = '<span>Opens a private web address for a while, with a QR code to scan. It closes when you turn it off or close yaplite.</span><div class="row2"><button type="button" class="go" id="s-ph1">Use on my phone</button><span class="note" id="s-pmsg"></span></div>';
  el.querySelector("#s-ph1").onclick = () => phoneSet(el, true);
}
async function phoneSet(el, on) {
  const btn = el.querySelector("#s-ph1"), msg = el.querySelector("#s-pmsg");
  btn.disabled = true; if (msg) { msg.className = "note"; msg.textContent = on ? "Starting, this takes a few seconds..." : ""; }
  try { const p = await put("/api/phone", { on }); info.phone = p; phone(el, p); }
  catch (err) { btn.disabled = false; if (msg) { msg.className = "note bad"; msg.textContent = err.message; } }
}
function auto(el, a) {
  el.innerHTML = '<label><input type="checkbox" id="s-au1"' + (a.on ? " checked" : "") + (a.can ? "" : " disabled") + "> Start yaplite when I sign in to this computer</label>" + (a.note ? '<span class="note">' + esc(a.note) + "</span>" : "");
  const c = el.querySelector("#s-au1");
  c.onchange = async () => {
    try { const r = await put("/api/settings/autostart", { on: c.checked }, "PUT"); info.autostart = r; }
    catch (err) { c.checked = !c.checked; toast(err.message); }
  };
}

// ---------- keys
const KEYS = [["Ctrl+K", "Find a channel; Enter opens the first match"], ["Ctrl+/", "This list"], ["Alt+Up / Alt+Down", "Previous / next channel"], ["Alt+Shift+Up / Down", "Previous / next unread channel"], ["Up / Down", "Move in the channel list"], ["F", "Pin or unpin the focused row (or long-press on a phone)"], ["Alt+U", "Show only unread, and your favorites"], ["Right / Left", "Open / close a server"], ["Page Up / Page Down", "Scroll the messages"], ["Escape", "Close, cancel the reply, or mark read and jump to the end"], ["Enter / Shift+Enter", "Send / new line"], ["Any letter", "Start typing a message"], ["Up in an empty box", "Edit your last message"], ["@ # :ab", "Suggest people and roles, channels, emoji; Up / Down, Enter or Tab picks"], ["Up / Down in the messages", "Move between messages (Tab reaches them)"], ["E / R / A / Delete", "On a message: edit, reply, react, delete (Shift: no question)"]];
function keys(b) { b.innerHTML = "<dl>" + KEYS.map(([k, d]) => "<dt>" + esc(k) + "</dt><dd>" + esc(d) + "</dd>").join("") + "</dl>"; }

// ---------- the dialog
const ready = (again) => (!again && info ? Promise.resolve(info) : api("/api/settings").then((i) => (info = i)));
const views = { look, note: notes, voice, status, access, keys };
function show(tab) {
  cur = views[tab] ? tab : "look";
  if (stopMeter) stopMeter();
  for (const t of box.querySelectorAll(".tabs [data-t]")) t.setAttribute("aria-selected", t.dataset.t === cur);
  const b = box.querySelector(".body"); b.scrollTop = 0;
  views[cur](b);
}
function open(tab) {
  if (!box) {
    box = document.createElement("div");
    box.id = "set"; box.className = "scrim2"; box.setAttribute("role", "dialog"); box.setAttribute("aria-label", "Settings");
    box.innerHTML = '<div class="sheet"><div class="tabs" role="tablist">' + tabs.map(([t, n]) => '<button type="button" role="tab" data-t="' + t + '">' + n + "</button>").join("") + '<button type="button" class="x" aria-label="Close settings">&#10005;</button></div><div class="body"></div></div>';
    document.body.append(box);
    box.addEventListener("click", (e) => {
      if (e.target === box || e.target.closest(".x")) close(true);
      else { const t = e.target.closest("[data-t]"); if (t) show(t.dataset.t); }
    });
  }
  from = document.activeElement; info = null;
  box.classList.add("on");
  show(tab || cur);
  box.querySelector('[aria-selected=true]').focus();
}
function close(back) {
  if (!box || !box.classList.contains("on")) return false;
  box.classList.remove("on");
  if (stopMeter) stopMeter();
  if (back && from && document.contains(from)) from.focus();
  return true;
}
H.sclose = () => close(true);
H.settings = (tab) => { if (tab !== "-") open(tab); };
wire();
})();
