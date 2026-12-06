// End-to-end check of the second part of voice calls, against the FAKE Discord
// (never the real one): DM and group DM calls (the button, ringing out,
// incoming rings with Accept and Decline, joining a call going on), push to
// talk, the input sensitivity and its meter, a volume for each person, and the
// join and leave sounds. Same setup as calls.mjs:
//   NODE_PATH=/usr/lib/node_modules/n8n/node_modules node tests/calls2.mjs
// ONLY=dm|ring|ptt|sens|volume|sounds|settings runs one part (a fresh fake each).
// Writes calls2-*.png to $SHOTS (default ~/Documents/yaptext-shots).
import { readFileSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const port = process.env.YAPLITE_PORT || "18095";
const base = `http://127.0.0.1:${port}`;
const fake = process.env.FAKE || "http://127.0.0.1:18512";
const secret = readFileSync(process.env.YAPLITE_SECRET_FILE, "utf8").trim();
const shots = (process.env.SHOTS || process.env.HOME + "/Documents/yaptext-shots") + "/";
mkdirSync(shots, { recursive: true });
const ONLY = process.env.ONLY;
const want = (n) => !ONLY || ONLY === n;
let failed = 0;
const check = (name, ok, extra = "") => { console.log((ok ? "PASS " : "FAIL ") + name + (extra ? "  " + extra : "")); if (!ok) failed++; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const control = (path) => fetch(fake + "/_control/" + path, { method: "POST" });
// everyone else leaves; the voice server is told too, as Discord's would
const hangUp = async () => { await control("hang-up"); for (const id of [2, 3, 4]) await control(`voice-clients?user=140000000000000000${id}&left`); };
const callAudio = async () => (await fetch(fake + "/_control/voice-audio")).json();
const voiced = async () => Object.values(await callAudio()).reduce((n, c) => n + (c.voiced || 0), 0);

const browser = await chromium.launch({
  executablePath: "/usr/bin/chromium",
  args: ["--no-sandbox", "--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "--autoplay-policy=no-user-gesture-required"],
});

// a page, with counters of the call socket's frames and of the oscillators it starts
async function open(label, opts = {}, init = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: "dark", permissions: ["microphone"], ...opts });
  const page = await ctx.newPage();
  const errors = [], loaded = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  page.on("request", (r) => loaded.push(r.url()));
  await page.addInitScript((init) => {
    for (const [k, v] of Object.entries(init)) localStorage.setItem("yaplite." + k, JSON.stringify(v));
    window.__osc = 0;
    const start = OscillatorNode.prototype.start;
    OscillatorNode.prototype.start = function (...a) { window.__osc++; return start.apply(this, a); };
  }, init);
  const cdp = await ctx.newCDPSession(page);
  await cdp.send("Network.enable");
  const sockets = new Map(), frames = { up: 0, down: 0, downBytes: 0 };
  cdp.on("Network.webSocketCreated", (e) => sockets.set(e.requestId, e.url));
  cdp.on("Network.webSocketFrameSent", (e) => { if (sockets.get(e.requestId)?.includes("/calls/ws") && e.response.opcode === 2) frames.up++; });
  cdp.on("Network.webSocketFrameReceived", (e) => { if (sockets.get(e.requestId)?.includes("/calls/ws") && e.response.opcode === 2) { frames.down++; frames.downBytes += e.response.payloadData.length * 3 / 4; } });
  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  const shot = (name) => page.screenshot({ path: shots + `calls2-${label}-${name}.png` });
  const connected = () => page.waitForFunction(() => typeof H !== "undefined" && H.callState && H.callState().phase === "connected" && H.callState().sound && H.callState().sound.up, null, { timeout: 25000 });
  const dm = (name) => page.locator("#nav .row.dm", { hasText: name }).first();
  const leave = async () => { await page.evaluate(() => document.body.classList.add("nav")); await page.click("#cleave"); await page.waitForFunction(() => document.getElementById("call").hidden, null, { timeout: 10000 }).catch(() => {}); };
  return { ctx, page, errors, loaded, frames, shot, connected, dm, leave, close: () => ctx.close() };
}
const done = (t, name) => check(`${name}: no page errors`, t.errors.length === 0, t.errors.slice(0, 3).join(" | "));
const osc = (page) => page.evaluate(() => window.__osc);

// ---- DM calls: the button, ringing out, the other answering, a group, joining one going on
async function dmCalls(label, opts, phone) {
  const t = await open(label, opts, { snd: true });
  const { page } = t;
  if (phone) { await page.click("#menu"); await sleep(300); }
  check(`${label}: no call button before a DM is open`, await page.locator("#dmcall").isHidden());
  await t.dm("Bob").click();
  await page.waitForSelector("#dmcall:not([hidden])");
  check(`${label}: a DM has the call button in its header`, await page.locator("#dmcall").isVisible());
  check(`${label}: nothing of calls loaded before the click`, !t.loaded.some((u) => u.includes("/calls/")));
  await t.shot("1-dm-button");
  await page.click("#dmcall");
  await page.waitForFunction(() => document.getElementById("cst")?.textContent === "Voice Connected" && !document.getElementById("call").hidden, null, { timeout: 25000 });
  await t.connected();
  check(`${label}: the panel names the DM call`, (await page.locator("#cwhere").innerText()).startsWith("Bob"), await page.locator("#cwhere").innerText());
  await page.waitForFunction(() => document.querySelector("#cppl .cm.ringing"), null, { timeout: 8000 }).catch(() => {});
  const rang = await page.locator("#cppl .cm.ringing").count();
  check(`${label}: Bob shows as being rung`, rang === 1, String(rang));
  await t.shot("2-ringing");
  await page.waitForFunction(() => [...document.querySelectorAll("#cppl .cm:not(.ringing)")].some((e) => e.innerText.includes("Bob")), null, { timeout: 12000 }).catch(() => {});
  const here = await page.locator("#cppl .cm:not(.ringing)").allInnerTexts();
  check(`${label}: Bob answers and shows in the call`, here.some((x) => x.includes("Bob")) && here.some((x) => x.includes("Alice")), here.join(","));
  check(`${label}: the DM's own row and button show the call`, await page.locator("#dmcall.on").count() === 1 && await t.dm("Bob").evaluate((e) => e.classList.contains("incall")));
  await control("speakers-start");
  await page.waitForFunction(() => document.querySelector("#cppl .cm.spk"), null, { timeout: 6000 }).catch(() => {});
  check(`${label}: a ring shows on who speaks`, await page.locator("#cppl .cm.spk").count() >= 1);
  await t.shot("3-in-call");
  const before = t.frames.down;
  await sleep(1500);
  check(`${label}: the call's sound comes down`, t.frames.down - before > 40, String(t.frames.down - before));
  await control("speakers-stop");
  const n0 = await osc(page);
  await hangUp();
  await page.waitForFunction(() => document.querySelectorAll("#cppl .cm:not(.ringing)").length === 1, null, { timeout: 8000 }).catch(() => {});
  check(`${label}: others leaving shows`, await page.locator("#cppl .cm:not(.ringing)").count() === 1, (await page.locator("#cppl").innerText()).replace(/\n/g, ","));
  check(`${label}: and makes a leave sound`, (await osc(page)) > n0, `${n0} -> ${await osc(page)}`);
  await t.leave();
  check(`${label}: disconnect ends it`, await page.locator("#call").isHidden());

  // a group DM: ringing it does not wait for an answer
  await page.evaluate(() => document.body.classList.remove("nav"));
  if (phone) { await page.click("#menu"); await sleep(300); }
  await t.dm("Weekend plans").click();
  await page.waitForSelector("#dmcall:not([hidden])");
  await page.click("#dmcall");
  await t.connected();
  check(`${label}: a group call says so`, (await page.locator("#cwhere").innerText()).includes("Weekend plans") && (await page.locator("#cwhere").innerText()).includes("Group"), await page.locator("#cwhere").innerText());
  await page.waitForFunction(() => document.querySelectorAll("#cppl .cm.ringing").length >= 1, null, { timeout: 8000 }).catch(() => {});
  check(`${label}: and rings the others`, await page.locator("#cppl .cm.ringing").count() >= 1);
  await t.shot("4-group");
  await t.leave();
  // the call goes on without the account: Bob joins, and the row marks it
  await control("call?group");
  await page.waitForFunction(() => [...document.querySelectorAll("#nav .row.dm")].some((e) => e.innerText.includes("Weekend") && e.innerText.includes("\u{1F4DE}")), null, { timeout: 8000 }).catch(() => {});
  check(`${label}: a DM with a call going shows it in the list`, await page.evaluate(() => [...document.querySelectorAll("#nav .row.dm")].some((e) => e.innerText.includes("Weekend") && e.innerText.includes("\u{1F4DE}"))));
  await page.waitForSelector("#ring", { timeout: 8000 }).catch(() => {});
  await page.locator("#ring .no").click().catch(() => {});
  await hangUp();
  await sleep(500);
  done(t, label);
  await t.close();
}

// ---- incoming rings: the popup, Decline, Accept, the ring's sound and its switch
async function rings() {
  const t = await open("ring", { }, { snd: true });
  const { page } = t;
  check("ring: nothing of calls loaded while nobody rings", !t.loaded.some((u) => u.includes("/calls/")));
  await control("call");
  await page.waitForSelector("#ring", { timeout: 10000 });
  check("ring: a call rings with a popup", await page.locator("#ring").isVisible() && (await page.locator("#ring").innerText()).includes("Bob"), await page.locator("#ring").innerText());
  check("ring: its part loaded when it rang", t.loaded.some((u) => /\/calls\/[0-9a-f]+\.js$/.test(u)));
  await sleep(500);
  const rung = await osc(page);
  check("ring: it rings out loud with the sound switch on", rung >= 4, String(rung));
  await sleep(400);
  await t.shot("5-incoming");
  await page.locator("#ring .no").click();
  await sleep(1500);
  check("ring: Decline closes the popup", await page.locator("#ring").count() === 0);
  const lists = await page.evaluate(async () => (await (await fetch("/api/lists")).json()).dms.filter((d) => d.ring).length);
  check("ring: and Discord stopped ringing this account", lists === 0, String(lists));
  const o1 = await osc(page);
  await sleep(3500);
  check("ring: no more ringing after it", (await osc(page)) === o1 && await page.locator("#ring").count() === 0);
  // a second call: accept
  await hangUp();
  await sleep(500);
  await control("call");
  await page.waitForSelector("#ring", { timeout: 10000 });
  await page.locator("#ring .ok").click();
  await t.connected();
  check("ring: Accept joins the call", (await page.locator("#cwhere").innerText()).startsWith("Bob") && await page.locator("#ring").count() === 0, await page.locator("#cwhere").innerText());
  await page.waitForFunction(() => document.querySelectorAll("#cppl .cm:not(.ringing)").length >= 2, null, { timeout: 8000 }).catch(() => {});
  check("ring: the caller and the account are in it", await page.locator("#cppl .cm:not(.ringing)").count() >= 2);
  await t.shot("6-accepted");
  await t.leave();
  // the call is still going on: the DM's header joins it, and nothing rings again
  await sleep(1000);
  check("ring: leaving a call someone else started does not ring again", await page.locator("#ring").count() === 0);
  await t.dm("Bob").click();
  await page.waitForSelector("#dmcall:not([hidden])");
  await page.click("#dmcall");
  await t.connected();
  check("ring: the button joins a call going on", (await page.locator("#cwhere").innerText()).startsWith("Bob"));
  await t.leave();
  await hangUp();
  done(t, "ring");
  await t.close();

  // with the sound switch off the ring is silent, the popup still shows
  const q = await open("ring-quiet", {}, { snd: false });
  await control("call");
  await q.page.waitForSelector("#ring", { timeout: 10000 });
  await sleep(3000);
  check("ring: the sound switch off keeps it silent", (await osc(q.page)) === 0, String(await osc(q.page)));
  await q.page.locator("#ring .no").click();
  await hangUp();
  await q.close();

  // on a phone the popup fits the width
  const p = await open("ring-375", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true }, { snd: true });
  await control("call?group");
  await p.page.waitForSelector("#ring", { timeout: 10000 });
  await sleep(500);
  const box = await p.page.locator("#ring").boundingBox();
  check("ring: the popup fits a phone", box && box.x >= 0 && box.x + box.width <= 376, JSON.stringify(box));
  await p.shot("7-incoming-phone");
  await p.page.locator("#ring .no").click();
  await hangUp();
  await p.close();
}

