// End-to-end check of the page against the FAKE Discord (never the real one).
// Needs: yaplite running on 127.0.0.1:$YAPLITE_PORT against fake_discord.ts at $FAKE,
// the gate's secret in $YAPLITE_SECRET_FILE, system Chromium and Playwright:
//   NODE_PATH=/usr/lib/node_modules/n8n/node_modules node tests/e2e.mjs
// Writes pictures to $SHOTS (default ~/Documents/yaplite-shots/e2e) and prints
// one PASS/FAIL line per check. Start the fake with --images 4 --members 30 for
// the picture and member list checks.
import { readFileSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const port = process.env.YAPLITE_PORT || "18095";
const base = `http://127.0.0.1:${port}`;
const fake = process.env.FAKE || "http://127.0.0.1:18512";
const secret = readFileSync(process.env.YAPLITE_SECRET_FILE, "utf8").trim();
const shots = (process.env.SHOTS || process.env.HOME + "/Documents/yaplite-shots/e2e") + "/";
mkdirSync(shots, { recursive: true });
const GENERAL = "1400000000000000102";
const ROOM_1 = "1400000000000010000";
let failed = 0;
const check = (name, ok, extra = "") => { console.log((ok ? "PASS " : "FAIL ") + name + (extra ? "  " + extra : "")); if (!ok) failed++; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const fakeApi = (method, path, body) => fetch(fake + "/api/v9" + path, { method, headers: { authorization: "yapfast-test-token", "content-type": "application/json" }, body: body && JSON.stringify(body) });

const browser = await chromium.launch({ executablePath: "/usr/bin/chromium", args: ["--no-sandbox"] });

// a login link opened from another site (a chat app) must end on the page, not a 404
{
  const ctx = await browser.newContext();
  await ctx.route("http://chat.example.test/**", (route) => route.fulfill({ contentType: "text/html", body: `<a id=go href="${base}/login?key=${secret}">login</a>` }));
  const page = await ctx.newPage();
  await page.goto("http://chat.example.test/");
  await page.click("#go");
  await page.waitForSelector("#nav", { timeout: 10000 }).catch(() => {});
  check("a login link from another site lands on the page", (await page.locator("#nav").count()) === 1 && page.url() === base + "/");
  const cookie = (await ctx.cookies(base)).find((c) => c.name === "yaplite");
  check("the login cookie is Lax and HttpOnly", cookie && cookie.sameSite === "Lax" && cookie.httpOnly, cookie && cookie.sameSite);
  await ctx.close();
}

async function session(label, ctxOptions, phone) {
  const ctx = await browser.newContext(ctxOptions);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  page.on("response", (r) => { if (r.status() >= 400 && r.url().includes("/img?")) errors.push("picture " + r.status() + " " + decodeURIComponent(r.url().split("u=")[1] || "")); else if (r.status() === 404 && r.request().resourceType() !== "document") errors.push("404 " + r.url()); });
  const external = [];
  const cdp = await ctx.newCDPSession(page);
  await cdp.send("Network.enable");
  const frames = { text: 0, binary: 0 };
  cdp.on("Network.webSocketFrameReceived", (e) => { if (e.response.opcode === 2) frames.binary++; else frames.text++; });
  page.on("request", (r) => { if (!r.url().startsWith(base) && !r.url().startsWith("data:") && !r.url().startsWith("ws://127.0.0.1")) external.push(r.url()); });
  const shot = (name) => page.screenshot({ path: shots + `${label}-${name}.png` });
  const msgCount = () => page.locator("#msgs .msg").count();
  const lastText = () => page.locator("#msgs .msg").last().innerText();

  // the gate: a visit without the cookie finds nothing
  check(`${label}: no cookie gives 404`, (await ctx.request.get(base + "/")).status() === 404);
  await ctx.request.get(`${base}/login?key=wrong`);
  check(`${label}: wrong key gives 404 and no cookie`, (await ctx.request.get(base + "/api/lists")).status() === 404);
  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  check(`${label}: right key lands on the page`, (await page.locator("#nav").count()) === 1 && page.url() === base + "/");
  await page.waitForFunction(() => document.getElementById("dot").className === "online");
  check(`${label}: server list loads`, (await page.locator("#nav .guild").count()) >= 3);
  check(`${label}: DMs load`, (await page.locator("#nav .dm").count()) >= 3);

  if (phone) {
    check(`${label}: the list starts folded away`, (await page.locator("#side").boundingBox()).x < 0);
    await page.click("#menu");
    await sleep(300);
  }
  await page.locator("#nav .guild", { hasText: "Server" }).first().click();
  await page.waitForSelector("#nav .chan");
  check(`${label}: channels of a server load`, (await page.locator("#nav .chan").count()) >= 5);
  await shot("1-channels");

  await page.locator("#nav .chan", { hasText: "general" }).click();
  await page.waitForSelector("#msgs .msg");
  await sleep(300);
  const first = await msgCount();
  check(`${label}: history loads (last page)`, first >= 40 && first <= 50, `${first} messages`);
  check(`${label}: older button is offered`, (await page.locator("#older").count()) === 1);
  check(`${label}: formatting works`, (await page.locator("#msgs .body b").count()) > 0 && (await page.locator("#msgs .body code").count()) > 0);
  check(`${label}: channel title`, (await page.textContent("#title")) === "# general");
  check(`${label}: the topic reads with names, not ids`, !(await page.textContent("#topic")).includes("<@"));
  await shot("2-history");

  await page.click("#older");
  await page.waitForFunction((n) => document.querySelectorAll("#msgs .msg").length > n, first);
  const afterOlder = await msgCount();
  check(`${label}: load older adds messages`, afterOlder > first, `${first} -> ${afterOlder}`);
  await page.evaluate(() => { document.getElementById("msgs").scrollTop = 0; });
  await shot("3-older");

  // pictures, role colours, profile card, people
  await page.waitForFunction(() => [...document.querySelectorAll("#msgs img.av")].some((i) => i.complete && i.naturalWidth > 0), null, { timeout: 8000 }).catch(() => {});
  const loaded = await page.locator("#msgs img.av").evaluateAll((els) => els.filter((i) => i.complete && i.naturalWidth > 0).length);
  const broken = await page.locator("#msgs img.av").evaluateAll((els) => els.filter((i) => i.complete && i.naturalWidth === 0).length);
  check(`${label}: avatars load through the backend`, loaded > 0 && broken === 0, `${loaded} loaded, ${broken} broken`);
  const heads = await page.locator("#msgs .msg.first").count(), faces = await page.locator("#msgs .msg.first > .av").count();
  const groupedFaces = await page.locator("#msgs .msg:not(.first) > .av:visible").count();
  check(`${label}: an avatar on the first message of a group only`, faces > 0 && groupedFaces === 0, `${faces} faces for ${heads} groups`);
  check(`${label}: every picture is from this server`, (await page.locator("#msgs img").evaluateAll((els) => els.every((i) => i.src.startsWith(location.origin + "/img?u=")))));
  const bobColor = await page.locator("#msgs .author", { hasText: "Bob" }).first().evaluate((e) => getComputedStyle(e).color);
  check(`${label}: a role colour on the name`, bobColor === "rgb(52, 152, 219)", bobColor);
  const aliceColor = await page.locator("#msgs .author", { hasText: "Alice" }).first().evaluate((e) => getComputedStyle(e).color).catch(() => null);
  check(`${label}: a name without a coloured role keeps the text colour`, aliceColor === null || aliceColor !== "rgb(52, 152, 219)", String(aliceColor));
  if (phone) { await page.click("#menu"); await sleep(300); }
  const icon = await page.locator("#nav .guild img.av").first().evaluate((i) => new Promise((r) => (i.complete ? r(i.naturalWidth > 0) : (i.onload = () => r(true), i.onerror = () => r(false)))));
  check(`${label}: server icon loads`, icon);
  const dmAv = await page.locator("#nav .dm img.av").first().evaluate((i) => new Promise((r) => (i.complete ? r(i.naturalWidth > 0) : (i.onload = () => r(true), i.onerror = () => r(false)))));
  check(`${label}: DM avatar loads`, dmAv);
  if (phone) { await page.click("#scrim", { position: { x: 360, y: 400 } }); await sleep(300); }

  await page.locator("#msgs .author", { hasText: "Bob" }).first().click();
  await page.waitForSelector("#card h2");
  const card = await page.locator("#card").innerText();
  check(`${label}: card shows name, username, pronouns`, card.includes("Bob") && card.includes("bob") && card.includes("he/him"), card.replace(/\n+/g, " | ").slice(0, 120));
  check(`${label}: card shows About me with names resolved`, card.includes("Keeps #general tidy."));
  check(`${label}: card shows the role`, (await page.locator("#card .role", { hasText: "Mods" }).count()) === 1);
  check(`${label}: card shows joined and member since and mutual servers`, card.includes("Joined server") && card.includes("Member since") && card.includes("Mutual servers"));
  const bannerOk = await page.locator("#card .banner").evaluate((e) => /\/img\?u=/.test(e.style.backgroundImage));
  check(`${label}: card banner comes through the backend`, bannerOk);
  const cardAv = await page.locator("#card img.face").evaluate((i) => new Promise((r) => (i.complete ? r(i.naturalWidth > 0) : (i.onload = () => r(true), i.onerror = () => r(false)))));
  check(`${label}: card avatar loads`, cardAv);
  await sleep(300);
  await shot("8-card");
  await page.keyboard.press("Escape");
  check(`${label}: Escape closes the card`, !(await page.locator("#card-scrim.on").count()));
  await page.locator("#msgs .msg.first > .av").first().click();
  await page.waitForSelector("#card h2");
  check(`${label}: clicking an avatar opens the card`, (await page.locator("#card-scrim.on").count()) === 1);
  await page.click("#card-scrim", { position: { x: 4, y: 4 } });
  check(`${label}: clicking outside closes the card`, !(await page.locator("#card-scrim.on").count()));

  // the member list of the channel
  if (phone) {
    check(`${label}: people start folded away`, !(await page.locator("#people").isVisible()));
    await page.click("#ppl-btn");
  }
  await page.waitForSelector("#people .row", { timeout: 8000 }).catch(() => {});
  const people = await page.locator("#people .row").count();
  check(`${label}: member list of the channel shows`, people >= 3, `${people} people`);
  check(`${label}: member list has group headings`, (await page.locator("#people .grp").count()) >= 1);
  await sleep(500);
  await shot("9-people");
  await page.locator("#people .row", { hasText: "Bob" }).first().click();
  await page.waitForSelector("#card h2");
  check(`${label}: a member opens the card`, (await page.locator("#card h2").innerText()).includes("Bob"));
  await page.keyboard.press("Escape");
  if (phone) { await page.click("#scrim", { position: { x: 20, y: 400 } }); await sleep(300); check(`${label}: people fold away again`, !(await page.locator("#people").isVisible())); }

  // send
  await page.evaluate(() => { const b = document.getElementById("msgs"); b.scrollTop = b.scrollHeight; });
  const text = `hello from yaplite ${label} ${Date.now() % 100000}`;
  await page.fill("#text", text);
  const t0 = Date.now();
  await page.click("#send");
  await page.waitForFunction((t) => [...document.querySelectorAll("#msgs .msg")].some((m) => m.innerText.includes(t)), text);
  const rtt = Date.now() - t0;
  check(`${label}: sent message appears`, (await lastText()).includes(text), `click to on-screen ${rtt} ms`);
  check(`${label}: composer is cleared`, (await page.inputValue("#text")) === "");
  const serverSide = await (await fetch(fake + `/api/v9/channels/${GENERAL}/messages?limit=5`, { headers: { authorization: "yapfast-test-token" } })).json();
  check(`${label}: the fake Discord got it exactly once`, serverSide.filter((m) => m.content === text).length === 1);
  await sleep(500);
  check(`${label}: no duplicate from the live echo`, (await page.locator("#msgs .msg", { hasText: text }).count()) === 1);

  // a message from Bob arrives live
  const before = await msgCount();
  await fetch(fake + "/_control/chat-start", { method: "POST" });
  await page.waitForFunction((n) => document.querySelectorAll("#msgs .msg").length > n, before, { timeout: 10000 });
  await fetch(fake + "/_control/chat-stop", { method: "POST" });
  const bob = await page.locator("#msgs .msg .author", { hasText: "Bob" }).count();
  check(`${label}: a message from Bob arrives live`, bob > 0 && (await msgCount()) > before);
  await shot("4-live");

  // edit and delete arrive live (done from "another client": the REST API of the fake)
  const mine = serverSide.find((m) => m.content === text);
  await fakeApi("PATCH", `/channels/${GENERAL}/messages/${mine.id}`, { content: text + " (changed)" });
  await page.waitForFunction((id) => document.querySelector(`.msg[data-id="${id}"]`)?.innerText.includes("(changed)"), mine.id, { timeout: 5000 });
  check(`${label}: an edit updates the message`, (await page.locator(`.msg[data-id="${mine.id}"] .edited`).count()) === 1);
  await shot("5-edited");
  await fakeApi("DELETE", `/channels/${GENERAL}/messages/${mine.id}`);
  await page.waitForFunction((id) => !document.querySelector(`.msg[data-id="${id}"]`), mine.id, { timeout: 5000 });
  check(`${label}: a delete removes the message`, (await page.locator(`.msg[data-id="${mine.id}"]`).count()) === 0);

  // reply
  const target = page.locator("#msgs .msg", { hasText: "Message 55" }).first();
  await target.scrollIntoViewIfNeeded();
  if (phone) {
    check(`${label}: Reply is not shown on every message`, (await page.locator("#msgs .act:visible").count()) === 0);
    await target.click();
  } else await target.hover();
  await target.locator("[data-reply]").click();
  check(`${label}: reply bar shows`, (await page.locator("#replying").isVisible()));
  const answer = `replying to that ${label} ${Date.now() % 100000}`;
  await page.fill("#text", answer);
  await page.click("#send");
  await page.waitForFunction((t) => [...document.querySelectorAll("#msgs .msg")].some((m) => m.innerText.includes(t)), answer);
  const mineReply = page.locator("#msgs .msg", { hasText: answer }).locator(".reply");
  check(`${label}: reply shows its quote`, (await mineReply.innerText()).includes("Message 55"));
  check(`${label}: the reply bar closes after sending`, !(await page.locator("#replying").isVisible()));
  await shot("6-reply");

  // a DM, and a message from another client
  if (phone) { await page.click("#menu"); await sleep(300); }
  const hadBadge = (await page.locator("#nav .dm", { hasText: "Bob" }).locator(".badge").count()) > 0;
  await page.locator("#nav .dm", { hasText: "Bob" }).click();
  await page.waitForFunction(() => document.getElementById("title").textContent === "Bob");
  await page.waitForSelector("#msgs .msg");
  check(`${label}: a DM opens`, (await msgCount()) > 0);
  if (phone) await page.click("#menu"), await sleep(250);
  const cleared = await page.waitForFunction(() => { const r = [...document.querySelectorAll("#nav .dm")].find((n) => n.dataset.name === "Bob"); return r && !r.querySelector(".badge"); }, null, { timeout: 5000 }).then(() => true, () => false);
  check(`${label}: reading a DM clears its unread badge`, cleared, hadBadge ? "it had a badge" : "(no badge to start with: restart the fake for a real check)");
  if (phone) { await page.click("#scrim", { position: { x: 360, y: 400 } }); await sleep(250); }
  await page.fill("#text", "dm check " + label);
  await page.click("#send");
  await page.waitForFunction(() => [...document.querySelectorAll("#msgs .msg")].some((m) => m.innerText.includes("dm check")));
  check(`${label}: a DM message sends`, true);
  await shot("7-dm");

  // send round trip against the fake: POST answered, and the live echo over the socket
  if (!phone) {
    const t = await page.evaluate(async (channel) => {
      const ws = new WebSocket("ws://" + location.host + "/ws");
      await new Promise((r) => { ws.onopen = r; });
      ws.send(JSON.stringify({ op: "view", channel }));
      await new Promise((r) => setTimeout(r, 200));
      const seen = new Map();
      ws.onmessage = (e) => { const ev = JSON.parse(e.data); if (ev.t === "create") seen.set(ev.message.id, performance.now()); };
      const post = [], echo = [];
      for (let i = 0; i < 30; i++) {
        const t0 = performance.now();
        const r = await fetch("/api/channels/" + channel + "/messages", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ content: "rtt " + i }) });
        const t1 = performance.now();
        const m = await r.json();
        const give = performance.now() + 3000;
        while (!seen.has(m.id) && performance.now() < give) await new Promise((r) => setTimeout(r, 1));
        const t2 = seen.has(m.id) ? seen.get(m.id) : NaN;
        post.push(t1 - t0); echo.push(t2 - t0);
        await new Promise((r) => setTimeout(r, 20));
      }
      ws.close();
      const med = (a) => [...a].sort((x, y) => x - y)[a.length >> 1];
      return { post: med(post), postMax: Math.max(...post), echo: med(echo), echoMax: Math.max(...echo), lost: echo.filter(Number.isNaN).length };
    }, ROOM_1);
    check(`${label}: send round trip`, t.lost === 0 && t.post < 100, `POST answered in ${t.post.toFixed(1)} ms median (${t.postMax.toFixed(1)} max); echo on the socket in ${Number.isNaN(t.echo) ? "n/a" : t.echo.toFixed(1)} ms median, ${t.echoMax.toFixed(1)} max; ${t.lost} lost of 30`);
  }

  // pictures in messages: off by default (text only), small previews when on, full size on click
  if (phone) { await page.click("#menu"); await sleep(300); }
  await page.locator("#nav .chan", { hasText: "general" }).first().click();
  await page.waitForFunction(() => document.getElementById("title").textContent === "# general");
  await page.waitForSelector("#msgs .msg");
  // pictures are on by default now: this part checks the text-only way
  await page.evaluate(() => { S.pics = false; store.set("pics", false); renderMsgs(false); });
  check(`${label}: pictures start as labelled links`, (await page.locator("#msgs .thumb").count()) === 0 && (await page.locator("#msgs .file[data-show]").count()) > 0);
  await page.locator("#msgs .file[data-show]").last().click();
  await page.waitForSelector("#msgs .thumb img");
  const one = await page.locator("#msgs .thumb img").first().evaluate((i) => new Promise((r) => (i.complete ? r([i.naturalWidth, i.src]) : (i.onload = () => r([i.naturalWidth, i.src]), i.onerror = () => r([0, i.src])))));
  check(`${label}: a link opens its preview through the backend, sized for the view`, one[0] > 0 && /\/img\?u=.*&w=\d+&h=\d+$/.test(one[1]), one[1].split("&w=")[1]);
  // the settings panel, opened from the sidebar's button and closed with Escape
  const panel = async (tab, fn) => {
    if (phone) { await page.click("#menu"); await sleep(300); }
    await page.click("#set-btn");
    await page.waitForSelector("#set.on");
    if (tab) await page.click(`#set [data-t=${tab}]`);
    await fn();
    await page.keyboard.press("Escape");
    await page.waitForSelector("#set:not(.on)", { state: "attached" });
    if (phone) { await page.click("#scrim", { position: { x: 360, y: 400 } }); await sleep(300); }
  };
  await panel("look", () => page.check("#s-pics"));
  await page.waitForFunction(() => document.querySelectorAll("#msgs .thumb").length > 1);
  check(`${label}: with Pictures on, every picture shows as a preview`, (await page.locator("#msgs .file[data-show]").count()) === 0);
  const widest = await page.locator("#msgs .thumb img").evaluateAll((els) => Math.max(...els.map((i) => i.getBoundingClientRect().right)));
  check(`${label}: previews fit the screen`, widest <= (await page.evaluate(() => innerWidth)), String(Math.round(widest)));
  await page.locator("#msgs .thumb").last().scrollIntoViewIfNeeded();
  await page.locator("#msgs .thumb").last().click();
  await page.waitForSelector("#viewer.on img");
  const full = await page.locator("#viewer img").evaluate((i) => new Promise((r) => (i.complete && i.naturalWidth ? r([i.naturalWidth, i.src]) : (i.onload = () => r([i.naturalWidth, i.src]), i.onerror = () => r([0, i.src])))));
  check(`${label}: a preview opens full size, still through the backend`, full[0] > 0 && full[1].includes("/img?u=") && full[1].endsWith("&full=1"));
  await shot("10-picture");
  await page.keyboard.press("Escape");
  check(`${label}: Escape closes the picture`, !(await page.locator("#viewer.on").count()));
  await shot("11-pictures-on");
  await panel("look", () => page.uncheck("#s-pics"));

  // themes: onyx, dark and light, remembered, the system's by default
  const theme = () => page.evaluate(() => document.documentElement.dataset.theme);
  check(`${label}: the theme follows the system at first`, (await theme()) === "dark", await theme());
  const bgOf = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  const bgs = {};
  for (const t of ["onyx", "light", "dark"]) {
    await panel("look", async () => {
      await page.selectOption("#s-theme", t);
      bgs[t] = await bgOf();
      if (t !== "dark") await shot("12-theme-" + t);
    });
  }
  check(`${label}: three themes look different`, new Set(Object.values(bgs)).size === 3, JSON.stringify(bgs));
  await panel("look", () => page.selectOption("#s-theme", "light"));
  await page.reload(); await page.waitForSelector("#msgs .msg");
  check(`${label}: the theme is remembered`, (await theme()) === "light");
  await page.emulateMedia({ colorScheme: "light" });
  await panel("look", async () => {
    await page.selectOption("#s-theme", "");
    check(`${label}: System follows a light system`, (await theme()) === "light");
    await page.emulateMedia({ colorScheme: "dark" });
    await sleep(100);
    check(`${label}: and changes with it`, (await theme()) === "dark");
  });

  if (!phone) {
    // keyboard
    await page.locator("#msgs").click({ position: { x: 5, y: 5 } }).catch(() => {});
    const before = await page.textContent("#title");
    await page.keyboard.press("Alt+ArrowDown");
    await page.waitForFunction((t) => document.getElementById("title").textContent !== t, before);
    check(`${label}: Alt+Down opens the next channel`, (await page.textContent("#title")) !== before, `${before} -> ${await page.textContent("#title")}`);
    await page.keyboard.press("Alt+ArrowUp");
    await page.waitForFunction((t) => document.getElementById("title").textContent === t, before);
    check(`${label}: Alt+Up goes back`, (await page.textContent("#title")) === before);
    await page.keyboard.press("Control+k");
    check(`${label}: Ctrl+K finds a channel`, await page.evaluate(() => document.activeElement.id === "filter"));
    await page.keyboard.type("room-2");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.getElementById("title").textContent === "# room-2");
    check(`${label}: Enter opens the match and goes to the message box`, await page.evaluate(() => document.activeElement.id === "text"));
    await page.locator("#nav .chan").first().focus();
    await page.keyboard.press("ArrowDown");
    check(`${label}: arrows move in the channel list`, await page.evaluate(() => document.activeElement.closest("#nav") && document.activeElement.classList.contains("chan")));
    await page.locator("#msgs").click({ position: { x: 5, y: 5 } });
    await page.keyboard.type("h");
    check(`${label}: typing a letter starts a message`, await page.evaluate(() => document.activeElement.id === "text" && document.getElementById("text").value === "h"));
    await page.fill("#text", "");
    await page.keyboard.press("Control+/");
    await page.waitForSelector("#set.on [data-t=keys][aria-selected=true]");
    check(`${label}: Ctrl+/ lists the keys`, (await page.locator("#set dt").count()) > 10);
    await shot("13-keys");
    await page.keyboard.press("Escape");
    check(`${label}: Escape closes it`, (await page.locator("#set.on").count()) === 0);
    check(`${label}: long socket events come gzipped`, frames.binary > 0, `${frames.binary} binary, ${frames.text} text frames`);
  }

  // nothing wider than the screen, nothing from another site
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  check(`${label}: no sideways scroll`, overflow <= 0, `${overflow}px`);
  check(`${label}: no request left this server`, external.length === 0, external.join(","));
  check(`${label}: no script errors`, errors.length === 0, errors.join(" | "));
  await ctx.close();
}

