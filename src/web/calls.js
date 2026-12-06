// Voice calls: the server is in the call, and this bridges the browser's
// microphone and speakers to it over /calls/ws, Opus both ways through
// WebCodecs where the browser has it, else 16 kHz PCM. The page loads this
// (and its style and sound worklet) when a call is joined; it is kept for
// good under a name made of its hash. It shares the page's names ($, S,
// toast, esc, renderNav) and hands what the page calls back through H.
(() => {
"use strict";
const css = document.createElement("link");
css.rel = "stylesheet"; css.href = "{{callscss}}";
document.head.append(css);
const WORKLET = "{{worklet}}";
const FRAME = 960;
const ico = (d) => '<svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"><path fill="currentColor" d="' + d + '"/><path class="x" d="M3 3l18 18" stroke="currentColor" stroke-width="2.2"/></svg>';
const MIC = "M12 15a3.5 3.5 0 0 0 3.5-3.5v-6a3.5 3.5 0 0 0-7 0v6A3.5 3.5 0 0 0 12 15zm6-3.5h-1.8a4.2 4.2 0 0 1-8.4 0H6a6 6 0 0 0 5 5.9V20H8v2h8v-2h-3v-2.6a6 6 0 0 0 5-5.9z";
const PHONES = "M12 3a9 9 0 0 0-9 9v6a3 3 0 0 0 3 3h2v-8H5v-1a7 7 0 0 1 14 0v1h-3v8h2a3 3 0 0 0 3-3v-6a9 9 0 0 0-9-9z";
const HANG = "M12 9c-2.6 0-5 .5-7.3 1.4-.8.3-1.3 1-1.3 1.9v2.4c0 .7.6 1.3 1.3 1.3.4 0 3.6-.9 3.6-.9.6-.2 1-.7 1-1.3v-1.6a12 12 0 0 1 5.4 0v1.6c0 .6.4 1.1 1 1.3 0 0 3.2.9 3.6.9.7 0 1.3-.6 1.3-1.3v-2.4c0-.9-.5-1.6-1.3-1.9C17 9.5 14.6 9 12 9z";
$("prefs").insertAdjacentHTML("beforebegin",
  '<section id="call" aria-label="Voice call" hidden><div class="crow"><div class="cinfo"><b id="cst">Voice Connected</b><span id="cwhere"></span></div>' +
  '<button type="button" id="cleave" class="cbtn red" title="Disconnect" aria-label="Disconnect">' + ico(HANG) + "</button></div>" +
  '<div class="crow"><span id="cme"></span><button type="button" id="cmute" class="cbtn" aria-pressed="false" title="Mute" aria-label="Mute">' + ico(MIC) + "</button>" +
  '<button type="button" id="cdeaf" class="cbtn" aria-pressed="false" title="Deafen" aria-label="Deafen">' + ico(PHONES) + "</button></div>" +
  '<div id="cppl"></div><div id="cnote" role="status"></div></section>');
$("ppl-btn").insertAdjacentHTML("beforebegin", '<button type="button" id="ctop" title="In a call" aria-label="Show the call" hidden>' + ico(HANG) + "</button>");

// away: another tab or device has the call's sound, until "Use it here"
let ws, tries = 0, st = { phase: "idle" }, spk = new Set(), want = null, said = "", away = false;
// the sound: context, worklets, microphone, Opus coders
let A = null;
const me = () => S.lists.me && S.lists.me.id;
function send(o) { if (ws && ws.readyState === 1) ws.send(typeof o === "string" || o instanceof Uint8Array || o instanceof Int16Array ? o : JSON.stringify(o)); }
function connect() {
  ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/calls/ws");
  ws.binaryType = "arraybuffer";
  ws.onopen = () => {
    tries = 0;
    if (want) { send({ op: "join", guild: want[0], channel: want[1] }); want = null; }
    sendMic(); sendVols();
    if (A && A.codecs) send(A.codecs);
  };
  ws.onmessage = (e) => {
    if (typeof e.data !== "string") { heard(e.data); return; }
    let ev; try { ev = JSON.parse(e.data); } catch { return; }
    if (ev.t === "call") { if (ev.owned && !A && !want) { away = true; note("The call's sound is on another tab or device.", "Use it here"); } setState(ev.call); }
    else if (ev.t === "speaking") { spk = new Set(ev.users); rings(); }
    else if (ev.t === "members") people(ev.users, ev.ringing || []);
    else if (ev.t === "audio" && !ev.on) { stopAudio(); away = true; note("The call's sound moved to another tab or device.", "Use it here"); }
  };
  ws.onclose = () => setTimeout(connect, Math.min(1000 * 2 ** tries++, 10000));
}
function setState(c) {
  const was = st.phase;
  st = c;
  const on = c.phase !== "idle";
  $("call").hidden = !on; $("ctop").hidden = !on;
  if (on) {
    $("cst").textContent = c.phase === "joining" ? "Connecting" : "Voice Connected";
    $("call").classList.toggle("joining", c.phase === "joining");
    $("cwhere").textContent = c.name + " / " + c.server;
    $("cme").textContent = S.lists.me ? S.lists.me.name : "";
    for (const [id, v] of [["cmute", c.muted || c.deafened], ["cdeaf", c.deafened]]) { $(id).setAttribute("aria-pressed", v); $(id).classList.toggle("on", v); }
    $("cmute").title = c.muted ? "Unmute" : "Mute"; $("cdeaf").title = c.deafened ? "Undeafen" : "Deafen";
    if (!A && !away) startAudio();
    if (c.phase === "connected" && was !== "connected") { prev = null; chime("join"); }
  } else if (was !== "idle") { stopAudio(); spk.clear(); away = false; note(""); prev = null; people([], []); if (was === "connected") chime("leave"); pttSet(false); }
  if (c.error && c.error !== said) toast(c.error);
  said = c.error || "";
  if (was !== c.phase) rings();
}
// rings on who speaks, and the call's channel marked, also after the list redraws
function rings() {
  for (const el of $("nav").querySelectorAll("[data-vu]")) el.classList.toggle("spk", spk.has(el.dataset.vu) && el.closest("#nav") && st.phase === "connected");
  for (const el of $("nav").querySelectorAll("[data-vc],[data-chan]")) el.classList.toggle("incall", (el.dataset.vc || el.dataset.chan) === st.channel && st.phase !== "idle");
  for (const el of $("cppl").querySelectorAll("[data-vu]")) el.classList.toggle("spk", spk.has(el.dataset.vu));
  $("cme").classList.toggle("spk", spk.has(me()));
  $("dmcall").classList.toggle("on", st.phase !== "idle" && !!S.cur && S.cur.id === st.channel);
  ringCheck();
}
new MutationObserver(rings).observe($("nav"), { childList: true });
function note(text, act) {
  $("cnote").innerHTML = text ? esc(text) + (act ? ' <button type="button">' + esc(act) + "</button>" : "") : "";
}
$("cnote").addEventListener("click", (e) => { if (e.target.closest("button")) { note(""); away = false; if (A) A.ctx.resume(); else startAudio(); } });
$("cmute").addEventListener("click", () => {
  // unmuting while deafened undeafens too, as in Discord
  if (st.deafened) send({ op: "deaf", on: false });
  send({ op: "mute", on: !(st.muted || st.deafened) });
});
$("cdeaf").addEventListener("click", () => send({ op: "deaf", on: !st.deafened }));
$("cleave").addEventListener("click", () => { send({ op: "leave" }); stopAudio(); });
$("ctop").addEventListener("click", () => document.body.classList.add("nav"));

const opusOk = async (K, cfg) => { try { return typeof K === "function" && (await K.isConfigSupported(cfg)).supported; } catch { return false; } };
async function startAudio() {
  const a = A = { ctx: new AudioContext({ latencyHint: "interactive" }), t: 0 };
  try {
    await a.ctx.audioWorklet.addModule(WORKLET);
    if (A !== a) return;
    a.play = new AudioWorkletNode(a.ctx, "yl-play", { numberOfInputs: 0, outputChannelCount: [2] });
    a.play.connect(a.ctx.destination);
    const dcfg = { codec: "opus", sampleRate: 48000, numberOfChannels: 2 };
    if (await opusOk(window.AudioDecoder, dcfg)) {
      a.dec = new AudioDecoder({ output: (d) => {
        const L = new Float32Array(d.numberOfFrames), R = new Float32Array(d.numberOfFrames);
        d.copyTo(L, { planeIndex: 0, format: "f32-planar" }); d.copyTo(R, { planeIndex: 1, format: "f32-planar" }); d.close();
        a.play.port.postMessage([L, R], [L.buffer, R.buffer]);
      }, error: () => {} });
      a.dec.configure(dcfg);
    }
    const ecfg = { codec: "opus", sampleRate: 48000, numberOfChannels: 1, bitrate: 32000 };
    if (await opusOk(window.AudioEncoder, ecfg)) {
      a.enc = new AudioEncoder({ output: (chunk) => { const b = new Uint8Array(chunk.byteLength); chunk.copyTo(b); send(b); }, error: () => {} });
      a.enc.configure(ecfg);
    }
    try {
      a.mic = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 } });
    } catch (e) {
      note(window.isSecureContext ? "No microphone: you can listen only." : "The microphone needs HTTPS: you can listen only.");
    }
    if (A !== a) { stopAudio(a); return; }
    if (a.mic) {
      const rec = new AudioWorkletNode(a.ctx, "yl-rec", { numberOfOutputs: 1 });
      const sink = a.ctx.createGain(); sink.gain.value = 0;
      a.ctx.createMediaStreamSource(a.mic).connect(rec); rec.connect(sink); sink.connect(a.ctx.destination);
      rec.port.onmessage = (e) => up(a, e.data);
    }
    a.codecs = { op: "audio", up: a.enc ? "opus" : "pcm", down: a.dec ? "opus" : "pcm" };
    send(a.codecs);
    if (a.ctx.state !== "running") { await a.ctx.resume().catch(() => {}); if (a.ctx.state !== "running") note("The browser is holding the sound back.", "Turn on sound"); }
  } catch (e) {
    note("Could not start the sound: " + (e && e.message || e), "Try again");
    stopAudio(a);
  }
}
// one 20 ms microphone frame: nothing goes while muted
function up(a, f) {
  if (st.phase !== "connected" || st.muted || st.deafened || !ws || ws.readyState !== 1) return;
  if (vc().mode === "ptt" && !held) return;
  if (a.enc) {
    a.enc.encode(new AudioData({ format: "f32-planar", sampleRate: 48000, numberOfFrames: FRAME, numberOfChannels: 1, timestamp: a.t, data: f }));
    a.t += 20000;
  } else {
    const o = new Int16Array(FRAME / 3);
    for (let i = 0; i < o.length; i++) o[i] = Math.max(-1, Math.min(1, (f[3 * i] + f[3 * i + 1] + f[3 * i + 2]) / 3)) * 32767;
    send(new Uint8Array(o.buffer));
  }
}
// one 20 ms frame of the call
function heard(buf) {
  const a = A;
  if (!a || !a.play || st.deafened) return;
  if (a.dec) {
    if (a.dec.state === "configured") a.dec.decode(new EncodedAudioChunk({ type: "key", timestamp: a.t2 = (a.t2 || 0) + 20000, data: buf }));
    return;
  }
  const s = new Int16Array(buf), n = s.length * 3, L = new Float32Array(n);
  for (let i = 0; i < s.length; i++) {
    const x = s[i] / 32768, y = (i + 1 < s.length ? s[i + 1] : s[i]) / 32768;
    L[3 * i] = x; L[3 * i + 1] = x + (y - x) / 3; L[3 * i + 2] = x + 2 * (y - x) / 3;
  }
  const R = L.slice();
  a.play.port.postMessage([L, R], [L.buffer, R.buffer]);
}
function stopAudio(a) {
  a = a || A;
  if (!a) return;
  if (a === A) A = null;
  if (a.mic) for (const t of a.mic.getTracks()) t.stop();
  for (const c of [a.enc, a.dec]) if (c && c.state !== "closed") try { c.close(); } catch {}
  a.ctx.close().catch(() => {});
}


