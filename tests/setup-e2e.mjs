// End-to-end check of the settings panel, custom CSS, first-run page and the phone
// button, against the FAKE Discord (never the real one). Needs:
//  - the fake (testing/fake_discord.ts of yapfast) at $FAKE (default http://127.0.0.1:18512)
//  - an instance at $YAPLITE_PORT with its secret in $YAPLITE_SECRET_FILE, data folder
//    $DATA (so the check can see custom.css) and XDG_CONFIG_HOME in a temp folder: $XDG
//  - a second instance at $SETUP_PORT started with YAPLITE_FORCE_SETUP=1, an empty data folder
//    $SETUP_DATA, secret $SETUP_SECRET_FILE
//  - a third at $PHONE_PORT with YAPLITE_CLOUDFLARED=$FAKE_CLOUDFLARED (a script that logs a
//    trycloudflare address on stderr, writes its pid to $FAKE_CLOUDFLARED.pid and sleeps),
//    secret $PHONE_SECRET_FILE
//  NODE_PATH=/usr/lib/node_modules/n8n/node_modules node tests/setup-e2e.mjs
import { readFileSync, existsSync, statSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const env = process.env;
const fake = env.FAKE || "http://127.0.0.1:18512";
const base = `http://127.0.0.1:${env.YAPLITE_PORT}`;
const shots = (env.SHOTS || env.HOME + "/Documents/yaptext-shots") + "/";
mkdirSync(shots, { recursive: true });
const secret = (f) => readFileSync(f, "utf8").trim();
let failed = 0;
const check = (name, ok, extra = "") => { console.log((ok ? "PASS " : "FAIL ") + name + (extra ? "  " + extra : "")); if (!ok) failed++; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const control = (path) => fetch(fake + "/_control/" + path, { method: "POST" });
const browser = await chromium.launch({ executablePath: "/usr/bin/chromium", args: ["--no-sandbox"] });

async function login(ctx, origin, file) {
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  await page.goto(`${origin}/login?key=${secret(file)}`);
  await page.waitForSelector("#nav .guild");
  await page.waitForFunction(() => document.getElementById("dot").className === "online");
  return { page, errors };
}
const openSet = async (page, tab) => {
  if (await page.evaluate(() => matchMedia("(max-width: 760px)").matches && !document.body.classList.contains("nav"))) { await page.click("#menu"); await sleep(300); }
  await page.click("#set-btn");
  await page.waitForSelector("#set.on");
  if (tab) await page.click(`#set [data-t=${tab}]`);
};
const cookieHeader = async (ctx) => (await ctx.cookies()).map((c) => c.name + "=" + c.value).join("; ");

// ---------- the panel on a desktop and on a phone
for (const [label, opts] of [["desktop", { viewport: { width: 1440, height: 900 } }], ["phone", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true }]]) {
  const ctx = await browser.newContext({ ...opts, colorScheme: "dark", permissions: ["notifications"] });
  await ctx.addInitScript(() => {
    window.__notes = [];
    window.Notification = class { static permission = "granted"; static requestPermission() { return Promise.resolve("granted"); } constructor(t, o) { window.__notes.push([t, o && o.body]); } close() {} };
  });
  const { page, errors } = await login(ctx, base, env.YAPLITE_SECRET_FILE);
  const shot = (n) => page.screenshot({ path: shots + `setup-${label}-${n}.png` });
  const reqs = [], got = [];
  page.on("request", (r) => reqs.push(r.url()));
  page.on("response", (r) => got.push(r.url()));
  check(`${label}: the bottom bar is one Settings button`, (await page.locator("#prefs button").count()) === 1 && (await page.locator("#theme, #pics, #keys-btn").count()) === 0);
  check(`${label}: the panel is not loaded before it opens`, !reqs.some((u) => u.includes("/settings/")));
  await openSet(page);
  check(`${label}: it loads on first open`, reqs.some((u) => /\/settings\/.*\.js$/.test(u)) && reqs.some((u) => /\/settings\/.*\.css$/.test(u)));
  check(`${label}: six tabs (Voice among them)`, (await page.locator("#set .tabs [data-t]").count()) === 6);
  await shot("1-appearance");

  // appearance
  await page.check("#s-compact");
  check(`${label}: compact switches on`, await page.evaluate(() => document.documentElement.classList.contains("compact")));
  await shot("2-compact");
  await page.uncheck("#s-compact");
  check(`${label}: and off`, !(await page.evaluate(() => document.documentElement.classList.contains("compact"))));

  // custom CSS: saved on the server, linked only when set
  const plain = await page.evaluate(() => document.querySelectorAll('link[href^="/custom.css"]').length);
  await page.fill("#s-css", "html body { background: rgb(1, 2, 3) !important; }");
  await page.click("#s-csave");
  await page.waitForFunction(() => document.getElementById("s-cmsg").textContent === "Saved.");
  await page.waitForFunction(() => getComputedStyle(document.body).backgroundColor === "rgb(1, 2, 3)");
  check(`${label}: custom CSS applies at once`, plain === 0);
  check(`${label}: and is kept as custom.css in the data folder`, existsSync(env.DATA + "/custom.css") && readFileSync(env.DATA + "/custom.css", "utf8").includes("rgb(1, 2, 3)"));
  await shot("3-custom-css");
  await page.keyboard.press("Escape");
  await page.reload(); await page.waitForSelector("#nav .guild");
  const inHead = await page.evaluate(() => { const l = document.querySelector('link[href^="/custom.css"]'); return !!l && !!l.previousElementSibling && l.previousElementSibling.tagName === "STYLE"; });
  check(`${label}: after a reload the page links it after its own style`, inHead && (await page.evaluate(() => getComputedStyle(document.body).backgroundColor)) === "rgb(1, 2, 3)");
  const csp = (await ctx.request.get(base + "/")).headers()["content-security-policy"];
  check(`${label}: the policy stays strict`, /style-src 'self' 'sha256-/.test(csp) && /default-src 'none'/.test(csp) && !/script-src[^;]*unsafe/.test(csp), csp);
  // a rule that reaches out is blocked by the policy
  await openSet(page, "look");
  await page.fill("#s-css", "@import url('https://example.com/x.css'); body { background: url(https://example.com/a.png); }");
  await page.click("#s-csave");
  await page.waitForFunction(() => document.getElementById("s-cmsg").textContent === "Saved.");
  await page.reload(); await page.waitForSelector("#nav .guild");
  check(`${label}: an outside address in custom CSS is not fetched`, !got.some((u) => u.includes("example.com")) && errors.some((e) => e.includes("violates")));
  await openSet(page, "look");
  await page.click("#s-cclear");
  await page.waitForFunction(() => document.getElementById("s-cmsg").textContent === "Removed.");
  check(`${label}: Remove takes it away`, !existsSync(env.DATA + "/custom.css") && (await page.locator('link[href^="/custom.css"]').count()) === 0);
  await page.reload(); await page.waitForSelector("#nav .guild");
  check(`${label}: the page then carries no link`, (await page.locator('link[href^="/custom.css"]').count()) === 0);

  // notifications
  await openSet(page, "note");
  await shot("4-notifications");
  await page.check("#s-notif");
  await page.check("#s-snd");
  await page.keyboard.press("Escape");
  await page.reload(); await page.waitForSelector("#nav .guild");
  await sleep(700);
  check(`${label}: with notifications on, the panel's code loads at start`, await page.evaluate(() => typeof S.note === "function"));
  await page.evaluate(() => { Object.defineProperty(document, "hidden", { value: true, configurable: true }); });
  const before = await page.evaluate(() => window.__notes.length);
  await control("dm");
  await page.waitForFunction((n) => window.__notes.length > n, before, { timeout: 8000 }).catch(() => {});
  const notes = await page.evaluate(() => window.__notes);
  check(`${label}: a new DM notifies while the tab is in the background`, notes.length > before, JSON.stringify(notes.slice(-1)));
  await page.evaluate(() => { localStorage.removeItem("yaplite.notif"); localStorage.removeItem("yaplite.snd"); });

  // status
  await page.reload(); await page.waitForSelector("#nav .guild");
  await openSet(page, "status");
  await page.selectOption("#s-st", "dnd");
  await page.fill("#s-tx", "out for a walk");
  await page.click("#s-ssave");
  await page.waitForFunction(() => document.getElementById("s-smsg").textContent === "Saved." || document.getElementById("s-smsg").classList.contains("bad"));
  check(`${label}: the status saves`, (await page.textContent("#s-smsg")) === "Saved.", await page.textContent("#s-smsg"));
  await shot("5-status");
  // access and keys
  await page.click("#set [data-t=access]");
  await page.waitForSelector("#s-au1");
  await shot("6-access");
  check(`${label}: Access offers the phone, start with my PC and log out`, (await page.locator("#s-out, #s-ph, #s-au").count()) === 3);
  check(`${label}: with no cloudflared it says how to install it`, (await page.textContent("#s-ph")).includes("not installed") && (await page.textContent("#s-ph")).includes("pacman -S cloudflared"));
  await page.click("#set [data-t=keys]");
  check(`${label}: Keys lists the shortcuts`, (await page.locator("#set dt").count()) > 10);
  await shot("7-keys");
  await page.keyboard.press("Escape");
  check(`${label}: Escape closes the panel`, (await page.locator("#set.on").count()) === 0);
  check(`${label}: no other errors, and nothing from another site got through`, errors.every((e) => e.includes("violates") && e.includes("example.com")) && !got.some((u) => u.startsWith("http") && !u.startsWith(base)), errors.join("|").slice(0, 300));
  await ctx.close();
}

// ---------- start with my PC (a temp XDG_CONFIG_HOME, so nothing real is touched)
{
  const ctx = await browser.newContext({ viewport: { width: 1000, height: 800 } });
  const { page } = await login(ctx, base, env.YAPLITE_SECRET_FILE);
  await openSet(page, "access");
  await page.waitForSelector("#s-au1");
  const unit = env.XDG + "/systemd/user/yaplite.service", wants = env.XDG + "/systemd/user/default.target.wants/yaplite.service";
  check("autostart: off to start with", !(await page.isChecked("#s-au1")) && !existsSync(unit));
  await page.check("#s-au1");
  await sleep(500);
  const text = existsSync(unit) ? readFileSync(unit, "utf8") : "";
  check("autostart: a systemd user unit is written with the link that enables it", /ExecStart="[^"]*yaplite" "serve"/.test(text) && text.includes("WantedBy=default.target") && existsSync(wants), text.split("\n").find((l) => l.startsWith("ExecStart")));
  await page.reload(); await page.waitForSelector("#nav .guild");
  await openSet(page, "access"); await page.waitForSelector("#s-au1");
  check("autostart: it shows as on after a reload", await page.isChecked("#s-au1"));
  await page.uncheck("#s-au1");
  await sleep(500);
  check("autostart: unchecking removes both", !existsSync(unit) && !existsSync(wants));
  await ctx.close();
}

// ---------- log out other browsers
{
  const a = await browser.newContext({ viewport: { width: 1000, height: 800 } }), b = await browser.newContext();
  const one = await login(a, base, env.YAPLITE_SECRET_FILE);
  await login(b, base, env.YAPLITE_SECRET_FILE);
  const old = secret(env.YAPLITE_SECRET_FILE);
  await openSet(one.page, "access");
  one.page.once("dialog", (d) => d.accept());
  await one.page.click("#s-out");
  await one.page.waitForFunction(() => document.getElementById("s-omsg").textContent.startsWith("Done"));
  check("others: the other browser is out", (await b.request.get(base + "/api/lists")).status() === 404);
  check("others: this one stays in", (await a.request.get(base + "/api/lists")).status() === 200);
  check("others: the old login link no longer works", (await fetch(`${base}/login?key=${old}`)).status === 404 && secret(env.YAPLITE_SECRET_FILE) !== old);
  await a.close(); await b.close();
}

// ---------- first run: the QR code login
{
  const origin = `http://127.0.0.1:${env.SETUP_PORT}`;
  const ctx = await browser.newContext({ viewport: { width: 900, height: 800 } });
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // while the setup page waits for the real one, its polls are 404s or refused: expected
  page.on("console", (m) => { if (m.type() === "error" && !/status of 404|ERR_CONNECTION/.test(m.text())) errors.push(m.text()); });
  await page.goto(`${origin}/login?key=${secret(env.SETUP_SECRET_FILE)}`);
  await page.waitForSelector(".qr svg", { timeout: 15000 });
  check("setup: the login link lands on the setup page with a QR code", (await page.title()) === "yaplite setup" && (await page.locator(".qr svg path").count()) === 1);
  check("setup: the real page is not served yet", (await ctx.request.get(origin + "/api/lists")).status() === 404);
  await page.screenshot({ path: shots + "setup-first-run-1-code.png" });
  await control("qr-scan");
  await page.waitForFunction(() => document.getElementById("stage").textContent.includes("Scanned"), null, { timeout: 8000 });
  check("setup: scanning shows who scanned", (await page.textContent("#stage")).toLowerCase().includes("alice"));
  await page.screenshot({ path: shots + "setup-first-run-2-scanned.png" });
  await control("qr-confirm");
  await page.waitForSelector("#nav .guild", { timeout: 25000 });
  check("setup: after confirming, the real page opens", (await page.locator("#nav .guild").count()) >= 1);
  const file = env.SETUP_DATA + "/token";
  check("setup: the login is saved with mode 600", existsSync(file) && (statSync(file).mode & 0o777) === 0o600 && readFileSync(file, "utf8").length > 3);
  check("setup: no errors", errors.length === 0, errors.join("|"));
  await page.screenshot({ path: shots + "setup-first-run-3-done.png" });
  await ctx.close();
}

// ---------- the phone: a quick tunnel (a fake cloudflared here) and its QR code
{
  const origin = `http://127.0.0.1:${env.PHONE_PORT}`;
  const ctx = await browser.newContext({ viewport: { width: 1000, height: 900 } });
  const { page } = await login(ctx, origin, env.PHONE_SECRET_FILE);
  await openSet(page, "access");
  await page.waitForSelector("#s-ph1");
  check("phone: cloudflared is found, so the button is offered", (await page.textContent("#s-ph")).includes("Use on my phone"));
  await page.click("#s-ph1");
  await page.waitForSelector("#s-ph .qr svg", { timeout: 20000 });
  const shown = await page.textContent("#s-ph");
  check("phone: the address and a QR code show", /https:\/\/[a-z0-9-]+\.trycloudflare\.com/.test(shown));
  await page.screenshot({ path: shots + "setup-phone.png" });
  const running = () => { try { process.kill(Number(readFileSync(env.FAKE_CLOUDFLARED + ".pid", "utf8")), 0); return true; } catch { return false; } };
  check("phone: the tunnel program is running", running());
  const info = await (await ctx.request.get(origin + "/api/settings")).json();
  check("phone: only the logged-in user is told the link (it holds the secret)", info.phone.link.endsWith("/login?key=" + secret(env.PHONE_SECRET_FILE)) && (await fetch(origin + "/api/settings")).status === 404);
  const post = async () => (await fetch(origin + "/api/status", { method: "POST", headers: { origin: info.phone.url, "content-type": "application/json", cookie: await cookieHeader(ctx) }, body: JSON.stringify({ status: "online", text: "" }) })).status;
  check("phone: a request from the tunnel's own address is accepted", (await post()) === 200);
  await page.click("#s-ph1");
  await page.waitForSelector("#s-ph .go:not(.quiet)", { timeout: 10000 });
  await sleep(500);
  check("phone: turning it off stops the program", !running());
  check("phone: and the tunnel's address is no longer accepted", (await post()) === 404);
  await ctx.close();
}

await browser.close();
console.log(failed ? `${failed} FAILED` : "all passed");
process.exit(failed ? 1 : 0);