// ---- push to talk
async function ptt() {
  const t = await open("ptt", {}, { vc: { mode: "ptt", key: "Backquote", delay: 300, db: -50 } });
  const { page } = t;
  await t.dm("Bob").click();
  await page.click("#dmcall");
  await t.connected();
  await sleep(1500);
  const a = t.frames.up;
  await sleep(1500);
  check("ptt: nothing goes out while the key is up", t.frames.up - a === 0, String(t.frames.up - a));
  await page.locator("body").click({ position: { x: 700, y: 400 } });
  await page.keyboard.down("Backquote");
  await sleep(1200);
  const b = t.frames.up;
  await sleep(1000);
  check("ptt: the key opens the microphone", t.frames.up - b > 35, String(t.frames.up - b));
  const spoke = Object.values(await callAudio()).some((c) => c.spoke);
  check("ptt: and Discord hears it speak", spoke);
  check("ptt: the page shows the key as held", await page.evaluate(() => H.callState().held));
  await page.keyboard.up("Backquote");
  await sleep(150);
  check("ptt: the release delay keeps it open a moment", await page.evaluate(() => H.callState().held));
  await sleep(700);
  check("ptt: then it closes", !(await page.evaluate(() => H.callState().held)));
  const c = t.frames.up;
  await sleep(1200);
  check("ptt: and nothing goes out after", t.frames.up - c === 0, String(t.frames.up - c));
  // typing in the message box: the key types, and does not talk
  await page.locator("#text").click();
  await page.keyboard.down("Backquote");
  await sleep(300);
  check("ptt: the key does not talk while typing in a box", !(await page.evaluate(() => H.callState().held)));
  await page.keyboard.up("Backquote");
  check("ptt: and types its character", (await page.locator("#text").inputValue()).includes("`"));
  // a lost page focus lets go
  await page.locator("body").click({ position: { x: 700, y: 300 } });
  await page.keyboard.down("Backquote");
  await sleep(300);
  check("ptt: held again", await page.evaluate(() => H.callState().held));
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  check("ptt: losing the page's focus lets go", !(await page.evaluate(() => H.callState().held)));
  await page.keyboard.up("Backquote");
  await t.leave();
  done(t, "ptt");
  await t.close();
}