// ---------- who is in the call, with a volume of their own each
const vc = () => ({ mode: "vad", key: "Backquote", delay: 200, db: -50, ...store.get("vc", {}) });
let prev = null, vols = store.get("vol", {});
const gain = (id) => { const v = vols[id]; return !v ? 1 : v.m ? 0 : v.v; };
function sendVols() { const map = {}; for (const id in vols) map[id] = gain(id); send({ op: "vols", map }); }
function people(list, ringing) {
  const el = $("cppl");
  el.innerHTML = list.map((p) => '<div class="cm" data-vu="' + esc(p.id) + '" title="Right-click for volume">' + avatar(p.avatar, p.name, "sm", 24) + "<span>" + esc(p.name) + "</span>" + (gain(p.id) === 0 && p.id !== me() ? "<i>&#128263;</i>" : p.deaf ? "<i>&#127911;</i>" : p.muted ? "<i>&#128263;</i>" : "") + "</div>").join("") +
    ringing.map((p) => '<div class="cm ringing">' + avatar(p.avatar, p.name, "sm", 24) + "<span>" + esc(p.name) + "</span><i>Calling...</i></div>").join("");
  rings();
  // someone else came or went: a small sound, not for the first look at who is there
  if (st.phase === "connected") {
    const ids = new Set(list.map((p) => p.id));
    if (prev) { for (const id of ids) if (!prev.has(id) && id !== me()) { chime("join"); break; } for (const id of prev) if (!ids.has(id) && id !== me()) { chime("leave"); break; } }
    prev = ids;
  }
}
let pop = null;
function closePop() { if (pop) { pop.remove(); pop = null; } }
function volume(id, name, x, y) {
  closePop();
  const v = vols[id] || { v: 1, m: false };
  pop = document.createElement("div");
  pop.id = "vol"; pop.setAttribute("role", "dialog"); pop.setAttribute("aria-label", "Volume of " + name);
  pop.innerHTML = "<b>" + esc(name) + '</b><label>Volume <input type="range" min="0" max="200" step="5" aria-label="Volume"><output></output></label><label><input type="checkbox"> Mute for me</label><button type="button">Reset</button>';
  document.body.append(pop);
  const r = pop.querySelector("input[type=range]"), o = pop.querySelector("output"), m = pop.querySelector("input[type=checkbox]");
  const draw = () => { r.value = Math.round(v.v * 100); o.textContent = Math.round(v.v * 100) + "%"; m.checked = v.m; r.disabled = v.m; };
  const set = () => { if (v.v === 1 && !v.m) delete vols[id]; else vols[id] = v; store.set("vol", vols); sendVols(); draw(); };
  r.oninput = () => { v.v = r.value / 100; set(); };
  m.onchange = () => { v.m = m.checked; set(); };
  pop.querySelector("button").onclick = () => { v.v = 1; v.m = false; set(); };
  draw();
  const w = pop.offsetWidth, h = pop.offsetHeight;
  pop.style.left = Math.max(8, Math.min(x, innerWidth - w - 8)) + "px"; pop.style.top = Math.max(8, Math.min(y, innerHeight - h - 8)) + "px";
  r.focus();
}
const person = (e) => { const el = e.target.closest("[data-vu]"); return el && el.dataset.vu !== me() ? el : null; };
function menu(el, x, y) { volume(el.dataset.vu, (el.querySelector("span:not(.av)") || {}).textContent || "", x, y); }
document.addEventListener("contextmenu", (e) => { const el = person(e); if (el) { e.preventDefault(); menu(el, e.clientX, e.clientY); } });
let lt = 0;
document.addEventListener("touchstart", (e) => {
  const el = person(e); clearTimeout(lt);
  if (el) { const t = e.touches[0]; lt = setTimeout(() => { if (navigator.vibrate) navigator.vibrate(15); menu(el, t.clientX, t.clientY); }, 500); }
}, { passive: true });
for (const t of ["touchend", "touchmove", "touchcancel"]) document.addEventListener(t, () => clearTimeout(lt), { passive: true });
document.addEventListener("pointerdown", (e) => { if (pop && !pop.contains(e.target)) closePop(); }, true);
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && pop) { closePop(); e.stopPropagation(); } }, true);