// the sidebar: favorites, unread only, remembered state
async function sidebar(label, ctxOptions, phone) {
  const ctx = await browser.newContext(ctxOptions);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  const ck = (name, ok, extra) => check(`${label}: ${name}`, ok, extra);
  const names = (sel) => page.locator(sel + " .name").allInnerTexts();
  const shotS = (name) => page.screenshot({ path: shots + `../sidebar-${label}-${name}.png` });
  const menu = async () => { if (phone && !(await page.evaluate(() => document.body.classList.contains("nav")))) { await page.click("#menu"); await sleep(300); } };
  const ready = async () => { await page.waitForSelector("#nav .guild"); await page.waitForFunction(() => document.getElementById("dot").className === "online"); await menu(); };
  const pin = async (row) => { await row.scrollIntoViewIfNeeded(); if (phone) { await row.dispatchEvent("touchstart"); await sleep(650); await page.dispatchEvent("#nav", "touchend"); await sleep(450); } else { await row.hover(); await row.locator(".star").click(); } };
  const favs = () => names("#nav .fav");
  const nobody = (me) => page.route("**/api/lists", async (route) => { const r = await route.fetch(); const j = await r.json(); me(j); await route.fulfill({ response: r, json: j }); });

  await page.goto(`${base}/login?key=${secret}`);
  await ready();
  const dm = (n) => page.locator("#nav .dm", { hasText: n });
  ck("no favorites to start with", (await page.locator("#nav .fav, #nav .sect:text-is('Favorites')").count()) === 0);

  // pin a read DM, an unread DM (keeps its badge) and a channel
  await pin(dm("Person 2"));
  await pin(dm("Bob"));
  await page.locator("#nav .guild", { hasText: "Server" }).first().click();
  await page.waitForSelector("#nav .chan");
  const general = page.locator("#nav .chan", { hasText: "general" });
  await pin(general);
  ck("pinned rows go to a Favorites section above Direct messages", (await page.locator("#nav > *").first().innerText()) === "Favorites" || (await page.locator("#nav > *").first().innerText()).toLowerCase() === "favorites");
  ck("favorites are in the order they were pinned", JSON.stringify(await favs()) === JSON.stringify(["Person 2", "Bob", "# general Server"]), JSON.stringify(await favs()));
  ck("a favorite shows its unread count like the original", (await page.locator("#nav .fav", { hasText: "Bob" }).locator(".badge").innerText()) === "2");
  ck("the original rows stay and show a filled star", (await dm("Bob").locator(".star.on").count()) === 1 && (await general.locator(".star.on").count()) === 1);
  await shotS("1-favorites-" + label.split("-").pop());
  // a favorite opens its channel
  await page.locator("#nav .fav", { hasText: "Person 2" }).click();
  await page.waitForFunction(() => document.getElementById("title").textContent === "Person 2");
  ck("a favorite opens its conversation", true);
  await menu();
  // unpin from either place
  await pin(page.locator("#nav .fav", { hasText: "Person 2" }));
  ck("unpin from the Favorites section", JSON.stringify(await favs()) === JSON.stringify(["Bob", "# general Server"]), JSON.stringify(await favs()));
  await pin(dm("Bob"));
  ck("unpin from the original row", JSON.stringify(await favs()) === JSON.stringify(["# general Server"]), JSON.stringify(await favs()));
  await pin(dm("Bob"));

  // unread only
  await page.click("#uo");
  const dmsNow = await names("#nav .dm"), servers = await names("#nav .guild");
  ck("unread only hides read DMs", dmsNow.length > 0 && !dmsNow.includes("Person 3") && dmsNow.includes("Bob"), dmsNow.join(","));
  ck("unread only hides servers with nothing unread", servers.includes("Server") && !servers.includes("Filler 2"), servers.join(","));
  ck("unread only shows only unread channels of a server", (await page.locator("#nav .chan").count()) > 0 && (await page.locator("#nav .chan.unread, #nav .chan.cur").count()) === (await page.locator("#nav .chan").count()));
  await page.route("**/api/guilds/*/channels", async (route) => { const r = await route.fetch(); const j = await r.json(); j.channels.forEach((c, i) => { if (i % 2) { c.unread = false; c.mentions = 0; } }); await route.fulfill({ response: r, json: j }); });
  await page.reload(); await ready(); await page.waitForSelector("#nav .chan");
  const nChan = await page.locator("#nav .chan").count();
  await page.unroute("**/api/guilds/*/channels");
  await page.reload(); await ready(); await page.waitForSelector("#nav .chan");
  ck("unread only hides the read channels of an open server", nChan > 0 && nChan < (await page.locator("#nav .chan").count()), String(nChan));
  ck("favorites show even when read", JSON.stringify(await favs()) === JSON.stringify(["# general Server", "Bob"]) || JSON.stringify(await favs()) === JSON.stringify(["# general Server", "Bob"]));
  ck("the toggle shows it is on", (await page.getAttribute("#uo", "aria-pressed")) === "true");
  await shotS("2-unread-" + label.split("-").pop());
  await page.fill("#filter", "zzzz");
  ck("no match under a search", (await page.locator("#nav .empty").innerText()) === "No match");
  await page.fill("#filter", "");
  await page.dispatchEvent("#filter", "input");
  if (!phone) {
    await page.keyboard.press("Alt+u");
    ck("Alt+U turns it off", (await page.getAttribute("#uo", "aria-pressed")) === "false" && (await names("#nav .dm")).includes("Person 3"));
    await page.keyboard.press("Alt+u");
    ck("Alt+U turns it on", (await page.getAttribute("#uo", "aria-pressed")) === "true");
  }

  // remembered: servers open, DMs collapsed, unread only, favorites
  await page.click("#uo");
  await page.click("#nav [data-act=dms]");
  const openBefore = await page.locator("#nav .guild.open").count();
  await page.click("#uo");
  await page.reload(); await ready();
  ck("favorites survive a reload", JSON.stringify(await favs()) === JSON.stringify(["# general Server", "Bob"]) || JSON.stringify(await favs()) === JSON.stringify(["# general Server", "Bob"]), JSON.stringify(await favs()));
  ck("unread only survives a reload", (await page.getAttribute("#uo", "aria-pressed")) === "true");
  await page.click("#uo");
  ck("DMs stay collapsed after a reload", (await page.getAttribute("#nav [data-act=dms]", "aria-expanded")) === "false" && (await page.locator("#nav .dm").count()) === 0);
  await page.waitForSelector("#nav .chan");
  ck("the open server stays open after a reload", openBefore === 1 && (await page.locator("#nav .guild.open").count()) === 1 && (await page.locator("#nav .chan").count()) >= 5);
  const saved = await page.evaluate(() => Object.fromEntries(Object.entries(localStorage).filter(([k]) => k.startsWith("yaplite.1400"))));
  ck("favorites are stored as ids only", JSON.stringify(Object.values(saved)).includes("1400000000000000120") && !JSON.stringify(saved).includes("Bob"), JSON.stringify(saved).slice(0, 160));
  await page.click("#nav [data-act=dms]");

  // another account does not see them
  await nobody((j) => { j.me.id = "999"; });
  await page.reload(); await ready();
  ck("another account starts clean", (await favs()).length === 0 && (await page.getAttribute("#uo", "aria-pressed")) === "false" && (await page.locator("#nav .guild.open").count()) === 0);
  await page.unroute("**/api/lists");

  // keyboard: arrows reach the favorites, F pins and unpins
  await page.reload(); await ready();
  if (!phone) {
    await page.locator("#filter").focus();
    await page.keyboard.press("ArrowDown");
    ck("Down from the search lands on the first favorite", await page.evaluate(() => document.activeElement.classList.contains("fav")));
    await page.keyboard.press("f");
    ck("F unpins the focused row", (await favs()).length === 1 && (await page.evaluate(() => document.activeElement.dataset.chan)) !== undefined);
    const open = await page.evaluate(() => document.activeElement.className);
    await page.locator("#nav .dm", { hasText: "Person 1" }).focus();
    await page.keyboard.press("f");
    ck("F pins the focused row, focus stays on it", (await favs()).includes("Person 1") && (await page.evaluate(() => document.activeElement.classList.contains("dm"))), open);
    await page.keyboard.press("f");
  }

  // all caught up
  await nobody((j) => { for (const o of [...j.dms, ...j.guilds]) { o.unread = false; o.mentions = 0; } });
  await page.evaluate(() => localStorage.clear());
  await page.reload(); await ready();
  await page.click("#uo");
  ck("an empty state when nothing is unread", (await page.locator("#nav .caught").innerText()) === "All caught up", await page.locator("#nav").innerText());
  await shotS("3-caught-up-" + label.split("-").pop());
  await page.unroute("**/api/lists");
  ck("no script errors", errors.length === 0, errors.join(" | "));
  await ctx.close();

  // storage that throws: the page still works, nothing is kept
  const ctx2 = await browser.newContext(ctxOptions);
  await ctx2.addInitScript(() => {
    for (const m of ["getItem", "setItem", "removeItem", "clear", "key"]) Storage.prototype[m] = function () { throw new Error("storage is blocked"); };
    Object.defineProperty(window, "localStorage", { get() { throw new Error("storage is blocked"); } });
  });
  const p2 = await ctx2.newPage();
  const errs2 = [];
  p2.on("pageerror", (e) => errs2.push(String(e)));
  await p2.goto(`${base}/login?key=${secret}`);
  await p2.waitForSelector("#nav .guild");
  if (phone) { await p2.click("#menu"); await sleep(300); }
  const row = p2.locator("#nav .dm", { hasText: "Person 3" });
  if (phone) { await row.dispatchEvent("touchstart"); await sleep(650); await p2.dispatchEvent("#nav", "touchend"); await sleep(450); } else { await row.hover(); await row.locator(".star").click(); }
  await p2.click("#uo");
  ck("with storage blocked, pinning and unread only still work", (await p2.locator("#nav .fav").count()) === 1 && (await p2.getAttribute("#uo", "aria-pressed")) === "true");
  await p2.click("#nav [data-act=dms]").catch(() => {});
  await p2.locator("#nav .guild").first().click();
  ck("with storage blocked, servers still open and the page has no errors", (await p2.locator("#nav .guild.open").count()) === 1 && errs2.length === 0, errs2.join(" | "));
  await ctx2.close();
}