// ---- sensitivity: a floor above the fake microphone's level keeps it shut
async function sens() {
  const level = async (db) => {
    const t = await open("sens", {}, { vc: { mode: "vad", key: "Backquote", delay: 200, db } });
    await t.dm("Bob").click();
    await t.page.click("#dmcall");
    await t.connected();
    await sleep(1500);
    const v0 = await voiced(), u0 = t.frames.up;
    await sleep(3500);
    const out = { voiced: (await voiced()) - v0, up: t.frames.up - u0 };
    await t.leave();
    done(t, `sens ${db}`);
    await t.close();
    await hangUp();
    return out;
  };
  const low = await level(-70);
  check("sens: at -70 dB the fake microphone is heard", low.voiced > 20, JSON.stringify(low));
  // the fake microphone's beep starts at -8 dB: a floor of -5 dB, the highest the server takes, is never passed
  const high = await level(-5);
  check("sens: at -5 dB it is not", high.voiced < low.voiced / 10, JSON.stringify(high));
  // changed during the call, from the settings
  const t = await open("sens-live", {}, { vc: { mode: "vad", key: "Backquote", delay: 200, db: -70 } });
  await t.dm("Bob").click();
  await t.page.click("#dmcall");
  await t.connected();
  await sleep(1500);
  let v0 = await voiced();
  await sleep(2500);
  const open1 = (await voiced()) - v0;
  await t.page.click("#set-btn");
  await t.page.click('#set [data-t="voice"]');
  await t.page.locator("#s-db").evaluate((e) => { e.max = -5; e.value = -5; e.dispatchEvent(new Event("input", { bubbles: true })); });
  await t.page.click("#set .x");
  await sleep(1500);
  v0 = await voiced();
  await sleep(2500);
  const shut = (await voiced()) - v0;
  check("sens: the slider changes it during a call", open1 > 20 && shut < open1 / 10, `${open1} -> ${shut}`);
  await t.leave();
  done(t, "sens-live");
  await t.close();
}