// ---------- the microphone's mode: voice activity above a floor, or push to talk
let held = false, rel = 0;
function sendMic() { const v = vc(); send({ op: "mic", mode: v.mode, db: v.db }); if (v.mode !== "ptt") pttSet(false); }
function pttSet(on) { clearTimeout(rel); if (held === on) return; held = on; send({ op: "ptt", on }); }
const typing = (t) => t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));
// the key works while this page has focus, and not while typing into a box unless it types nothing
const types = (e) => typing(e.target) && e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey;
document.addEventListener("keydown", (e) => {
  const v = vc();
  if (v.mode !== "ptt" || e.code !== v.key || st.phase !== "connected" || types(e)) return;
  if (!typing(e.target)) e.preventDefault();
  pttSet(true);
});
document.addEventListener("keyup", (e) => {
  const v = vc();
  if (v.mode !== "ptt" || e.code !== v.key || !held) return;
  clearTimeout(rel); rel = setTimeout(() => pttSet(false), v.delay);
});
window.addEventListener("blur", () => pttSet(false));
H.voice = () => { sendMic(); };

// ---------- sounds made here: joining and leaving, and a call ringing
let sctx = null;
const sounds = () => store.get("snd", false) === true;
function blips(notes, gainV) {
  try {
    sctx = sctx || new AudioContext();
    if (sctx.state === "suspended") sctx.resume().catch(() => {});
    const t0 = sctx.currentTime + 0.02;
    for (const [f, at, len] of notes) {
      const o = sctx.createOscillator(), g = sctx.createGain();
      o.type = "sine"; o.frequency.value = f;
      g.gain.setValueAtTime(0.0001, t0 + at); g.gain.exponentialRampToValueAtTime(gainV, t0 + at + 0.015); g.gain.exponentialRampToValueAtTime(0.0001, t0 + at + len);
      o.connect(g); g.connect(sctx.destination); o.start(t0 + at); o.stop(t0 + at + len + 0.02);
    }
  } catch {}
}
function chime(kind) {
  if (!sounds() || st.deafened) return;
  blips(kind === "join" ? [[523, 0, 0.1], [784, 0.09, 0.16]] : [[784, 0, 0.1], [494, 0.09, 0.18]], 0.18);
}
const RING = [[880, 0, 0.14], [660, 0.16, 0.14], [880, 0.6, 0.14], [660, 0.76, 0.14]];