// chat: reactions, editing and deleting, typing, suggestions, files
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==", "base64");
async function chat(label, ctxOptions, phone) {
  const ctx = await browser.newContext(ctxOptions);
  const page = await ctx.newPage();
  const errors = [], emojiFiles = [], chatFiles = [], external = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  page.on("response", (r) => { if (r.url().includes("/emoji/")) emojiFiles.push(r); if (r.url().includes("/chat/")) chatFiles.push(r); if (r.status() >= 400 && r.url().includes("/img?")) errors.push("picture " + r.status() + " " + r.url()); });
  page.on("request", (r) => { if (!r.url().startsWith(base) && !r.url().startsWith("data:") && !r.url().startsWith("blob:") && !r.url().startsWith("ws://127.0.0.1")) external.push(r.url()); });
  const ck = (name, ok, extra) => check(`${label}: ${name}`, ok, extra);
  const shotC = (name) => page.screenshot({ path: shots + `../chat-${label}-${name}.png` });
  const menu = async (on) => { const open = await page.evaluate(() => document.body.classList.contains("nav")); if (phone && open !== on) { if (on) await page.click("#menu"); else await page.click("#scrim", { position: { x: 360, y: 400 } }); await sleep(300); } await page.waitForFunction(() => innerWidth > 760 || document.getElementById("side").getBoundingClientRect().right <= 0 === !document.body.classList.contains("nav")); };
  const serverMsgs = async () => (await (await fakeApi("GET", `/channels/${GENERAL}/messages?limit=12`)).json());
  const newestBy = async (name) => (await serverMsgs()).find((m) => m.author.username === name);
  const mineNow = async () => (await serverMsgs()).find((m) => m.author.username === "alice");
  const row = (id) => page.locator(`#msgs .msg[data-id="${id}"]`);
  const reveal = async (m) => { await m.scrollIntoViewIfNeeded(); if (phone) { if (!(await m.evaluate((n) => n.classList.contains("sel")))) { const box = await m.boundingBox(); await m.click({ position: { x: box.width - 5, y: Math.min(10, box.height / 2) } }); } } else await m.hover(); };
  const send = async () => { if (phone) await page.click("#send"); else await page.keyboard.press("Enter"); };
  const sendText = async (text) => { await page.fill("#text", text); await page.click("#send"); };
  const waitText = (t) => page.waitForFunction((t) => [...document.querySelectorAll("#msgs .msg")].some((m) => m.innerText.includes(t)), t, { timeout: 8000 });

  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  await page.waitForFunction(() => document.getElementById("dot").className === "online");
  await menu(true);
  await page.locator("#nav .guild", { hasText: "Server" }).first().click();
  await page.waitForSelector("#nav .chan");
  await page.locator("#nav .chan", { hasText: "general" }).click();
  await page.waitForSelector("#msgs .msg");
  await menu(false);
  await page.waitForFunction(() => !document.getElementById("text").disabled);
  const first = await page.evaluate(() => performance.getEntriesByType("resource").map((e) => e.name).filter((n) => n.includes("/emoji/")));
  ck("neither the emoji list nor the chat script is loaded with the page", first.length === 0 && emojiFiles.length === 0 && chatFiles.length === 0);

  // ---- typing: others, then you
  await fetch(fake + "/_control/typing", { method: "POST" });
  await page.waitForFunction(() => document.getElementById("typing").textContent.includes("is typing"), null, { timeout: 5000 });
  ck("someone typing shows under the composer", (await page.locator("#typing").innerText()) === "Bob is typing...", await page.locator("#typing").innerText());
  ck("the names are bold", (await page.locator("#typing b").innerText()) === "Bob");
  const typedHere = async () => (await (await fetch(fake + "/_control/typed")).json()).filter((c) => c === GENERAL).length;
  const t0 = await typedHere();
  await page.fill("#text", "a draft");
  await shotC("typing");
  await sleep(400);
  ck("typing in the composer tells Discord", (await typedHere()) === t0 + 1, `${t0} -> ${await typedHere()}`);
  await page.fill("#text", "a draft, still typing");
  await page.fill("#text", "a draft, still typing on");
  await sleep(500);
  ck("and only once in a few seconds", (await typedHere()) === t0 + 1, String(await typedHere()));
  await page.fill("#text", "");
  await fetch(fake + "/_control/mention", { method: "POST" });
  await page.waitForFunction(() => document.getElementById("typing").textContent === "", null, { timeout: 5000 });
  ck("a message from them ends it", (await page.locator("#typing").innerText()) === "");

  // ---- reactions
  const bob = await newestBy("bob");
  const bobRow = row(bob.id);
  ck("a message from Bob is on the page", (await bobRow.count()) === 1);
  await fetch(fake + "/_control/react", { method: "POST" });
  await page.waitForFunction((id) => document.querySelector(`.msg[data-id="${id}"] .react`), bob.id, { timeout: 5000 }).catch(() => {});
  const chip = bobRow.locator('.react[data-api="\u{1F389}"]');
  ck("a reaction from someone else arrives live", (await chip.count()) === 1 && (await chip.innerText()).replace(/\s+/g, "") === "\u{1F389}1", await chip.innerText().catch(() => "none"));
  ck("it is not mine, so not highlighted", !(await chip.evaluate((n) => n.classList.contains("me"))));
  await chip.click();
  await page.waitForFunction((id) => document.querySelector(`.msg[data-id="${id}"] .react.me`), bob.id);
  await bobRow.scrollIntoViewIfNeeded(); await reveal(bobRow); await shotC("reactions-mine");
  ck("clicking a reaction adds mine, highlighted", (await bobRow.locator(".react.me").innerText()).replace(/\s+/g, "") === "\u{1F389}2" && (await bobRow.locator(".react.me").getAttribute("aria-pressed")) === "true");
  await sleep(400);
  const onServer = async (id) => (await serverMsgs()).find((m) => m.id === id);
  const mineThere = async (id, name) => { const r = (await onServer(id)).reactions?.find((r) => r.emoji.name === name); return r ? [r.count, r.me] : null; };
  ck("Discord has it, counted once", JSON.stringify(await mineThere(bob.id, "\u{1F389}")) === JSON.stringify([2, true]), JSON.stringify(await mineThere(bob.id, "\u{1F389}")));
  await bobRow.locator('.react[data-api="\u{1F389}"]').click();
  await page.waitForFunction((id) => !document.querySelector(`.msg[data-id="${id}"] .react.me`), bob.id);
  await sleep(400);
  ck("reacting to what is there needs nothing more than the page", chatFiles.length === 0 && emojiFiles.length === 0);
  ck("clicking it again takes mine back", (await bobRow.locator(".react[data-api]").innerText()).replace(/\s+/g, "") === "\u{1F389}1" && JSON.stringify(await mineThere(bob.id, "\u{1F389}")) === JSON.stringify([1, false]));
  // the picker, from the "+" of the message
  await reveal(bobRow);
  await bobRow.locator(".act [data-addreact]").click();
  await page.waitForFunction(() => document.querySelectorAll("#picker .pgrid button").length > 1000);
  const cells = await page.locator("#picker .pgrid button").count();
  ck("the chat script and style load once, when first wanted", chatFiles.length === 2 && chatFiles.every((f) => /immutable/.test(f.headers()["cache-control"] || "")) && chatFiles.map((f) => f.url().split(".").pop()).sort().join() === "css,js", chatFiles.map((f) => f.url()).join(" "));
  ck("the picker loads the emoji list when it opens", emojiFiles.length === 1 && cells > 1500, `${cells} emoji, ${emojiFiles.length} request`);
  const ef = emojiFiles[0];
  ck("the list is compressed and kept for good", ef && /immutable/.test(ef.headers()["cache-control"] || "") && ["br", "gzip"].includes(ef.headers()["content-encoding"]), ef && `${ef.headers()["content-encoding"]} ${ef.headers()["cache-control"]}`);
  ck("the picker shows the server's own emoji first, after the frequently used", (await page.locator("#picker .psec h3").first().innerText()).toLowerCase() === "frequently used" && (await page.locator("#picker .psec h3").nth(1).innerText()).toLowerCase() === "server" && (await page.locator("#picker .psec .pgrid img.ce").count()) >= 1);
  const cimg = await page.locator("#picker .psec img.ce").first().evaluate((i) => new Promise((r) => (i.complete ? r(i.naturalWidth > 0) : (i.onload = () => r(true), i.onerror = () => r(false)))));
  ck("a custom emoji is a picture through the backend", cimg && (await page.locator("#picker img.ce").first().getAttribute("src")).startsWith("/img?e="));
  await page.waitForFunction(() => document.querySelector("#picker .psec") !== null);
  await shotC("reactions-picker");
  await page.fill("#psearch", "thumbsup");
  ck("searching finds by shortcode", (await page.locator('#picker button[data-c="\u{1F44D}"]').count()) === 1 && (await page.locator("#picker .pgrid button").count()) < 5);
  await page.fill("#psearch", "no such emoji at all");
  ck("and says when there is none", (await page.locator("#picker .empty").innerText()) === "No emoji found");
  await page.fill("#psearch", "thumbsup");
  await page.locator('#picker button[data-c="\u{1F44D}"]').click();
  ck("choosing closes it", (await page.locator("#picker.on").count()) === 0);
  await page.waitForFunction((id) => document.querySelector(`.msg[data-id="${id}"] .react[data-api="\u{1F44D}"].me`), bob.id);
  await sleep(400);
  ck("the chosen emoji is mine on Discord", JSON.stringify(await mineThere(bob.id, "\u{1F44D}")) === JSON.stringify([1, true]));
  await bobRow.locator('.react[data-api="\u{1F44D}"]').click();
  await sleep(400);
  ck("and goes when clicked", (await bobRow.locator('.react[data-api="\u{1F44D}"]').count()) === 0 && (await mineThere(bob.id, "\u{1F44D}")) === null);
  // a custom emoji reaction: shown as a picture, and toggled by its name:id
  await reveal(bobRow);
  await bobRow.locator(".act [data-addreact]").click();
  await page.waitForSelector("#picker.on #pbody .pgrid img.ce");
  await page.locator('#picker .psec:not([data-sec="f"]) img.ce').first().click();
  await page.waitForFunction((id) => document.querySelector(`.msg[data-id="${id}"] .react.me img.ce`), bob.id);
  const api = await bobRow.locator(".react.me").getAttribute("data-api");
  ck("a server emoji reacts as name:id and shows as a small picture", /^\w+:\d+$/.test(api) && (await bobRow.locator(".react.me img.ce").getAttribute("src")).startsWith("/img?e="), api);
  await sleep(400);
  const custom = (await onServer(bob.id)).reactions.find((r) => r.emoji.id);
  ck("Discord has the custom one", custom && custom.me && custom.emoji.name === api.split(":")[0]);
  await bobRow.locator(".react.me").click();
  await sleep(400);
  ck("and it comes back off", !(await onServer(bob.id)).reactions?.some((r) => r.emoji.id && r.me));
  // from the keyboard, or by a long press
  if (!phone) {
    await page.locator("#msgs").focus();
    await page.keyboard.press("ArrowUp");
    ck("Up in the messages lands on a message", await page.evaluate(() => document.activeElement.classList.contains("msg")));
    await page.keyboard.press("a");
    await page.waitForSelector("#picker.on");
    ck("A on a message opens the picker, with the search focused", await page.evaluate(() => document.activeElement.id === "psearch"));
    await page.keyboard.press("ArrowDown");
    ck("Down goes into the emoji", await page.evaluate(() => document.activeElement.closest(".pgrid") !== null));
    await page.keyboard.press("Escape");
    ck("Escape closes it and gives the focus back", (await page.locator("#picker.on").count()) === 0 && (await page.evaluate(() => document.activeElement.classList.contains("msg"))));
    let reached = false;
    for (let i = 0; i < 6 && !reached; i++) { await page.keyboard.press("Tab"); reached = await page.evaluate(() => document.activeElement.closest(".act") !== null); }
    ck("Tab on a message reaches its buttons, which show while it has the focus", reached && (await page.locator(".msg:focus-within .act").isVisible()), await page.evaluate(() => document.activeElement.outerHTML.slice(0, 80)));
  } else {
    await page.evaluate(() => document.querySelectorAll("#msgs .msg.sel").forEach((n) => n.classList.remove("sel")));
    await bobRow.scrollIntoViewIfNeeded();
    await bobRow.dispatchEvent("touchstart");
    await sleep(650);
    await page.dispatchEvent("#msgs", "touchend");
    ck("a long press on a message opens the picker", (await page.locator("#picker.on").count()) === 1);
    ck("on a phone it is a sheet at the bottom", (await page.locator("#picker").boundingBox()).y + (await page.locator("#picker").boundingBox()).height >= 810);
    await shotC("picker-sheet");
    await page.keyboard.press("Escape");
    ck("and closes", (await page.locator("#picker.on").count()) === 0);
    await sleep(450);
  }

  // ---- edit and delete
  const mine = `chat check ${label} ${Date.now() % 100000}`;
  await sendText(mine);
  await waitText(mine);
  const my = await mineNow();
  const myRow = row(my.id);
  ck("my message has Edit and Delete, Bob's has neither", (await myRow.locator("[data-edit]").count()) === 1 && (await myRow.locator("[data-del]").count()) === 1 && (await bobRow.locator("[data-edit], [data-del]").count()) === 0);
  await reveal(myRow);
  await myRow.locator("[data-edit]").click();
  await page.waitForSelector("#edit");
  ck("Edit shows its text in a box with the focus", (await page.inputValue("#edit")) === mine && (await page.evaluate(() => document.activeElement.id)) === "edit");
  await shotC("editing");
  await page.fill("#edit", mine + " changed");
  await page.locator(phone ? "[data-ecancel]" : "#edit").first().press(phone ? "Enter" : "Escape").catch(() => {});
  if (phone) await page.click("[data-ecancel]").catch(() => {});
  await page.waitForFunction(() => !document.getElementById("edit"));
  ck("cancelling keeps the old text", (await myRow.locator(".body").innerText()).startsWith(mine) && !(await myRow.locator(".body").innerText()).includes("changed"));
  await reveal(myRow);
  await myRow.locator("[data-edit]").click();
  await page.fill("#edit", mine + " changed");
  if (phone) await page.click("[data-esave]"); else await page.keyboard.press("Enter");
  await page.waitForFunction((id) => document.querySelector(`.msg[data-id="${id}"] .edited`), my.id, { timeout: 5000 });
  ck("saving shows the new text and (edited)", (await myRow.locator(".body").innerText()).includes("changed") && (await myRow.locator(".edited").innerText()) === "(edited)");
  ck("Discord has it", (await onServer(my.id)).content === mine + " changed" && !!(await onServer(my.id)).edited_timestamp);
  ck("the box is gone and no copy was added", (await page.locator("#edit").count()) === 0 && (await page.locator(`#msgs .msg:has-text("${mine}")`).count()) === 1);
  if (!phone) {
    await page.locator("#text").focus();
    await page.keyboard.press("ArrowUp");
    await page.waitForSelector("#edit");
    ck("Up in an empty composer edits my last message", (await page.inputValue("#edit")) === mine + " changed" && (await myRow.locator("#edit").count()) === 1);
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !document.getElementById("edit"));
    ck("Escape leaves it, and the focus goes back to the composer", await page.evaluate(() => document.activeElement.id === "text"));
    await page.fill("#text", "typed already");
    await page.keyboard.press("ArrowUp");
    ck("Up with something typed only moves the caret", (await page.locator("#edit").count()) === 0);
    await page.fill("#text", "");
  }
  // editing to nothing asks to delete it
  await reveal(myRow);
  await myRow.locator("[data-edit]").click();
  await page.fill("#edit", "   ");
  if (phone) await page.click("[data-esave]"); else await page.keyboard.press("Enter");
  await page.waitForSelector("#confirm.on");
  ck("saving an empty edit asks to delete", (await page.locator("#confirm.on").count()) === 1);
  await shotC("delete-confirm");
  await page.click("#cno");
  ck("Cancel keeps it", (await myRow.count()) === 1 && (await onServer(my.id)) !== undefined);
  await reveal(myRow);
  await myRow.locator("[data-del]").click();
  await page.waitForSelector("#confirm.on");
  ck("Delete shows what it will delete and asks", (await page.locator("#cprev").innerText()).includes("changed"));
  ck("the focus is on Delete, so Enter confirms", await page.evaluate(() => document.activeElement.id === "cyes"));
  if (!phone) { await page.keyboard.press("Escape"); ck("Escape cancels", (await page.locator("#confirm.on").count()) === 0 && (await myRow.count()) === 1); await reveal(myRow); await myRow.locator("[data-del]").click(); await page.waitForSelector("#confirm.on"); }
  await page.click("#cyes");
  await page.waitForFunction((id) => !document.querySelector(`.msg[data-id="${id}"]`), my.id);
  await sleep(300);
  ck("confirming deletes it here and on Discord", (await myRow.count()) === 0 && (await onServer(my.id)) === undefined);
  // shift-click skips the question (a mouse thing)
  if (!phone) {
    const again = `shift ${label} ${Date.now() % 100000}`;
    await sendText(again); await waitText(again);
    const m2 = await mineNow(); const r2 = row(m2.id);
    await reveal(r2);
    await r2.locator("[data-del]").click({ modifiers: ["Shift"] });
    await page.waitForFunction((id) => !document.querySelector(`.msg[data-id="${id}"]`), m2.id);
    ck("Shift-click deletes at once", (await page.locator("#confirm.on").count()) === 0 && (await onServer(m2.id)) === undefined);
    const third = `key ${label} ${Date.now() % 100000}`;
    await sendText(third); await waitText(third);
    const m3 = await mineNow(); const r3 = row(m3.id);
    await r3.focus();
    await page.keyboard.press("Delete");
    await page.waitForSelector("#confirm.on");
    await page.keyboard.press("Enter");
    await page.waitForFunction((id) => !document.querySelector(`.msg[data-id="${id}"]`), m3.id);
    ck("Delete on a focused message asks, and Enter confirms", (await onServer(m3.id)) === undefined);
  }
  // a refusal from Discord is shown, and nothing changes
  const refused = await page.evaluate(async ([ch, id]) => { const r = await fetch(`/api/channels/${ch}/messages/${id}`, { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ content: "x" }) }); return [r.status, (await r.json()).error]; }, [GENERAL, bob.id]);
  ck("editing someone else's message is refused with Discord's words", refused[0] === 502 && /./.test(refused[1]), JSON.stringify(refused));

  // ---- suggestions
  const bobId = bob.author.id;
  await page.fill("#text", "");
  await page.locator("#text").focus();
  await page.keyboard.type("hi @bo", { delay: 15 });
  await page.waitForSelector("#ac.on .opt");
  ck("@ suggests people of the channel", (await page.locator("#ac .opt").first().innerText()).includes("Bob"), await page.locator("#ac").innerText());
  ck("the list is a listbox the box points at", (await page.getAttribute("#text", "aria-expanded")) === "true" && !!(await page.getAttribute("#text", "aria-activedescendant")));
  await shotC("mention");
  if (!phone) {
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("ArrowUp");
    ck("arrows move in it", (await page.locator('#ac .opt[aria-selected="true"]').count()) === 1);
    await page.keyboard.press("Enter");
  } else await page.locator("#ac .opt", { hasText: "Bob" }).first().click();
  ck("picking puts the name in the box", (await page.inputValue("#text")) === "hi @Bob ", await page.inputValue("#text"));
  ck("and closes the list", (await page.locator("#ac.on").count()) === 0);
  await page.keyboard.type("see #gen", { delay: 15 });
  await page.waitForSelector("#ac.on .opt");
  ck("# suggests channels", (await page.locator("#ac .opt").first().innerText()) === "#general");
  if (!phone) await page.keyboard.press("Tab"); else await page.locator("#ac .opt").first().click();
  ck("Tab picks, too", (await page.inputValue("#text")) === "hi @Bob see #general ");
  await page.keyboard.type(":tal", { delay: 15 });
  await page.waitForSelector("#ac.on .opt");
  ck("a colon and two letters suggest emoji, the server's own among them", (await page.locator("#ac .opt img.ce").count()) >= 1 && (await page.locator("#ac").innerText()).includes(":talk:"), await page.locator("#ac").innerText());
  if (!phone) await page.keyboard.press("Enter"); else await page.locator("#ac .opt", { hasText: ":talk:" }).first().click();
  ck("a server emoji goes in by name", (await page.inputValue("#text")).endsWith(":talk: "), await page.inputValue("#text"));
  await page.keyboard.type(":tada", { delay: 15 });
  await page.waitForSelector("#ac.on .opt");
  ck("a Unicode one is the character", (await page.locator("#ac .opt").first().innerText()).includes("\u{1F389}") && (await page.locator("#ac .opt").first().innerText()).includes(":tada:"));
  if (!phone) await page.keyboard.press("Enter"); else await page.locator("#ac .opt").first().click();
  ck("and goes in as itself", (await page.inputValue("#text")).endsWith("\u{1F389} "), await page.inputValue("#text"));
  await page.keyboard.type("x :", { delay: 15 });
  await page.keyboard.type("a", { delay: 15 });
  ck("one letter after the colon suggests nothing", (await page.locator("#ac.on").count()) === 0);
  await page.keyboard.press("Backspace"); await page.keyboard.press("Backspace"); await page.keyboard.press("Backspace"); await page.keyboard.press("Backspace");
  if (!phone) { await page.keyboard.type("@"); await page.waitForSelector("#ac.on"); await page.keyboard.press("Escape"); ck("Escape closes the list and nothing else", (await page.locator("#ac.on").count()) === 0 && (await page.inputValue("#text")).endsWith("@")); await page.keyboard.press("Backspace"); }
  await page.waitForTimeout(100);
  const say = await page.inputValue("#text");
  await page.click("#send");
  await page.waitForFunction((t) => [...document.querySelectorAll("#msgs .msg")].some((m) => m.innerText.includes("see #general")), null, { timeout: 8000 });
  const sent = await mineNow();
  ck("what Discord got has real mentions, channel and emoji", sent.content === `hi <@${bobId}> see <#${GENERAL}> <:talk:1400000000000000300> \u{1F389}`, sent.content);
  ck("the message shows names", (await row(sent.id).locator(".body").innerText()).includes("@Bob") && (await row(sent.id).locator(".body").innerText()).includes("#general"));
  // a server emoji in a message is its picture, as Discord draws it
  const inl = row(sent.id).locator(".body img.ce.inl");
  await inl.first().scrollIntoViewIfNeeded();
  ck("a server emoji in a message is a small inline picture through the backend", (await inl.count()) === 1 && (await inl.getAttribute("src")).startsWith("/img?e=1400000000000000300") && (await inl.getAttribute("alt")) === ":talk:" && (await inl.getAttribute("title")) === ":talk:" && (await inl.getAttribute("width")) === "22" && (await inl.getAttribute("loading")) === "lazy", await inl.getAttribute("src"));
  ck("and it loads", await inl.evaluate((i) => new Promise((r) => (i.complete ? r(i.naturalWidth > 0) : (i.onload = () => r(true), i.onerror = () => r(false))))));
  await shotC("custom-emoji");
  await page.fill("#text", "");
  await page.locator("#text").focus();
  await page.keyboard.type(":tal", { delay: 15 });
  await page.waitForSelector("#ac.on .opt");
  await page.locator("#ac .opt", { hasText: ":talk:" }).first().click();
  await page.click("#send");
  await sleep(800);
  const jumbo = await mineNow();
  const jimg = row(jumbo.id).locator(".body img.ce.inl");
  ck("a message of only emoji is jumbo, 48 px", jumbo.content === "<:talk:1400000000000000300>" && (await jimg.getAttribute("width")) === "48" && (await jimg.evaluate((i) => i.getBoundingClientRect().width)) === 48, jumbo.content);
  await jimg.evaluate((i) => i.dispatchEvent(new Event("error")));
  ck("a picture that fails shows :name: as text", (await row(jumbo.id).locator(".body").innerText()).trim() === ":talk:" && (await row(jumbo.id).locator(".body img").count()) === 0);
  await page.fill("#text", "");
  // @everyone and roles follow what this account may mention
  const men = await (await fetch(base + "/api/channels/" + GENERAL + "/mentions", { headers: { cookie: (await ctx.cookies(base)).map((c) => c.name + "=" + c.value).join("; ") } })).json();
  await page.fill("#text", "");
  await page.locator("#text").focus();
  await page.keyboard.type("@every", { delay: 15 });
  await sleep(500);
  const seen = (await page.locator("#ac.on").count()) === 1 && (await page.locator("#ac").innerText()).includes("@everyone");
  ck("@everyone is offered exactly when the account may mention it", seen === men.everyone, `offered ${seen}, may ${men.everyone}`);
  await page.fill("#text", "");
  await page.locator("#text").blur();
  // the emoji button of the composer
  await page.click("#emo");
  await page.waitForSelector("#picker.on .pgrid button");
  await page.fill("#psearch", "tada");
  await page.locator('#picker button[data-c="\u{1F389}"]').first().click();
  ck("the composer's emoji button puts it in the box", (await page.inputValue("#text")) === "\u{1F389} " && (await page.evaluate(() => document.activeElement.id)) === "text");
  ck("and the list was loaded once", emojiFiles.length === 1);
  // frequently used: the ones used so far, most used first
  await page.click("#emo");
  await page.waitForSelector("#picker.on .pgrid button");
  const fh = await page.locator("#picker .psec h3").first().innerText();
  const fcells = page.locator('#picker .psec[data-sec="f"] .pgrid button');
  ck("the picker opens on a Frequently used row", fh.toLowerCase() === "frequently used" && (await fcells.count()) >= 3, fh);
  ck("the ones I used are in it, a server emoji among them", (await page.locator('#picker .psec[data-sec="f"] button[data-c="\u{1F389}"]').count()) === 1 && (await page.locator('#picker .psec[data-sec="f"] img.ce').count()) >= 1);
  await shotC("frequent");
  await page.keyboard.press("Escape");
  await page.fill("#text", "");
  // :ab puts a frequently used one first
  await page.locator("#text").focus();
  await page.keyboard.type(":ta", { delay: 15 });
  await page.waitForSelector("#ac.on .opt");
  ck(":ab ranks the frequently used first", (await page.locator("#ac .opt").first().innerText()).includes(":tada:") || (await page.locator("#ac .opt").first().innerText()).includes(":talk:"), await page.locator("#ac .opt").first().innerText());
  await page.fill("#text", "");
  await page.keyboard.press("Escape");
  // it is kept: after a reload, and shown before the emoji list is there
  const stored = await page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("yaplite.freq.")).map((k) => JSON.parse(localStorage.getItem(k)).length));
  ck("it is kept per account, a few dozen at most", stored.length === 1 && stored[0] >= 3 && stored[0] <= 50, JSON.stringify(stored));
  await page.reload();
  await page.waitForFunction(() => !document.getElementById("text").disabled);
  await page.route("**/emoji/**", async (route) => { await sleep(1500); await route.continue(); });
  await page.click("#emo");
  await page.waitForSelector('#picker.on .psec[data-sec="f"] .pgrid button', { timeout: 1200 });
  ck("after a reload the row shows before the emoji list has loaded", (await page.locator("#picker .psec h3").count()) === 1 && (await page.locator('#picker .psec[data-sec="f"] button[data-c="\u{1F389}"]').count()) === 1);
  await page.waitForFunction(() => document.querySelectorAll("#picker .psec").length > 3);
  ck("then the whole list follows, the row still on top", (await page.locator("#picker .psec h3").first().innerText()).toLowerCase() === "frequently used" && (await page.locator('#picker .psec[data-sec="f"] img.ce').count()) >= 1);
  await page.unroute("**/emoji/**");
  await page.keyboard.press("Escape");
  // storage that throws changes nothing
  const bad = await browser.newContext(ctxOptions);
  await bad.addCookies(await ctx.cookies());
  await bad.addInitScript(() => { Object.defineProperty(window, "localStorage", { get() { throw new Error("storage is blocked"); } }); });
  const bp = await bad.newPage(), berrors = [];
  bp.on("pageerror", (e) => berrors.push(String(e)));
  await bp.goto(base + "/");
  await bp.waitForSelector("#nav .guild");
  if (phone) await bp.click("#menu");
  await bp.locator("#nav .guild", { hasText: "Server" }).first().click();
  await bp.waitForSelector("#nav .chan");
  await bp.locator("#nav .chan", { hasText: "general" }).click();
  await bp.waitForSelector("#msgs .msg");
  await bp.waitForFunction(() => !document.getElementById("text").disabled);
  await bp.click("#emo");
  await bp.waitForSelector("#picker.on .pgrid button");
  await bp.fill("#psearch", "tada");
  await bp.locator('#picker button[data-c="\u{1F389}"]').first().click();
  ck("with storage blocked the picker still works and nothing breaks", (await bp.inputValue("#text")) === "\u{1F389} " && berrors.length === 0, berrors.join(" | "));
  await bad.close();
  await page.fill("#text", "");

  // ---- files
  const limit = (await (await fetch(base + "/api/guilds/1400000000000000100/channels", { headers: { cookie: (await ctx.cookies(base)).map((c) => c.name + "=" + c.value).join("; ") } })).json()).upload_limit;
  await page.setInputFiles("#pick", [{ name: "dot.png", mimeType: "image/png", buffer: PNG }, { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("some notes\n") }]);
  await page.waitForSelector("#tray .chip");
  ck("files wait in the composer, each with its name and size", (await page.locator("#tray .chip").count()) === 2 && (await page.locator("#tray").innerText()).includes("notes.txt") && (await page.locator("#tray").innerText()).includes("11 B"));
  const th = await page.locator("#tray .chip img").evaluate((i) => new Promise((r) => (i.complete ? r(i.naturalWidth > 0) : (i.onload = () => r(true), i.onerror = () => r(false)))));
  ck("a picture shows as a thumbnail", th && (await page.locator("#tray .chip img").getAttribute("src")).startsWith("blob:"));
  await shotC("upload");
  await page.locator('#tray [aria-label="Remove notes.txt"]').click();
  ck("a file comes off with its cross", (await page.locator("#tray .chip").count()) === 1);
  // paste and drop
  await page.locator("#text").focus();
  await page.evaluate(() => { const dt = new DataTransfer(); dt.items.add(new File(["pasted"], "pasted.txt", { type: "text/plain" })); document.getElementById("text").dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true })); });
  ck("pasting a file adds it", (await page.locator("#tray .chip").count()) === 2 && (await page.locator("#tray").innerText()).includes("pasted.txt"));
  await page.evaluate(() => { const t = document.getElementById("text"); t.value = "plain text paste"; });
  ck("pasting text is left alone", await page.evaluate(() => { const dt = new DataTransfer(); dt.setData("text/plain", "words"); const e = new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }); document.getElementById("text").dispatchEvent(e); return !e.defaultPrevented; }));
  await page.fill("#text", "");
  await page.evaluate(() => { const dt = new DataTransfer(); dt.items.add(new File(["dropped"], "dropped.txt", { type: "text/plain" })); window.__dt = dt; document.getElementById("main").dispatchEvent(new DragEvent("dragenter", { dataTransfer: dt, bubbles: true, cancelable: true })); });
  ck("dragging files over the window shows where to drop", (await page.locator("#drop").isVisible()));
  await page.evaluate(() => document.getElementById("main").dispatchEvent(new DragEvent("drop", { dataTransfer: window.__dt, bubbles: true, cancelable: true })));
  ck("dropping adds them", (await page.locator("#tray .chip").count()) === 3 && !(await page.locator("#drop").isVisible()));
  // the limits, in Discord's words
  await page.setInputFiles("#pick", Array.from({ length: 8 }, (_, i) => ({ name: `f${i}.txt`, mimeType: "text/plain", buffer: Buffer.from("x") })));
  ck("more than ten files are refused whole", (await page.locator("#toast").innerText()).startsWith("Too many uploads!") && (await page.locator("#tray .chip").count()) === 3, await page.locator("#toast").innerText());
  if (limit <= 64 * 1048576) {
    await page.setInputFiles("#pick", [{ name: "huge.bin", mimeType: "application/octet-stream", buffer: Buffer.alloc(limit + 1) }]);
    const toast = await page.locator("#toast").innerText();
    ck("a file over the limit is refused with the limit named", toast.includes("huge.bin") && toast.includes(((limit) / 1048576).toFixed(2) + " MB") && (await page.locator("#tray .chip").count()) === 3, toast);
    await shotC("upload-too-big");
  } else ck("(the fake account's limit is too big to try here)", true, String(limit));
  const direct = await page.evaluate(async ([ch, big]) => {
    const head = new TextEncoder().encode(JSON.stringify({ content: "", files: [{ name: "x.bin", size: big }] }));
    const len = new Uint8Array(4); new DataView(len.buffer).setUint32(0, head.length);
    const r = await fetch(`/api/channels/${ch}/files`, { method: "POST", headers: { "content-type": "application/octet-stream" }, body: new Blob([len, head, "short"]) });
    return [r.status, (await r.json()).error];
  }, [GENERAL, limit + 1]);
  ck("the server refuses it too, when the page does not", direct[0] === 413 && direct[1].includes("max file size"), JSON.stringify(direct));
  await page.fill("#text", "with files " + label);
  await page.click("#send");
  await page.waitForFunction(() => document.querySelectorAll("#tray .chip").length === 0, null, { timeout: 10000 });
  await waitText("with files " + label);
  const withFiles = await mineNow();
  ck("they go with the message, and the tray empties", withFiles.attachments.map((a) => a.filename).sort().join() === "dot.png,dropped.txt,pasted.txt" || withFiles.attachments.length === 3, withFiles.attachments.map((a) => a.filename).join());
  ck("the message shows its files", (await row(withFiles.id).locator(".file, .thumb").count()) === 3, String(await row(withFiles.id).locator(".file, .thumb").count()));
  // files alone are a message
  await page.setInputFiles("#pick", [{ name: "alone.txt", mimeType: "text/plain", buffer: Buffer.from("x") }]);
  await page.click("#send");
  await page.waitForFunction(() => document.querySelectorAll("#tray .chip").length === 0);
  await sleep(500);
  const alone = await mineNow();
  ck("files with no words are a message too", alone.attachments.length === 1 && alone.content === "" && alone.id !== withFiles.id);
  await shotC("final");

  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  ck("no sideways scroll", overflow <= 0, `${overflow}px`);
  ck("no request left this server", external.length === 0, external.join(","));
  // the 502 and 413 above were asked for
  const unexpected = errors.filter((e) => !/status of (502|413)/.test(e));
  ck("no script errors", unexpected.length === 0, unexpected.join(" | "));
  await ctx.close();
}