// ---- a volume for each person
async function volume() {
  const t = await open("vol", {}, {});
  const { page } = t;
  await t.dm("Bob").click();
  await page.click("#dmcall");
  await t.connected();
  await page.waitForFunction(() => [...document.querySelectorAll("#cppl .cm:not(.ringing)")].some((e) => e.innerText.includes("Bob")), null, { timeout: 12000 });
  const bob = await page.locator("#cppl .cm", { hasText: "Bob" }).first();
  const id = await bob.getAttribute("data-vu");
  await control("speakers-start");
  await sleep(1500);
  const rate = async () => { const b = t.frames.down, y = t.frames.downBytes; await sleep(2000); rate.n = t.frames.down - b; return (t.frames.downBytes - y) / Math.max(1, rate.n); };
  const loud = await rate();
  check("volume: Bob's voice comes down with a size to it", loud > 20, loud.toFixed(1) + " B a frame");
  await page.locator("#cppl .cm", { hasText: "Alice" }).first().click({ button: "right" });
  check("volume: your own row has no volume", await page.locator("#vol").count() === 0);
  await bob.click({ button: "right" });
  await page.waitForSelector("#vol");
  check("volume: right-click opens the volume of that person", (await page.locator("#vol").innerText()).includes("Bob"), await page.locator("#vol").innerText());
  await t.shot("8-volume");
  await page.locator("#vol input[type=range]").evaluate((e) => { e.value = 200; e.dispatchEvent(new Event("input", { bubbles: true })); });
  check("volume: 200% shows", (await page.locator("#vol output").innerText()) === "200%");
  check("volume: and is kept per person id", await page.evaluate((id) => JSON.parse(localStorage.getItem("yaplite.vol"))[id]?.v === 2, id));
  await page.locator("#vol input[type=checkbox]").check();
  // the fake has Carol and Dave speak too: they go quiet the same way
  for (const who of ["Carol", "Dave"]) {
    await page.keyboard.press("Escape");
    await page.locator("#cppl .cm", { hasText: who }).first().click({ button: "right" });
    await page.locator("#vol input[type=checkbox]").check();
  }
  await sleep(600);
  const muted = await rate();
  check("volume: muted for me, they are silent on the way down", muted < 12 && rate.n > 40 && muted < loud / 3, `${muted.toFixed(1)} vs ${loud.toFixed(1)} B`);
  check("volume: and Discord's side is untouched", (await page.locator("#cppl .cm", { hasText: "Bob" }).first().getAttribute("data-vu")) === id);
  await page.keyboard.press("Escape");
  check("volume: Escape closes it", await page.locator("#vol").count() === 0);
  await t.shot("9-volume-muted");
  // it is kept across a reload, and sent again to a new call
  await t.leave();
  await page.reload();
  await page.waitForSelector("#nav .guild");
  await t.dm("Bob").click();
  await page.click("#dmcall");
  await t.connected();
  await page.waitForFunction(() => [...document.querySelectorAll("#cppl .cm:not(.ringing)")].some((e) => e.innerText.includes("Bob")), null, { timeout: 12000 });
  await control("speakers-stop"); await control("speakers-start");
  await sleep(1500);
  const again = await rate();
  check("volume: the choice holds in the next call", again < 12 && rate.n > 40, again.toFixed(1) + " B a frame");
  // reset
  for (const who of ["Carol", "Dave", "Bob"]) {
    await page.keyboard.press("Escape");
    await page.locator("#cppl .cm", { hasText: who }).first().click({ button: "right" });
    await page.locator("#vol button").click();
  }
  await sleep(600);
  const back = await rate();
  check("volume: Reset brings them back", back > 20 && (await page.evaluate((id) => !JSON.parse(localStorage.getItem("yaplite.vol") || "{}")[id], id)), back.toFixed(1));
  // the sidebar's voice channel people have the menu too
  await t.leave();
  await control("speakers-stop");
  await hangUp();
  done(t, "volume");
  await t.close();

  // long press, on a phone, in the server's voice channel
  const p = await open("vol-375", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true }, {});
  await p.page.click("#menu"); await sleep(300);
  const server = p.page.locator("#nav .guild", { hasText: "Server" }).first();
  if ((await server.getAttribute("aria-expanded")) !== "true") await server.click();
  await p.page.waitForSelector('[data-vc="1400000000000000103"]');
  await p.page.locator('[data-vc="1400000000000000103"]').click();
  await p.connected();
  await p.page.waitForFunction(() => [...document.querySelectorAll("#cppl .cm")].some((e) => e.innerText.includes("Bob")), null, { timeout: 12000 });
  const bobp = p.page.locator("#cppl .cm", { hasText: "Bob" }).first();
  const bb = await bobp.boundingBox();
  const cdp = await p.ctx.newCDPSession(p.page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: bb.x + 30, y: bb.y + bb.height / 2 }] });
  await sleep(800);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await p.page.waitForSelector("#vol", { timeout: 3000 }).catch(() => {});
  check("volume: a long press opens it on a phone", await p.page.locator("#vol").count() === 1);
  const vb = await p.page.locator("#vol").boundingBox().catch(() => null);
  check("volume: and it fits the screen", vb && vb.x >= 0 && vb.x + vb.width <= 376 && vb.y + vb.height <= 813, JSON.stringify(vb));
  await p.page.evaluate(() => { document.getElementById("nav").scrollTop = 1e5; });
  await p.shot("10-volume-phone");
  await p.page.keyboard.press("Escape");
  await p.leave();
  done(p, "vol-375");
  await p.close();
}

