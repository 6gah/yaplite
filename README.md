# yaplite

A small, fast, text-only Discord web client that you host yourself. It holds
one Discord session on your server and serves one page. Your browser never
talks to Discord. It talks only to your yaplite, which sends it compressed JSON
and small WebP pictures.

Think of it as a lighter Discord web: 13 KB to open, then nothing more for the
page on later visits (Discord's own web app moves 7.6 MB just to show its login
page), JSON that is a tenth of its size on the wire, a few MB of the server's
memory, and a channel you have opened before shows again at once.

![yaplite at 1440 px, dark theme, with the New line at the first unread message](docs/desktop.png)

<img src="docs/phone.png" width="260" alt="yaplite on a 375 px phone">

> [!WARNING]
> **Read this before you run it.**
>
> - yaplite **logs in as your own user account** with your account's token.
>   Third-party clients and automated user accounts are **against Discord's
>   Terms of Service**, and Discord can lock, suspend or ban accounts that use
>   them. **You use it at your own risk.** Nobody involved can get an account
>   back for you.
> - **Anyone who has your yaplite address and its login key can read and send
>   messages as you.** Never share your instance, its login link or its
>   secret. One instance is for one person.
> - Your token is a password to your whole account. Keep it in a file only you
>   can read. Never paste it anywhere else.

## Quick start (no technical knowledge needed)