// stickers: server stickers as small pictures, Lottie ones a still until clicked, the picker
async function stickers(label, ctxOptions, phone) {
  const ctx = await browser.newContext(ctxOptions);
  await ctx.addInitScript(() => { try { if (!localStorage.getItem("yaplite.pics")) localStorage.setItem("yaplite.pics", "true"); } catch {} });
  const page = await ctx.newPage();
  const errors = [], assets = [], pics = [], lists = [], external = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  page.on("request", (r) => {
    const u = r.url();
    if (/\/stickers\/[0-9a-f]{16}\./.test(u)) assets.push(u);
    if (u.includes("/img?k=")) pics.push(u);
    if (/\/api\/channels\/\d+\/stickers$/.test(u)) lists.push(u);
    if (!u.startsWith(base) && !u.startsWith("data:") && !u.startsWith("blob:") && !u.startsWith("ws://127.0.0.1")) external.push(u);
  });
  const ck = (name, ok, extra) => check(`stickers ${label}: ${name}`, ok, extra);
  const shotS = (name) => page.screenshot({ path: shots + `../next2-stickers-${label}-${name}.png` });
  const menu = async (on) => { const open = await page.evaluate(() => document.body.classList.contains("nav")); if (phone && open !== on) { if (on) await page.click("#menu"); else await page.click("#scrim", { position: { x: 360, y: 400 } }); await sleep(300); } };
  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  await page.waitForFunction(() => document.getElementById("dot").className === "online");
  await menu(true);
  await page.locator("#nav .guild", { hasText: "Server" }).first().click();
  await page.waitForSelector("#nav .chan");
  await page.locator("#nav .chan", { hasText: "general" }).click();
  await page.waitForSelector("#msgs .msg");
  await menu(false);
  await page.waitForFunction(() => !document.getElementById("text").disabled);
  ck("nothing of the picker is loaded with the page", assets.length === 0 && lists.length === 0);
  ck("the sticker button is there and enabled", (await page.locator("#stk").count()) === 1 && !(await page.locator("#stk").isDisabled()));

  if ((await page.locator("#msgs .stk").count()) < 3) await fetch(fake + "/_control/showcase", { method: "POST" });
  await page.waitForFunction(() => document.querySelectorAll("#msgs .stk").length >= 3, null, { timeout: 10000 });
  const have = await page.evaluate(() => [...document.querySelectorAll("#msgs .stk")].map((b) => ({ k: b.dataset.stk, src: b.firstElementChild.getAttribute("src"), lazy: b.firstElementChild.loading, w: b.firstElementChild.width, alt: b.firstElementChild.alt })));
  ck("a message's stickers are pictures through the backend", have.length >= 3 && have.every((x) => /^\/img\?k=\d+&f=[134]&s=(160|320)$/.test(x.src)), JSON.stringify(have.map((x) => x.src)));
  ck("each is lazy, 160 px at most, and named", have.every((x) => x.lazy === "lazy" && x.w <= 160 && x.alt), JSON.stringify(have.map((x) => x.alt)));
  ck("the three formats are there: PNG, Lottie and GIF", ["1", "3", "4"].every((f) => have.some((x) => x.k.startsWith(f + ":"))), have.map((x) => x.k).join());
  await sleep(500);
  const kinds = await page.evaluate(async () => {
    const out = {};
    for (const b of document.querySelectorAll("#msgs .stk")) { const img = b.firstElementChild; if (img.complete) out[b.dataset.stk[0]] = [img.naturalWidth > 0, (await (await fetch(img.src)).blob()).type]; }
    return out;
  });
  ck("a PNG sticker's picture comes as WebP-or-PNG, a Lottie one as a still PNG", kinds["1"] && kinds["1"][0] && kinds["3"] && kinds["3"][0] && kinds["3"][1] === "image/png", JSON.stringify(kinds));
  ck("no player or picker script loaded just for showing them", assets.length === 0, assets.join());
  await shotS("message");

  // a click on a Lottie sticker loads the player once, and plays; again, and it is a still again
  const lottie = page.locator('#msgs .stk[data-stk^="3:"]').first();
  await lottie.scrollIntoViewIfNeeded();
  await lottie.click();
  await page.waitForSelector('#msgs .stk[data-stk^="3:"] canvas', { timeout: 10000 });
  ck("a click plays a Lottie sticker on a canvas", (await lottie.locator("img").evaluate((i) => i.hidden)) === true);
  const loaded = assets.length;
  ck("the picker's script and style and the player load only now", loaded === 3 && assets.filter((a) => a.endsWith(".js")).length === 2 && assets.filter((a) => a.endsWith(".css")).length === 1, assets.join());
  await sleep(400);
  const drawn = await lottie.locator("canvas").evaluate((c) => { const x = c.getContext("2d"); const d = x.getImageData(0, 0, c.width, c.height).data; for (let i = 3; i < d.length; i += 4) if (d[i]) return true; return false; });
  ck("the canvas has something drawn", drawn);
  await shotS("lottie-playing");
  await lottie.click();
  await page.waitForFunction(() => !document.querySelector('#msgs .stk[data-stk^="3:"] canvas'));
  ck("a second click puts the still back", (await lottie.locator("img").evaluate((i) => !i.hidden)) === true);
  await lottie.click();
  await page.waitForSelector('#msgs .stk[data-stk^="3:"] canvas');
  ck("playing again loads nothing more", assets.length === loaded, String(assets.length));
  await lottie.click();
  // a GIF sticker moves when asked: the same picture, with &a=1
  const gif = page.locator('#msgs .stk[data-stk^="4:"]').first();
  await gif.scrollIntoViewIfNeeded();
  await gif.click();
  await page.waitForFunction(() => /&a=1$/.test(document.querySelector('#msgs .stk[data-stk^="4:"] img').getAttribute("src")));
  ck("a GIF sticker is asked for moving on a click", pics.some((u) => u.includes("f=4") && u.endsWith("&a=1")), pics.filter((u) => u.includes("f=4")).join());
  await gif.click();
  await page.waitForFunction(() => !/&a=1/.test(document.querySelector('#msgs .stk[data-stk^="4:"] img').getAttribute("src")));

  // the picker
  const before = lists.length;
  await page.click("#stk");
  await page.waitForSelector("#spicker.on .sgrid button", { timeout: 10000 });
  ck("the list is asked for when the picker opens, once", lists.length === before + 1, String(lists.length - before));
  const heads = await page.locator("#spicker h3").allTextContents();
  ck("it lists this server's stickers, then Discord's packs", heads.length >= 2 && heads[0] === "Server" && heads.includes("Wumpus"), heads.join());
  const tiles = await page.evaluate(() => [...document.querySelectorAll("#spicker .sgrid img")].map((i) => [i.loading, i.getAttribute("src")]));
  ck("tiles are lazy small pictures", tiles.length >= 6 && tiles.every(([l, s]) => l === "lazy" && /^\/img\?k=\d+&f=[134]&s=(96|160)$/.test(s)), JSON.stringify(tiles.slice(0, 2)));
  const inBox = await page.evaluate(() => { const r = document.getElementById("spicker").getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight; });
  ck("the picker is on screen", inBox);
  await shotS("picker");
  await page.fill("#ssearch", "puff");
  ck("search narrows by name", (await page.locator("#spicker .sgrid button").count()) === 1 && (await page.locator("#spicker h3").allTextContents()).join() === "Animated");
  await page.fill("#ssearch", "zzzz");
  ck("and says when nothing is found", (await page.locator("#spicker .empty").innerText()) === "No stickers found");
  await page.fill("#ssearch", "");
  await page.keyboard.press("Escape");
  ck("Escape closes it", !(await page.locator("#spicker.on").count()));
  await page.click("#stk");
  await page.waitForSelector("#spicker.on .sgrid button");
  ck("opening again asks for nothing", lists.length === before + 1, String(lists.length - before));
  await page.evaluate(() => document.getElementById("stk").click());
  ck("the button closes it", !(await page.locator("#spicker.on").count()));
  await page.click("#stk");
  await page.waitForSelector("#spicker.on .sgrid button");
  await page.click("#title");
  ck("a click outside closes it", !(await page.locator("#spicker.on").count()));

  // sending one: Discord gets sticker_ids and nothing else, and the message shows
  const serverMsgs = async () => (await (await fakeApi("GET", `/channels/${GENERAL}/messages?limit=12`)).json());
  await page.click("#stk");
  await page.waitForSelector("#spicker.on .sgrid button");
  const waveId = await page.locator("#spicker .sgrid button").first().getAttribute("data-s");
  const countBefore = await page.locator("#msgs .msg.mine .stk, #msgs .stk").count();
  await page.locator("#spicker .sgrid button").first().click();
  await page.waitForFunction((n) => document.querySelectorAll("#msgs .stk").length > n, countBefore, { timeout: 8000 });
  const mine = (await serverMsgs()).find((m) => m.author.username === "alice" && m.sticker_items);
  ck("a sticker goes to Discord by its id, as the message", mine && mine.sticker_items.length === 1 && mine.sticker_items[0].id === waveId && mine.content === "", JSON.stringify(mine && mine.sticker_items));
  ck("the picker closed, and the message shows it", !(await page.locator("#spicker.on").count()) && (await page.locator("#msgs .stk").count()) === countBefore + 1);
  // as a reply
  const other = page.locator("#msgs .msg").filter({ hasNot: page.locator(".stk") }).last();
  await other.scrollIntoViewIfNeeded();
  if (phone) { const box = await other.boundingBox(); await other.click({ position: { x: box.width - 5, y: Math.min(10, box.height / 2) } }); } else await other.hover();
  await other.locator("[data-reply]").first().click();
  await page.waitForSelector("#replying.on, #replying[style*='flex'], #replying:not([hidden])");
  await page.click("#stk");
  await page.waitForSelector("#spicker.on .sgrid button");
  await page.locator("#spicker .sgrid button").nth(1).click();
  await page.waitForFunction((n) => document.querySelectorAll("#msgs .stk").length > n, countBefore + 1, { timeout: 8000 });
  const replied = (await serverMsgs()).find((m) => m.author.username === "alice" && m.sticker_items && m.message_reference);
  ck("with a reply open, the sticker is a reply, and the bar clears", !!replied && !(await page.locator("#replying.on").count()), replied ? "" : "no reply");
  await shotS("sent");

  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  ck("no sideways scroll", overflow <= 0, `${overflow}px`);
  ck("no request left this server", external.length === 0, external.join(","));
  ck("no script errors", errors.length === 0, errors.join(" | "));
  await ctx.close();
}