// ---- the join and leave sounds, and their switch
async function sounds() {
  const t = await open("snd", {}, { snd: true });
  const { page } = t;
  await t.dm("Bob").click();
  const o0 = await osc(page);
  await page.click("#dmcall");
  await t.connected();
  check("sounds: joining a call chimes", (await osc(page)) > o0, `${o0} -> ${await osc(page)}`);
  await page.waitForFunction(() => [...document.querySelectorAll("#cppl .cm:not(.ringing)")].some((e) => e.innerText.includes("Bob")), null, { timeout: 12000 });
  await sleep(300);
  const o1 = await osc(page);
  await hangUp();
  await page.waitForFunction(() => document.querySelectorAll("#cppl .cm:not(.ringing)").length === 1, null, { timeout: 8000 });
  await sleep(300);
  const o2 = await osc(page);
  check("sounds: someone leaving chimes", o2 > o1, `${o1} -> ${o2}`);
  const o3 = await osc(page);
  await t.leave();
  await sleep(300);
  check("sounds: leaving chimes", (await osc(page)) > o3);
  done(t, "sounds");
  await t.close();
  const q = await open("snd-off", {}, { snd: false });
  await q.dm("Bob").click();
  await q.page.click("#dmcall");
  await q.connected();
  await q.page.waitForFunction(() => [...document.querySelectorAll("#cppl .cm:not(.ringing)")].some((e) => e.innerText.includes("Bob")), null, { timeout: 12000 });
  await hangUp();
  await sleep(1500);
  await q.leave();
  await sleep(500);
  check("sounds: the sound switch off keeps them all silent", (await osc(q.page)) === 0, String(await osc(q.page)));
  await q.close();
}