1. Download the file for your computer from the
   [Releases page](https://github.com/6gah/yaplite/releases/latest):
   `yaplite-...-windows-x86_64.zip` for Windows, `yaplite-...-linux-x86_64.tar.gz`
   for Linux. Unpack it anywhere.
2. Double-click `yaplite.exe` (Windows) or run `./yaplite` (Linux). Your browser
   opens a setup page.
3. Open Discord on your phone, go to Settings, Scan QR Code, scan the code on
   the page and confirm. There is nothing to copy or paste.
4. You are in. Everything else is under **Settings** (the button at the bottom
   of the list): theme, pictures, notifications, your status, custom CSS.

Want it on your phone too? Settings, Access, **Use on my phone** shows a QR
code that opens your yaplite from anywhere (it needs the free `cloudflared`
program, and the page tells you how to get it). **Start with my PC** is a
checkbox in the same place.

Windows may warn that the program is from an unknown publisher, because the
download is not code-signed. Check the `SHA256SUMS` file from the release page
if you want to be sure it is the file that was published. On Windows the
login is kept in `%APPDATA%\yaplite`, which only your user account (and
administrators) can read; do not move that folder somewhere shared.

Technical users: config file, Docker and a reverse proxy are below.

## What it does

- Servers, channels and DMs, in Discord's order, with unread dots, mention
  counts and a "New" line at the first unread message.
- History, loaded in pages of 50 as you scroll up. Live messages, edits and
  deletes come over one socket. You can send and reply.
- Reactions: click one to add or take back yours (yours are outlined), or
  pick any emoji from the "+" on a message (a long press on a phone). Edit
  and delete your own messages (hover buttons; Up in an empty box edits your
  last one; delete asks first, Shift skips the question). "(edited)" shows.
- "x is typing..." under the box, and yours goes out about every 8 seconds
  while you type.
- `@` suggests people (and roles and @everyone if you may mention them), `#`
  channels, `:ab` emoji: Unicode ones go in as the character, a server's own
  as `<:name:id>`. Enter or Tab picks.
- Files: the paperclip, paste or drop. They wait in the box with a remove
  button and go with the message, up to what your account may send (20 MB, 50
  MB with Nitro Basic, 500 MB with Nitro, more in boosted servers) and ten at a
  time; this site holds at most 100 MB of them per message.
- Mentions, channels and custom emoji shown as names. Discord's common
  markdown: bold, italics, underline, strikethrough, code, quotes and links.
- Profile cards, role colours, and the member list of the open channel.
- Pictures stay off unless you want them: attachments show as labelled links.
  Click one for a small preview, or turn on "Pictures" for previews
  everywhere. Click a preview for the full size. Every picture goes through
  your server, sized for your screen, as WebP wherever Discord makes it.
- Discord's three themes (Onyx, Dark, Light), following your system unless
  you pick one. Keyboard shortcuts (Ctrl+/ lists them). A phone layout,
  checked at 375 px.

- A Settings panel (the button at the bottom of the list, or Ctrl+/ for the
  shortcuts): theme, pictures, compact, custom CSS; desktop notifications and
  a sound for DMs and mentions while the tab is in the background; your
  Discord status and custom status; "log out other browsers"; "use on my
  phone" (a Cloudflare quick tunnel with a QR code, needs `cloudflared`);
  "start with my PC". It loads only when opened.
- Custom CSS without a rebuild: paste it in Settings, or put a `custom.css` in
  the data folder (or next to the config file). It is linked after the page's
  own style, only when it exists, and is served from this site, so the
  Content Security Policy stays as strict as before (a rule cannot load
  anything from another site).
- First run: with no token set up, starting yaplite opens your browser to a
  setup page that links your account by QR code (Discord's own "scan with
  your phone" login). The login is saved as `token` in the data folder,
  readable by you alone. Set `YAPLITE_NO_BROWSER=1` to not open a browser.

It does not do video, screen sharing, threads, pins, search or forums. It turns off the game detection and Rich Presence that Yapfast's
Discord code has, so it never shows you as playing something.

## Credits and licence

yaplite is built on **[Yapfast](https://github.com/yapfast/yapfast)**, the
native Discord client by **wiredtenshi** and its contributors. yaplite uses
Yapfast's Discord code (the `yapfast-discord` crate) for the login, the client
identity, the gateway and the REST calls. Yapfast is licensed under the
GPL-3.0-or-later, and so is yaplite: see [LICENSE](LICENSE). yaplite is not
part of Yapfast, and not made, endorsed or supported by Discord.

The name keeps "yap" because yaplite is built on Yapfast's code.

The emoji picker's list of names is written at build time from the
[`emojis`](https://crates.io/crates/emojis) crate (MIT or Apache-2.0): GitHub's
shortcodes from [gemoji](https://github.com/github/gemoji) (MIT) and Unicode's
emoji names (Unicode-3.0). Emoji are drawn by your browser; yaplite ships no
emoji pictures or font.

## Self-hosting

For a server that stays on. You need a way to reach it over HTTPS (a
Cloudflare Tunnel or a reverse proxy, below). Windows and Linux builds are on
the Releases page; a Docker image is built from the Dockerfile.

### 1. Build

yaplite depends on Yapfast's Discord code, which cargo fetches from GitHub at
the commit pinned in `Cargo.toml` (`0d9b811fbe253611bfe99ef36031f610205eace2`).

Build in the Nix shell that comes with yaplite (a copy of Yapfast's; it
brings clang and LiveKit's prebuilt libwebrtc, which the Discord crate links):

```
nix develop path:./nix --command cargo build --release
```

Or use the Dockerfile (step 6), which does all of this for you. The result is
one binary, `target/release/yaplite`, about 23 MB. The page is built into it.
Without voice calls (`cargo build --release --no-default-features`) it is
about 19 MB.

### 2. Your token

Put your Discord token in a file that only you can read:

```
install -Dm600 /dev/stdin ~/.config/yaplite/token    # paste it, then Ctrl-D
```

yaplite refuses a token file that others can read. It reads the token once at
start and never writes, logs or prints it, and never sends it to the page.
Instead of a file you can set `YAPLITE_TOKEN` (it is removed from the
environment once read), or use a systemd credential named `discord-token`.

### 3. Config

One optional file. Copy [`yaplite.example.toml`](yaplite.example.toml) to
`~/.config/yaplite/config.toml` and edit it:

```toml
listen = "127.0.0.1:8095"
public_url = "https://text.example.com"
token_file = "~/.config/yaplite/token"
```

| key | env | default | meaning |
|---|---|---|---|
| `listen` | `YAPLITE_LISTEN` (`YAPLITE_PORT` for the port alone) | `127.0.0.1:8095` | address to bind |
| `public_url` | `YAPLITE_PUBLIC_URL` | none | where you open it; allowed as an origin and used by `login-url` |
| `origins` | `YAPLITE_ORIGINS` (comma separated) | none | more origins that may use the socket and post |
| `data_dir` | `YAPLITE_DATA_DIR` | `~/.config/yaplite` | where the secret is kept |
| `secret_file` | `YAPLITE_SECRET_FILE` | `DATA_DIR/secret` | the login secret, made on first run (mode 600) |
| `token_file` | `YAPLITE_TOKEN_FILE` | none | your Discord token (mode 600) |
| `yapfast_login` | `YAPLITE_YAPFAST_LOGIN` | `false` | read the login Yapfast keeps in this machine's keyring instead |
| `log` | `YAPLITE_LOG` | `info` | `error`, `warn`, `info` or `debug` |
| `image_cache_mb` | `YAPLITE_IMAGE_CACHE_MB` | `32` | pictures kept in memory |

Environment variables beat the file. Unknown keys are an error.
`yaplite config` prints the settings in use, but never the token or the secret.

### 4. Log in

```
yaplite login-url
```

This makes the secret on the first run and prints
`https://text.example.com/login?key=...`. Open that address once in each
browser you use: it sets a cookie for 90 days and opens the page. Anything
without the cookie gets an empty 404, so the site looks like nothing is there.
Treat the login address like a password.

### 5. Run it with systemd

[`yaplite.service`](yaplite.service) is a user unit, sandboxed, with the
steps in its header:

```
install -Dm755 target/release/yaplite ~/.local/bin/yaplite
install -Dm644 yaplite.service ~/.config/systemd/user/yaplite.service
systemctl --user daemon-reload && systemctl --user enable --now yaplite
loginctl enable-linger "$USER"      # keep it running while you are logged out
```

### 6. Or run it with Docker

```
docker build -t yaplite .
install -m600 /dev/stdin token && sudo chown 10001 token     # paste the token, Ctrl-D
docker run -d --name yaplite --restart unless-stopped \
  -p 127.0.0.1:8095:8095 -v yaplite-data:/data \
  -v "$PWD/token:/run/secrets/discord-token:ro" \
  -e YAPLITE_TOKEN_FILE=/run/secrets/discord-token \
  -e YAPLITE_PUBLIC_URL=https://text.example.com yaplite
docker exec yaplite yaplite login-url
```

Inside the container it listens on `0.0.0.0:8095`. Only publish the port on
`127.0.0.1` and put HTTPS in front of it. The Dockerfile builds on Debian
bookworm with LiveKit's prebuilt libwebrtc; it is not yet tested in CI, so if
a step fails, the Nix build above is the tested one.

### 7. HTTPS in front

yaplite speaks plain HTTP and expects HTTPS in front of it. It marks the
login cookie `Secure` when the proxy sends `X-Forwarded-Proto: https`, and it
checks the `Origin` of the socket and of every post against `public_url`.

**Cloudflare Tunnel** (no open port on your router):

```
cloudflared tunnel login
cloudflared tunnel create yaplite
cloudflared tunnel route dns yaplite text.example.com
```

`~/.cloudflared/config.yml`:

```yaml
tunnel: yaplite
credentials-file: /home/you/.cloudflared/<tunnel id>.json
ingress:
  - hostname: text.example.com
    service: http://127.0.0.1:8095
  - service: http_status:404
```

Then run `cloudflared tunnel run yaplite` (or install it as a service). A
tunnel passes WebSockets as they are. yaplite pings its socket every 25
seconds, so the tunnel never sees it idle. You can put Cloudflare Access in
front as a second lock.

**Caddy**:

```
text.example.com {
    reverse_proxy 127.0.0.1:8095
}
```

**nginx** (inside your `server { listen 443 ssl; ... }`):

```nginx
location / {
    proxy_pass http://127.0.0.1:8095;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_read_timeout 1h;
}
```

## Security

- The gate: a 256-bit random secret in a file only you can read. Visiting
  `/login?key=SECRET` once trades it for an HttpOnly, SameSite=Lax cookie
  that holds a hash of the secret, never the secret itself. Keys are compared
  in constant time. Every other request without the cookie, with a wrong key,
  a wrong method or an unknown path gets the same empty 404.
- The socket, and every request that changes something, must carry an
  `Origin` of this site (its own host, `public_url` or `origins`).
- Strict Content Security Policy: no outside scripts, styles, pictures or
  connections. The page's inline script and style are allowed by their
  SHA-256 hashes only. Also `no-referrer`, `nosniff` and no framing.
- Pictures are fetched by the server and only from Discord's CDN
  (`cdn.discordapp.com`) and media proxy (`media.discordapp.net`,
  `images-ext-N.discordapp.net`). Other hosts, odd paths and query keys are
  refused before anything is fetched, so it is no open proxy. Sizes come from
  a fixed list (at most 1920 x 1200), at most 2 MB for a preview and 8 MB for
  a full view, and the bytes must really be a PNG, JPEG, GIF or WebP.
- Logs: `RUST_LOG` is ignored on purpose, because the WebSocket and HTTP
  libraries log whole frames at trace level and the gateway's first frame
  holds the token. Request addresses are never logged, because the login
  address holds the key.
- Messages are never written to disk.

## Speed and size

Measured on one PC against Yapfast's fake Discord (`testing/fake_discord.ts`,
with Discord's history answers held back 150 ms) in headless Chromium, the
median of 5 runs. Sizes are the bytes sent, from `curl`. "Before" is the first
version of yaplite (commit dd3477f).

| | before | now |
|---|---|---|
| the page, first visit | 36.1 KB, not compressed | 17.5 KB (brotli), 19.8 KB (gzip); 14.5 KB / 16.4 KB before reactions, edits, typing, suggestions and files |
| the chat script and style, when something first needs them: the emoji picker, suggestions, the delete question, editing, files | | 7.1 KB (brotli), 8.1 KB (gzip), kept for a year |
| the emoji list, when the picker opens or `:ab` is typed first | | 16.4 KB (brotli), 19.5 KB (gzip), kept for a year |
| the page, later visits | 36.1 KB | 0 KB (304 Not Modified) |
| JSON for the first screen (lists, channels, 50 messages) | 24.1 KB | 2.0 KB (brotli), 2.4 KB (gzip) |
| an avatar beside a message, from the real CDN | PNG at 128 px: 3.4 to 27.5 KB | WebP at 64 px: 0.9 to 1.8 KB |
| an icon in the sidebar, from the real CDN | PNG at 64 px: 1.7 to 8.5 KB | WebP at 32 px: 0.4 to 0.7 KB |
| open the app until the messages show | 210 ms | 200 ms |
| open a channel for the first time | 265 ms | 265 ms |
| go back to a channel seen before | 166 ms | 14 ms |
| server memory of its own, idle | 3.4 MB | 3.4 MB |
| server memory of its own, after 60 page loads | 15.6 MB | 12.5 MB |
| server memory per extra open browser | 80 to 191 KB | 62 to 76 KB |

"Memory of its own" is the private memory (`RssAnon`); the whole process,
with the program's code, is 27 to 29 MB after 60 page loads in both. Opening
a channel for the first time waits on Discord's answer, which no client can
skip; coming back shows what was there at once while the newest page loads.

For comparison, discord.com's own web client moves 7.6 MB (24 MB unpacked,
1172 requests) just to show its login page with an empty cache, measured the
same way (headless Chromium, logged out, `discord.com/app`).

## API

All under the gate; JSON unless noted, compressed with brotli or gzip when
the browser takes it.

| request | answer |
|---|---|
| `GET /` | the page (one document, built into the binary) |
| `GET /login?key=` | cookie and a page that opens `/`, or 404 |
| `GET /api/lists` | `{status, me, guilds:[{id,name,icon,unread,mentions,muted}], dms:[{id,name,avatar,group,unread,mentions,muted,request,last_read}]}` |
| `GET /api/guilds/{id}/channels` | `{channels:[{id,name,category,topic,unread,mentions,muted,can_send,react?,no_attach?,last_read}], upload_limit}`: the text channels this account may see, in Discord's order; `react` is `none` or `existing` where it may not add its own reaction, `no_attach` is set where it may not attach files |
| `GET /api/channels/{id}/messages[?before=ID]` | `{messages:[...], more}`: up to 50, oldest first |
| `POST /api/channels/{id}/messages` | body `{content, reply_to?}`: plain text, 2000 characters (4000 with Nitro) |
| `PATCH /api/channels/{id}/messages/{message}` | body `{content}`: edits one of this account's messages; the new message |
| `DELETE /api/channels/{id}/messages/{message}` | deletes one; 204 |
| `PUT` or `DELETE /api/channels/{id}/messages/{message}/reactions/{emoji}` | adds or takes back this account's reaction; `emoji` is the emoji itself or `name:id`, percent-encoded; 204 |
| `POST /api/channels/{id}/typing` | shows this account typing, once in 5 seconds per channel at most; 204 |
| `POST /api/channels/{id}/files` | a message with files: a 4-byte big-endian length, that many bytes of JSON (`{content, reply_to?, files:[{name,size}]}`), then the files' bytes in order; the new message. 413 over the account's limit |
| `GET /api/channels/{id}/members?q=NAME` | `[{id,name,avatar,color}]`: server members whose names start with `q`, as Discord's search finds them |
| `GET /api/channels/{id}/mentions` | `{everyone, roles:[{id,name,color}]}`: what a message here may mention |
| `GET /api/channels/{id}/emojis` | `{sets:[{name, emojis:[[id,name,animated]]}]}`: the server's custom emoji, and with Nitro every server's |
| `POST /api/channels/{id}/read` | marks it read, on Discord too; 204 |
| `GET /emoji/NAME`, `GET /chat/NAME` | the emoji list, and the chat script and style, which the page loads when first needed; the name is a hash, so they are kept for a year |
| `GET /api/profile/{user}[?guild=ID]` | a profile card |
| `GET /img?u=ADDRESS&s=SIZE` | an avatar, icon or banner: `s` one of 16, 32, 64, 128, 256, 512 |
| `GET /img?e=EMOJI_ID&s=SIZE` | a custom emoji, as WebP, from Discord's CDN |
| `GET /img?u=ADDRESS&w=W&h=H[&full=1]` | a message's picture scaled to W x H (16 to 1920), as WebP |
| `GET /ws[?z=1]` | the socket, below |
| `GET /calls/NAME` | the call's script, style and sound worklet, loaded on joining a call |
| `GET /calls/ws` | the call's socket, below |

A message: `{id, channel, author_id, author, avatar, color, bot, mine, at,
edited, editable, deletable, text, raw, system, forwarded, reply, files:[{name,url,kind,size,preview,dims,spoiler,animated,alt}],
embeds, reactions:[{emoji,api,count,me}]}`. `raw` is Discord's text, for
editing, when it differs from `text`.

The socket sends `hello`, `lists` (fetch the lists again), `create`,
`update`, `delete`, `members`, `react` (`{channel,message,key,api,me,added}`),
`reactclear` and `typing` (`{channel,user,name}`) for the open channel, and `resync` when
events were missed. The page sends `{"op":"view","channel":ID}`. With `?z=1`,
events of 512 bytes or more come as gzipped JSON in binary frames.

The call's socket sends `{"t":"call","call":{phase,guild,channel,name,server,muted,deafened,error}}`
on each change (`phase` is `idle`, `joining` or `connected`; the first also
says `owned` when another page has the sound), `{"t":"speaking","users":[IDS]}`,
and `{"t":"audio","on":false}` when another page took the sound. The page
sends `{"op":"join","guild":G,"channel":C}`, `{"op":"leave"}`,
`{"op":"mute","on":B}`, `{"op":"deaf","on":B}`,
`{"op":"vols","map":{ID:V}}` (each person's volume for this listener, 0 to 2),
`{"op":"mic","mode":"vad"|"ptt","db":D}` (voice activity above D dBFS, or push
to talk), `{"op":"ptt","on":B}` (the key is down), `{"op":"decline","channel":C}`
(stops a DM call ringing this account) and
`{"op":"audio","up":"opus"|"pcm","down":"opus"|"pcm"}`, which makes it the page
whose microphone goes out and which hears the call. Then each binary frame is
20 ms of sound: one Opus packet (mono up, stereo down), or 16-bit mono PCM at
16 kHz for a browser without WebCodecs' Opus. When no page has the sound for
20 seconds, the call leaves. A DM or group DM call joins with guild `@me` and
the DM's channel id; starting one rings the others, as Discord's client does.
The socket also sends `{"t":"members","users":[...],"ringing":[...]}` when who is
in the call, or whom it rings, changes. A DM in the lists has `call: true` while a
call goes on there and `ring: true` while Discord rings this account, and
`/api/lists` has `dmcall: true` when this server joins calls. A channel in the lists has `voice: true` and
`people:[{id,name,avatar,muted,deaf}]`, and `/api/lists` has `call:{guild,channel}`
while a call goes on.

## Tests

```
nix develop path:./nix --command cargo test     # API, gate, config, compression, pictures, socket
```

The end-to-end check drives the page in headless Chromium at 1440 and 375 px
against the fake Discord, never the real one:

```
bun /path/to/yapfast/testing/fake_discord.ts --port 18512 --servers 3 --dms 4 --channels 4 --authors 4 --images 4 --members 30
YAPFAST_DISCORD_TEST_SERVER=http://127.0.0.1:18512 YAPLITE_PORT=18095 yaplite
YAPLITE_PORT=18095 YAPLITE_SECRET_FILE=~/.config/yaplite/secret node tests/e2e.mjs
```

`tests/setup-e2e.mjs` covers the settings panel, custom CSS, the first-run page
(the fake Discord stands in for the QR login) and the phone button (with a
fake `cloudflared`); the header of that file says how to start the three
instances it needs. Start the first-run one with `YAPLITE_FORCE_SETUP=1`.

With `YAPFAST_DISCORD_TEST_SERVER` set, Yapfast's code talks only to that
address with its test token. `ONLY=sidebar`, `session` or `chat` runs one part
of it (the parts expect a fresh fake Discord); `chat` covers reactions, edits
and deletes, typing, suggestions and files. `node tests/calls.mjs` checks
calls the same way, with Chromium's fake microphone and the fake Discord's
voice server (`ONLY=desktop`, `light`, `phone`, `reload` or `tabs`), and
`tests/calls2.mjs` covers DM calls, ringing, push to talk, sensitivity, volumes,
sounds and the Voice settings (`ONLY=dm`, `ring`, `ptt`, `sens`, `volume`,
`sounds` or `settings`; a fresh fake Discord for each).

## Known limits

- Yapfast's Discord session also shares "Listening to Spotify" when the
  account has Spotify linked and is playing, from this second session.
- The member list is the first rows Discord sends for the open channel; there
  is no search or paging.
- Profile cards leave out badges, connections and effects. A name may show
  uncoloured until its member is seen.
- With two pages open, the last one to open a channel gets a big server's
  live messages.
- Reactions: no skin tones in the picker, no list of who reacted, no burst
  (super) reactions. Another server's emoji in a reaction or in the box are
  offered with Nitro only, and Discord may still refuse them.
- Only your own messages can be edited or deleted here, not other people's
  with Manage Messages.
- Files are held in this site's memory while they go to Discord, so one
  message takes at most 100 MB of them even with Nitro; they upload as one
  request, with no progress bar.
- `@` offers the people in the member list, those who wrote in what is on the
  page, and Discord's own search of the server by the start of a name.
- Calls: one at a time, in server voice channels and DMs (no video, screen
  sharing or soundboard). The microphone opens on speech above the level set in
  Settings, Voice (or with push to talk), with the browser's echo cancelling
  and noise suppression. The push to talk key works only while the page is in
  front: a web page cannot see keys in the background. Each person's volume
  (0 to 200%, or muted for you) is kept in this browser by their user id. The
  join, leave and ringing sounds are made in the page and follow the sound
  switch in Settings. A page reloaded mid-call may need a click before the
  browser plays sound.
- Windows: the download was cross-built from Linux and checked only under
  Wine (it starts and serves the setup page); "start with my PC" (Run key)
  and the data folder's access on a real Windows PC are untested. Calls have
  been tested against a fake Discord voice server, not yet in a real call.