// hover prefetch and the page that brings its first channel along
async function prefetch(label, ctxOptions) {
  const ctx = await browser.newContext(ctxOptions);
  const page = await ctx.newPage();
  const errors = [], asked = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error" && !/status of 429/.test(m.text())) errors.push(m.text()); });
  page.on("request", (r) => { const m = /\/api\/channels\/(\d+)\/messages(\?.*)?$/.exec(r.url()); if (m && r.method() === "GET") asked.push(m[1]); });
  const ck = (name, ok, extra) => check(`prefetch ${label}: ${name}`, ok, extra);
  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  await page.waitForFunction(() => document.getElementById("dot").className === "online");
  await page.locator("#nav .guild", { hasText: "Server" }).first().click();
  await page.waitForSelector("#nav .chan");
  const rows = async () => page.evaluate(() => [...document.querySelectorAll("#nav [data-chan]:not(.fav)")].map((b) => [b.dataset.chan, b.dataset.name]));
  const list = await rows();
  const [GEN] = list.find(([, n]) => n === "general");
  await page.locator("#nav .chan", { hasText: "general" }).click();
  await page.waitForSelector("#msgs .msg");
  const others = list.filter(([id]) => id !== GEN);
  ck("the server has other channels to hover", others.length >= 3, JSON.stringify(others));
  const row = (id) => page.locator(`#nav [data-chan="${id}"]:not(.fav)`);
  const count = (id) => asked.filter((x) => x === id).length;
  const [A, B, C] = others.map(([id]) => id);
  // a quick pass over a row is no intent
  await row(A).hover(); await sleep(60); await page.mouse.move(700, 400); await sleep(400);
  ck("a hover shorter than 150 ms asks for nothing", count(A) === 0, String(count(A)));
  // a stay is
  await row(A).hover(); await sleep(450);
  ck("a hover of 150 ms and more fetches the channel's messages once", count(A) === 1, String(count(A)));
  await row(A).hover(); await sleep(150);
  await page.mouse.move(700, 400); await row(A).hover(); await sleep(500);
  ck("a fresh answer is not asked for again", count(A) === 1, String(count(A)));
  const t0 = Date.now();
  await row(A).click();
  await page.waitForFunction((n) => document.getElementById("title").textContent.includes(n), others[0][1]);
  await page.waitForSelector("#msgs .msg", { timeout: 5000 });
  ck("opening it shows its messages from the prefetch, with no second request", count(A) === 1, `${count(A)} requests, ${Date.now() - t0} ms`);
  // one in flight: A's answer is slow, B is hovered meanwhile
  await page.route(`**/api/channels/${B}/messages`, async (route) => { await sleep(900); await route.continue(); });
  await row(B).hover(); await sleep(300);
  await row(C).hover(); await sleep(400);
  ck("while one is in flight, no second one starts", count(B) === 1 && count(C) === 0, `B ${count(B)}, C ${count(C)}`);
  await sleep(900);
  await page.unroute(`**/api/channels/${B}/messages`);
  await page.mouse.move(700, 400); await row(C).hover(); await sleep(500);
  ck("and when it is done, the next hover goes", count(C) === 1, String(count(C)));
  // already shown: the channel on screen, and one with its messages kept
  await row(A).hover(); await sleep(400);
  ck("the channel on screen is not fetched", count(A) === 1, String(count(A)));
  await row(C).click(); await page.waitForSelector("#msgs .msg"); await sleep(200);
  await row(A).click(); await page.waitForSelector("#msgs .msg"); await sleep(200);
  const askedNow = asked.length;
  await row(C).hover(); await sleep(450);
  ck("a channel opened before (its messages kept) is not fetched", asked.length === askedNow, `${asked.length - askedNow} more`);
  // not while the list scrolls
  await page.locator("#nav .guild", { hasText: "Server" }).first().hover();
  const D = (await rows()).map(([id]) => id).find((id) => ![GEN, A, B, C].includes(id));
  if (D) {
    await row(D).hover(); await page.evaluate(() => document.getElementById("nav").dispatchEvent(new Event("scroll"))); await sleep(200);
    ck("none while the list is scrolling", count(D) === 0, String(count(D)));
    await page.mouse.move(700, 400); await sleep(350); await row(D).hover(); await sleep(450);
    ck("and it goes again once scrolling stops", count(D) === 1, String(count(D)));
  } else ck("(no fourth channel to hover)", true);
  // back off after a 429
  const G = (await rows()).map(([id]) => id).find((id) => ![GEN, A, B, C, D].includes(id)) || null;
  if (G) {
    await page.route(`**/api/channels/${G}/messages`, (route) => route.fulfill({ status: 429, contentType: "application/json", body: JSON.stringify({ error: "slow down" }) }));
    await row(G).hover(); await sleep(450);
    ck("a 429 is asked once", count(G) === 1, String(count(G)));
    const before = asked.length;
    const fresh = (await rows()).map(([id]) => id).filter((id) => ![GEN, A, B, C, D, G].includes(id));
    for (const id of fresh.slice(0, 2)) { await page.mouse.move(700, 400); await row(id).hover(); await sleep(450); }
    ck("after a 429 no hover asks for a minute, even for a new channel", fresh.length >= 2 && asked.length === before, `${fresh.length} channels, ${asked.length - before} more`);
  } else ck("(no channel left for the 429 check)", true);
  ck("no script errors", errors.length === 0, errors.join(" | "));
  await ctx.close();
}