// ---- the Voice tab of the settings
async function settings(label, opts, phone) {
  const t = await open("set-" + label, opts, {});
  const { page } = t;
  if (phone) { /* the button sits at the foot of the list */ await page.click("#menu"); await sleep(300); }
  await page.click("#set-btn");
  await page.waitForSelector("#set.on");
  const tabs = await page.locator("#set .tabs [data-t]").allInnerTexts();
  check(`${label}: the Voice tab is there`, tabs.includes("Voice"), tabs.join(","));
  await page.click('#set [data-t="voice"]');
  await page.waitForSelector("#s-db");
  check(`${label}: voice activity is the default, with a sensitivity of -50 dB`, (await page.locator('[name=s-vm][value=vad]').isChecked()) && (await page.locator("#s-dbv").innerText()) === "-50 dB");
  check(`${label}: the push to talk options hide in that mode`, await page.locator("#s-ptt").isHidden());
  await t.shot("1-voice-vad");
  // the live meter
  await page.click("#s-mt");
  await page.waitForFunction(() => parseFloat(document.getElementById("s-lvl").style.width) > 0, null, { timeout: 8000 }).catch(() => {});
  let peak = 0, hot = false;
  for (let i = 0; i < 40; i++) { const w = await page.locator("#s-lvl").evaluate((e) => [parseFloat(e.style.width) || 0, e.classList.contains("on")]); peak = Math.max(peak, w[0]); hot = hot || w[1]; await sleep(100); }
  check(`${label}: the meter moves with the microphone`, peak > 0, `peak ${peak.toFixed(0)}%`);
  check(`${label}: and marks what passes the sensitivity`, hot);
  await t.shot("2-meter");
  await page.locator("#s-db").evaluate((e) => { e.value = -12; e.dispatchEvent(new Event("input", { bubbles: true })); });
  check(`${label}: the slider moves the mark and is kept`, (await page.locator("#s-dbv").innerText()) === "-12 dB" && (await page.evaluate(() => JSON.parse(localStorage.getItem("yaplite.vc")).db)) === -12);
  await page.click("#s-mt");
  check(`${label}: the test stops`, (await page.locator("#s-mt").innerText()) === "Test microphone");
  // push to talk
  await page.check('[name=s-vm][value=ptt]');
  check(`${label}: push to talk shows its key and delay and hides the sensitivity`, await page.locator("#s-ptt").isVisible() && await page.locator("#s-sens").isHidden());
  const note = await page.locator("#s-ptt .note").innerText();
  check(`${label}: and says the key works only with the page in front`, /in front/.test(note) && /background/.test(note), note);
  await page.click("#s-key");
  await page.keyboard.press("KeyV");
  check(`${label}: a key can be bound`, (await page.locator("#s-key").innerText()) === "V" && (await page.evaluate(() => JSON.parse(localStorage.getItem("yaplite.vc")).key)) === "KeyV");
  await page.locator("#s-delay").evaluate((e) => { e.value = 500; e.dispatchEvent(new Event("input", { bubbles: true })); });
  check(`${label}: the release delay is set`, (await page.locator("#s-dv").innerText()) === "500 ms" && (await page.evaluate(() => JSON.parse(localStorage.getItem("yaplite.vc")).delay)) === 500);
  await t.shot("3-voice-ptt");
  const tabw = await page.evaluate(() => { const b = document.querySelector("#set .tabs"); return [b.scrollWidth, b.clientWidth]; });
  if (phone) check(`${label}: the tabs fit or scroll`, tabw[0] >= tabw[1]);
  // no horizontal overflow
  check(`${label}: the panel does not overflow`, await page.evaluate(() => { const b = document.querySelector("#set .body"); return b.scrollWidth <= b.clientWidth + 1; }));
  // survives a reload
  await page.reload();
  await page.waitForSelector("#nav .guild");
  await page.click("#set-btn").catch(async () => { await page.click("#menu"); await sleep(300); await page.click("#set-btn"); });
  await page.click('#set [data-t="voice"]');
  check(`${label}: the choices come back after a reload`, (await page.locator('[name=s-vm][value=ptt]').isChecked()) && (await page.locator("#s-key").innerText()) === "V");
  done(t, `settings ${label}`);
  await t.close();
}

if (want("dm")) await dmCalls("dm-1440", {}, false);
if (want("dm")) { await hangUp(); await dmCalls("dm-375", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true }, true); }
if (want("ring")) await rings();
if (want("ptt")) await ptt();
if (want("sens")) await sens();
if (want("volume")) await volume();
if (want("sounds")) await sounds();
if (want("settings")) { await settings("1440", {}, false); await settings("375", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true }, true); }
await browser.close();
console.log(failed ? `${failed} FAILED` : "all passed");
process.exit(failed ? 1 : 0);
