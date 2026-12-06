// The first-run page: asks for a code, shows it, and waits for the phone.
"use strict";
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const J = { "content-type": "application/json" };
let stage = "", timer = 0;
async function call(path, method, body) {
  const r = await fetch(path, { method, credentials: "same-origin", headers: J, body: body && JSON.stringify(body) });
  if (!r.ok) throw new Error("request failed (" + r.status + ")");
  return r.json();
}
function auto(a) {
  $("auto").hidden = !a.can && !a.note;
  $("auto1").checked = a.on; $("auto1").disabled = !a.can;
  $("automsg").textContent = a.note || "";
}
function draw(v) {
  auto(v.autostart);
  if (v.stage === stage && v.stage !== "code") return;
  stage = v.stage;
  const s = $("stage");
  if (v.stage === "code") s.innerHTML = '<div class="qr">' + (v.qr || "") + '</div><p class="note">The code lasts a couple of minutes.</p>';
  else if (v.stage === "scanned") s.innerHTML = "<p>Scanned" + (v.name ? " by <b>" + esc(v.name) + "</b>" : "") + '.</p><p class="note">Now confirm on your phone.</p>';
  else if (v.stage === "captcha") s.innerHTML = '<p>Discord wants a quick check first.</p><a class="btn" id="cap" target="_blank" rel="noopener noreferrer">Open the check</a><p class="note">Solve it, then come back here.</p>', $("cap").href = v.captcha;
  else if (v.stage === "done") { s.innerHTML = '<p class="ok">Linked. Starting yaplite...</p>'; finish(); }
  else if (v.stage === "error") s.innerHTML = '<p class="bad">' + esc(v.error || "Linking stopped.") + '</p><button type="button" id="again">Get a new code</button>', $("again").onclick = start;
  else s.innerHTML = '<p class="note">Asking Discord for a code...</p>';
}
async function poll() {
  clearTimeout(timer);
  try { draw(await call("/setup/state")); } catch {}
  if (stage !== "done") timer = setTimeout(poll, 1000);
}
async function start() {
  stage = "";
  try { draw(await call("/setup/start", "POST", {})); } catch { $("stage").innerHTML = '<p class="bad">Could not reach yaplite.</p>'; }
  poll();
}
// the setup server hands over to the real one on the same address
async function finish() {
  for (let i = 0; i < 60; i++) {
    await new Promise((ok) => setTimeout(ok, 1000));
    try { const r = await fetch("/api/lists", { credentials: "same-origin" }); if (r.ok) { location.replace("/"); return; } } catch {}
  }
  $("stage").innerHTML = '<p class="bad">yaplite did not start. Check its log.</p>';
}
$("auto1").onchange = async (e) => {
  try { auto(await call("/setup/autostart", "POST", { on: e.target.checked })); }
  catch { e.target.checked = !e.target.checked; $("automsg").textContent = "That did not work here."; }
};
start();