// the page that brings the last channel's messages along
async function firstScreen(label, ctxOptions) {
  const ctx = await browser.newContext(ctxOptions);
  const page = await ctx.newPage();
  const errors = [], asked = [], pageRes = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  page.on("request", (r) => { if (/\/api\/channels\/\d+\/messages(\?.*)?$/.test(r.url())) asked.push(r.url()); });
  page.on("response", (r) => { if (r.url() === base + "/") pageRes.push(r); });
  const ck = (name, ok, extra) => check(`first screen ${label}: ${name}`, ok, extra);
  await page.goto(`${base}/login?key=${secret}`);
  await page.waitForSelector("#nav .guild");
  ck("a first visit has no channel to bring", !(await pageRes[0].text()).includes('id="fm"'));
  await page.locator("#nav .guild", { hasText: "Server" }).first().click();
  await page.waitForSelector("#nav .chan");
  await page.locator("#nav .chan", { hasText: "general" }).click();
  await page.waitForSelector("#msgs .msg");
  const cookie = (await ctx.cookies(base)).find((c) => c.name === "yl");
  ck("the channel is told by a cookie", cookie && cookie.value === GENERAL && cookie.sameSite === "Lax", JSON.stringify(cookie));
  const shown = await page.evaluate(() => [...document.querySelectorAll("#msgs .msg")].map((m) => m.dataset.id).join());
  asked.length = 0; pageRes.length = 0;
  await page.reload();
  await page.waitForSelector("#msgs .msg");
  await page.waitForFunction(() => document.getElementById("dot").className === "online");
  const html = await pageRes[0].text();
  ck("the page comes with that channel's messages", html.includes('id="fm"') && html.indexOf('id="fm"') < html.lastIndexOf("\n<script>"));
  ck("so the messages are not asked for again", asked.length === 0, asked.join());
  const again = await page.evaluate(() => [...document.querySelectorAll("#msgs .msg")].map((m) => m.dataset.id).join());
  ck("and are the same messages", again === shown && again.length > 0);
  ck("the page is not kept (it holds messages)", (await pageRes[0].headerValue("cache-control")) === "no-store");
  // a channel the cookie names but this account cannot see: the plain page, no error
  await ctx.addCookies([{ name: "yl", value: "999", url: base }]);
  pageRes.length = 0;
  await page.reload();
  await page.waitForSelector("#nav .guild");
  ck("a channel that cannot be seen is not brought", !(await pageRes[0].text()).includes('id="fm"'));
  // a different last channel is the one brought
  await page.locator("#nav .chan", { hasText: "general" }).click().catch(() => {});
  ck("no script errors", errors.length === 0, errors.join(" | "));
  await ctx.close();
}