// ---------- an incoming DM call: who, and Accept or Decline, with a ring while it lasts
const declined = new Set();
let ringEl = null, ringId = "", ringT = 0;
function ringStop() { clearInterval(ringT); ringT = 0; if (ringEl) { ringEl.remove(); ringEl = null; } ringId = ""; }
function ringCheck() {
  const list = (S.lists.dms || []).filter((d) => d.ring);
  for (const id of declined) if (!list.some((d) => d.id === id)) declined.delete(id);
  const d = list.find((d) => !declined.has(d.id) && !(st.phase !== "idle" && st.channel === d.id));
  if (!d) { ringStop(); return; }
  if (ringId === d.id) return;
  ringStop();
  ringId = d.id;
  ringEl = document.createElement("div");
  ringEl.id = "ring"; ringEl.setAttribute("role", "alertdialog"); ringEl.setAttribute("aria-label", "Incoming call");
  ringEl.innerHTML = avatar(d.avatar, d.name, "sm", 40) + '<div class="rt"><b>' + esc(d.name) + "</b><span>" + (d.group ? "Incoming group call" : "Incoming call") + '</span></div><button type="button" class="ok" aria-label="Accept the call">Accept</button><button type="button" class="no" aria-label="Decline the call">Decline</button>';
  document.body.append(ringEl);
  ringEl.querySelector(".ok").onclick = () => { ringStop(); H.call("@me", d.id); };
  ringEl.querySelector(".no").onclick = () => { declined.add(d.id); send({ op: "decline", channel: d.id }); ringStop(); };
  const t = Date.now();
  const again = () => { if (Date.now() - t > 60000) { clearInterval(ringT); return; } if (sounds()) blips(RING, 0.2); };
  ringT = setInterval(again, 2600); again();
}

H.call = (guild, channel) => {
  away = false;
  if (st.phase !== "idle" && st.channel === channel) { if (!A) { note(""); startAudio(); } return; }
  // the sound starts in the click, while the browser allows it
  if (!A) startAudio();
  if (ws && ws.readyState === 1) send({ op: "join", guild, channel }); else want = [guild, channel];
};
// for tests and the curious: what the call and its sound are doing
H.callState = () => ({ ...st, held, ringing: ringId, vols, sound: A && { state: A.ctx.state, rate: A.ctx.sampleRate, up: A.codecs && A.codecs.up, down: A.codecs && A.codecs.down, mic: !!A.mic } });
connect();
ringCheck();
})();
