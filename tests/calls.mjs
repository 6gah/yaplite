// End-to-end check of voice calls against the FAKE Discord (never the real
// one): the page joins the Lounge, the browser's (fake) microphone reaches the
// fake voice server, the fake's speakers reach the page, with rings, mute,
// deafen and disconnect. Needs yaplite on 127.0.0.1:$YAPLITE_PORT against
// fake_discord.ts at $FAKE, the gate's secret in $YAPLITE_SECRET_FILE, system
// Chromium and Playwright:
//   NODE_PATH=/usr/lib/node_modules/n8n/node_modules node tests/calls.mjs
// Writes calls-*.png to $SHOTS (default ~/Documents/yaptext-shots).
import { readFileSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const port = process.env.YAPLITE_PORT || "18095";
const base = `http://127.0.0.1:${port}`;
const fake = process.env.FAKE || "http://127.0.0.1:18512";
const secret = readFileSync(process.env.YAPLITE_SECRET_FILE, "utf8").trim();
const shots = (process.env.SHOTS || process.env.HOME + "/Documents/yaptext-shots") + "/";
mkdirSync(shots, { recursive: true });
const LOUNGE = "1400000000000000103";
let failed = 0;
const check = (name, ok, extra = "") => { console.log((ok ? "PASS " : "FAIL ") + name + (extra ? "  " + extra : "")); if (!ok) failed++; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const control = (path) => fetch(fake + "/_control/" + path, { method: "POST" });
const callAudio = async () => (await fetch(fake + "/_control/voice-audio")).json();

const browser = await chromium.launch({
  executablePath: "/usr/bin/chromium",
  args: ["--no-sandbox", "--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "--autoplay-policy=no-user-gesture-required"],
});

async function run(label, ctxOptions, phone) {
  const ctx = await browser.newContext({ ...ctxOptions, permissions: ["microphone"] });
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  const loaded = [];
  page.on("request", (r) => loaded.push(r.url()));
  const cdp = await ctx.newCDPSession(page);
  await cdp.send("Network.enable");
  const sockets = new Map(), frames = { up: 0, down: 0, upBytes: 0, downBytes: 0 };
  cdp.on("Network.webSocketCreated", (e) => sockets.set(e.requestId, e.url));
  cdp.on("Network.webSocketFrameSent", (e) => { if (sockets.get(e.requestId)?.includes("/calls/ws") && e.response.opcode === 2) { frames.up++; frames.upBytes += e.response.payloadData.length * 3 / 4; } });
  cdp.on("Network.webSocketFrameReceived", (e) => { if (sockets.get(e.requestId)?.includes("/calls/ws") && e.response.opcode === 2) { frames.down++; frames.downBytes += e.response.payloadData.length * 3 / 4; } });
  // the voice channel's people in view, above the call panel
  const shot = async (name) => { await page.evaluate(() => { const n = document.getElementById("nav"); n.scrollTop = n.scrollHeight; }); await page.screenshot({ path: shots + `calls-${label}-${name}.png` }); };

  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  if (phone) { await page.click("#menu"); await sleep(300); }
  const server = page.locator("#nav .guild", { hasText: "Server" }).first();
  if ((await server.getAttribute("aria-expanded")) !== "true") await server.click();
  await page.waitForSelector(`[data-vc="${LOUNGE}"]`);
  const lounge = page.locator(`[data-vc="${LOUNGE}"]`);
  const people = async () => page.locator('#nav .vp').allInnerTexts();
  check(`${label}: voice channels list who is in them`, (await people()).join(",").includes("Bob"), (await people()).join(","));
  check(`${label}: nothing of calls loads before a join`, !loaded.some((u) => u.includes("/calls/")));
  await shot("1-sidebar");

  await lounge.click();
  await page.waitForFunction(() => { const c = document.getElementById("cst"); return c && c.textContent === "Voice Connected" && !document.getElementById("call").hidden; }, null, { timeout: 20000 });
  check(`${label}: joining loads the call's script and style`, loaded.filter((u) => /\/calls\/[0-9a-f]+\.(js|css)$/.test(u)).length === 2, loaded.filter((u) => u.includes("/calls/")).join(" "));
  await page.waitForFunction(() => H.callState && H.callState().sound && H.callState().sound.up, null, { timeout: 10000 }).catch(() => {});
  const sound = await page.evaluate(() => H.callState().sound);
  check(`${label}: the sound runs, Opus both ways`, sound && sound.state === "running" && sound.up === "opus" && sound.down === "opus" && sound.mic, JSON.stringify(sound));
  check(`${label}: the panel shows the channel`, (await page.locator("#cwhere").innerText()).startsWith("Lounge"));
  await page.waitForFunction(() => [...document.querySelectorAll("#nav .vp")].some((e) => e.innerText.includes("Alice")), null, { timeout: 10000 }).catch(() => {});
  check(`${label}: the account shows in the channel`, (await people()).some((t) => t.includes("Alice")), (await people()).join(","));

  // the fake microphone (a beep) goes out to the fake voice server
  await sleep(3000);
  const audio = await callAudio();
  const alice = Object.values(audio).find((c) => c.packets > 0 || c.frames > 0) || Object.values(audio)[0];
  check(`${label}: the microphone reaches Discord voice`, frames.up > 50 && alice && JSON.stringify(alice).match(/"(packets|frames|audio)":[1-9]/), `${frames.up} frames up, ${Math.round(frames.upBytes / Math.max(1, frames.up))} B each; fake: ${JSON.stringify(alice)}`);
  check(`${label}: and said it was speaking`, alice && alice.spoke === true, JSON.stringify(alice));

  // the fake's people speak: their sound comes down, and their rings show
  await control("speakers-start");
  await page.waitForFunction(() => document.querySelectorAll("#nav .vp.spk").length >= 3, null, { timeout: 5000 }).catch(() => {});
  const down0 = frames.down;
  await sleep(2000);
  check(`${label}: speaking rings show on who speaks`, (await page.locator("#nav .vp.spk").count()) >= 3, String(await page.locator("#nav .vp.spk").count()));
  check(`${label}: the call's sound comes down`, frames.down - down0 > 60, `${frames.down - down0} frames in 2 s, ${Math.round(frames.downBytes / Math.max(1, frames.down))} B each`);
  const playing = await page.locator("#cnote").innerText();
  check(`${label}: no sound warning on the panel`, playing === "", playing);
  await shot("2-speaking");

  // mute: nothing goes out, the button shows it, and Discord hears of it
  const up0 = frames.up;
  await page.click("#cmute");
  await page.waitForFunction(() => document.getElementById("cmute").getAttribute("aria-pressed") === "true");
  await sleep(600);
  const up1 = frames.up;
  await sleep(1000);
  check(`${label}: muted sends no microphone`, frames.up - up1 === 0, `${frames.up - up1}`);
  await page.waitForFunction(() => [...document.querySelectorAll("#nav .vp")].some((e) => e.innerText.includes("Alice") && e.querySelector("i")), null, { timeout: 5000 }).catch(() => {});
  check(`${label}: Discord shows the account muted`, await page.evaluate(() => [...document.querySelectorAll("#nav .vp")].some((e) => e.innerText.includes("Alice") && e.querySelector("i"))));
  await shot("3-muted");
  await page.click("#cmute");

  // deafen: nothing comes down
  await page.click("#cdeaf");
  await page.waitForFunction(() => document.getElementById("cdeaf").getAttribute("aria-pressed") === "true");
  await sleep(500);
  const d1 = frames.down;
  await sleep(1000);
  check(`${label}: deafened hears nothing`, frames.down - d1 === 0, `${frames.down - d1}`);
  check(`${label}: and deafen mutes too`, (await page.locator("#cmute").getAttribute("aria-pressed")) === "true");
  await shot("4-deafened");
  await page.click("#cdeaf");
  await control("speakers-stop");

  if (phone) {
    await page.mouse.click(360, 400);
    await sleep(400);
    check(`${label}: the top bar shows the call on a phone`, await page.locator("#ctop").isVisible());
    await shot("5-topbar");
    await page.click("#ctop"); await sleep(400);
  }

  // disconnect
  await page.click("#cleave");
  await page.waitForFunction(() => document.getElementById("call").hidden, null, { timeout: 10000 }).catch(() => {});
  check(`${label}: disconnect ends the call`, await page.locator("#call").isHidden());
  await page.waitForFunction(() => ![...document.querySelectorAll("#nav .vp")].some((e) => e.innerText.includes("Alice")), null, { timeout: 5000 }).catch(() => {});
  check(`${label}: and the account leaves the channel`, !(await people()).some((t) => t.includes("Alice")));
  check(`${label}: no page errors`, errors.length === 0, errors.slice(0, 3).join(" | "));
  await ctx.close();
}

// a page that reloads mid-call takes the call's sound back
async function reload() {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: "dark", permissions: ["microphone"] });
  const page = await ctx.newPage();
  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  const server = page.locator("#nav .guild", { hasText: "Server" }).first();
  if ((await server.getAttribute("aria-expanded")) !== "true") await server.click();
  await page.locator(`[data-vc="${LOUNGE}"]`).click();
  await page.waitForFunction(() => document.getElementById("cst")?.textContent === "Voice Connected", null, { timeout: 20000 });
  await page.reload();
  await page.waitForFunction(() => document.getElementById("call") && !document.getElementById("call").hidden, null, { timeout: 10000 }).catch(() => {});
  check("reload: the call panel comes back after a reload", await page.locator("#call").isVisible());
  await page.click("#cleave");
  await page.waitForFunction(() => document.getElementById("call").hidden, null, { timeout: 10000 }).catch(() => {});
  check("reload: and still disconnects", await page.locator("#call").isHidden());
  await ctx.close();
}

// a second tab (or device) leaves the sound where it is until asked
async function twoTabs() {
  const open = async () => {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: "dark", permissions: ["microphone"] });
    const page = await ctx.newPage();
    await page.goto(`${base}/login?key=${secret}`);
    await page.waitForSelector("#nav .guild");
    const server = page.locator("#nav .guild", { hasText: "Server" }).first();
    if ((await server.getAttribute("aria-expanded")) !== "true") await server.click();
    await page.waitForSelector(`[data-vc="${LOUNGE}"]`);
    return [ctx, page];
  };
  const [ca, a] = await open();
  await a.locator(`[data-vc="${LOUNGE}"]`).click();
  await a.waitForFunction(() => H.callState && H.callState().sound && H.callState().sound.up, null, { timeout: 20000 });
  const [cb, b] = await open();
  await b.waitForFunction(() => window.H && H.callState && H.callState().phase === "connected", null, { timeout: 10000 }).catch(() => {});
  await sleep(1500);
  check("two tabs: the second shows the call", await b.locator("#call").isVisible());
  check("two tabs: and leaves the sound to the first", !(await b.evaluate(() => H.callState().sound)) && (await b.locator("#cnote").innerText()).includes("another tab"), await b.locator("#cnote").innerText());
  check("two tabs: the first keeps it", !!(await a.evaluate(() => H.callState().sound)));
  await b.locator("#cnote button").click();
  await b.waitForFunction(() => H.callState && H.callState().sound && H.callState().sound.up, null, { timeout: 10000 }).catch(() => {});
  await sleep(500);
  check("two tabs: 'Use it here' moves the sound", !!(await b.evaluate(() => H.callState().sound)) && !(await a.evaluate(() => H.callState().sound)) && (await a.locator("#cnote").innerText()).includes("moved"), await a.locator("#cnote").innerText());
  await a.screenshot({ path: shots + "calls-1440-6-other-tab.png" });
  await b.click("#cleave");
  await a.waitForFunction(() => document.getElementById("call").hidden, null, { timeout: 10000 }).catch(() => {});
  check("two tabs: leaving in one ends it in both", await a.locator("#call").isHidden());
  await ca.close(); await cb.close();
}

if (!process.env.ONLY || process.env.ONLY === "desktop") await run("1440", { viewport: { width: 1440, height: 900 }, colorScheme: "dark" }, false);
if (!process.env.ONLY || process.env.ONLY === "light") await run("1440-light", { viewport: { width: 1440, height: 900 }, colorScheme: "light" }, false);
if (!process.env.ONLY || process.env.ONLY === "phone") await run("375", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, colorScheme: "dark" }, true);
if (!process.env.ONLY || process.env.ONLY === "reload") await reload();
if (!process.env.ONLY || process.env.ONLY === "tabs") await twoTabs();
await browser.close();
console.log(failed ? `${failed} FAILED` : "all passed");
process.exit(failed ? 1 : 0);