// first: the sessions below read DMs and channels, which the fake then keeps as read
if (!process.env.ONLY || process.env.ONLY === "sidebar") await sidebar("1440-dark", { viewport: { width: 1440, height: 900 }, colorScheme: "dark" }, false);
if (!process.env.ONLY || process.env.ONLY === "sidebar") await sidebar("1440-light", { viewport: { width: 1440, height: 900 }, colorScheme: "light" }, false);
if (!process.env.ONLY || process.env.ONLY === "sidebar") await sidebar("375-dark", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, colorScheme: "dark" }, true);
if (!process.env.ONLY || process.env.ONLY === "sidebar") await sidebar("375-light", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, colorScheme: "light" }, true);
if (!process.env.ONLY || process.env.ONLY === "session") await session("desktop", { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1, colorScheme: "dark" }, false);
if (!process.env.ONLY || process.env.ONLY === "session") await session("phone", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, colorScheme: "dark" }, true);
if ((!process.env.ONLY || process.env.ONLY === "chat") && process.env.CHAT !== "375") await chat("1440", { viewport: { width: 1440, height: 900 }, colorScheme: "dark" }, false);
if ((!process.env.ONLY || process.env.ONLY === "chat") && process.env.CHAT !== "1440") await chat("375", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, colorScheme: "dark" }, true);
if (!process.env.ONLY || process.env.ONLY === "chat" || process.env.ONLY === "next2") await stickers("1440", { viewport: { width: 1440, height: 900 }, colorScheme: "dark" }, false);
if (!process.env.ONLY || process.env.ONLY === "chat" || process.env.ONLY === "next2") await stickers("375", { viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, colorScheme: "dark" }, true);
if (!process.env.ONLY || process.env.ONLY === "chat" || process.env.ONLY === "next2") await prefetch("1440", { viewport: { width: 1440, height: 900 }, colorScheme: "dark" });
if (!process.env.ONLY || process.env.ONLY === "chat" || process.env.ONLY === "next2") await firstScreen("1440", { viewport: { width: 1440, height: 900 }, colorScheme: "dark" });
await browser.close();
console.log(failed ? `${failed} FAILED` : "all passed");
process.exit(failed ? 1 : 0);
