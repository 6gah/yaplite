//! Voice calls: this server joins the voice channel itself, with Yapfast's
//! voice code (voice gateway, DAVE, Opus, UDP), and the browser's microphone
//! and speakers are bridged to it over a WebSocket of their own,
//! `/calls/ws`. One call at a time, as one Discord session has.
//!
//! The socket carries JSON both ways for control, and binary frames for
//! sound, one 20 ms frame each:
//!
//! - `opus`: one Opus packet, as the browser's WebCodecs makes and reads
//!   them. Up it is mono, down stereo. 20 to 200 bytes a frame, so a call
//!   costs about 3 KB/s up and 8 KB/s down through a tunnel.
//! - `pcm`: for a browser without WebCodecs' Opus: 16-bit little-endian mono
//!   at 16 kHz, 640 bytes a frame (32 KB/s each way).
//!
//! The page sends `{"op":"join","guild":G,"channel":C}`, `{"op":"leave"}`,
//! `{"op":"mute","on":B}`, `{"op":"deaf","on":B}`, and
//! `{"op":"audio","up":"opus"|"pcm","down":"opus"|"pcm"}`, which makes this
//! socket the one whose microphone goes out and which hears the call (the
//! last to ask wins). The server sends `{"t":"call",...}` with the state on
//! every change, `{"t":"speaking","users":[...]}` while in a call, and
//! `{"t":"audio","on":false}` when another page took the sound over.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use axum::{body::Bytes, extract::ws};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use yapfast_discord::{
    opus,
    ready::Access,
    service::{Discord, Live, Snapshot, Status, VoiceServer},
    voice::{Call, Listener, Microphone, Track, live_microphone},
};

/// Samples per channel in one 20 ms frame at 48 kHz.
pub const FRAME: usize = 960;
/// The same at 16 kHz, the `pcm` codec's rate.
pub const PCM_FRAME: usize = FRAME / 3;
/// The call's sound down to the page, in bit/s: stereo, as Discord sends it.
const DOWN_BITRATE: i32 = 64_000;
/// At most this many frames wait to go down one socket, 500 ms; beyond, new
/// ones are dropped, so a slow link never builds up delay.
const DOWN_QUEUE: usize = 25;
/// A frame louder than this, in RMS dBFS, is speech: the speaking rings and
/// the microphone's gate. Yapfast draws its rings from the same floor.
const SPEAKING_FLOOR: f32 = -50.0;
/// A ring stays this long after the last loud frame.
const SPEAKING_HOLD: Duration = Duration::from_millis(300);
/// The microphone stays open this many frames after the last loud one, so
/// words' ends are not cut: 400 ms.
const GATE_HOLD: u32 = 20;
/// How long a call waits for a page to take its sound once the last one
/// went away (closed, or lost its network), before leaving.
pub const ORPHAN_GRACE: Duration = Duration::from_secs(20);
/// How long joining may take before it gives up, as Yapfast waits.
const JOIN_DEADLINE: Duration = Duration::from_secs(35);
/// How long connecting to the voice server a call moved to may take.
const MOVE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    Opus,
    Pcm,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Idle,
    Joining,
    Connected,
}

/// What the page shows of the call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CallState {
    pub phase: Phase,
    pub guild: Option<String>,
    pub channel: Option<String>,
    /// The voice channel's name, and its server's.
    pub name: String,
    pub server: String,
    pub muted: bool,
    pub deafened: bool,
    /// Why the last call ended or failed, for the page to say once.
    pub error: Option<String>,
}

// ---------------------------------------------------------------- sound

/// RMS of 16-bit samples in dBFS.
pub fn decibels(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return -100.0;
    }
    let power = samples
        .iter()
        .map(|sample| (f32::from(*sample) / 32768.0).powi(2))
        .sum::<f32>()
        / samples.len() as f32;
    10.0 * power.max(1e-10).log10()
}

/// RMS of float samples in dBFS.
pub fn decibels_float(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return -100.0;
    }
    let power = samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32;
    10.0 * power.max(1e-10).log10()
}

/// Everyone's interleaved stereo frames summed into one, as floats.
pub fn mix(voices: &[(u64, &[i16])]) -> Vec<f32> {
    let mut out = vec![0.0f32; FRAME * 2];
    for (_, samples) in voices {
        for (into, sample) in out.iter_mut().zip(samples.iter()) {
            *into += f32::from(*sample) / 32768.0;
        }
    }
    for sample in &mut out {
        *sample = sample.clamp(-1.0, 1.0);
    }
    out
}

/// Interleaved stereo at 48 kHz to the `pcm` codec: mono at 16 kHz, each
/// sample the mean of three, as 16-bit little endian.
pub fn to_pcm(stereo: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(stereo.len() / 3);
    for three in stereo.as_chunks::<6>().0 {
        let mean = three.iter().sum::<f32>() / 6.0;
        let sample = (mean.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// The `pcm` codec's frame back to mono at 48 kHz, each sample drawn out to
/// three along a line to the next.
pub fn from_pcm(bytes: &[u8]) -> Vec<f32> {
    let samples: Vec<f32> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0)
        .collect();
    let mut out = Vec::with_capacity(samples.len() * 3);
    for (index, sample) in samples.iter().enumerate() {
        let next = samples.get(index + 1).copied().unwrap_or(*sample);
        for step in 0..3 {
            out.push(sample + (next - sample) * step as f32 / 3.0);
        }
    }
    out
}

/// Turns the page's microphone frames into 48 kHz mono floats.
pub enum Uplink {
    Opus(opus::Decoder),
    Pcm,
}

impl Uplink {
    pub fn new(codec: Codec) -> Result<Self> {
        Ok(match codec {
            Codec::Opus => Self::Opus(opus::Decoder::new(1)?),
            Codec::Pcm => Self::Pcm,
        })
    }

    pub fn decode(&mut self, frame: &[u8]) -> Result<Vec<f32>> {
        match self {
            Self::Opus(decoder) => {
                // Up to 120 ms in one packet, as Opus allows.
                let mut pcm = vec![0i16; FRAME * 6];
                let samples = decoder.decode(frame, &mut pcm, false)?;
                Ok(pcm[..samples]
                    .iter()
                    .map(|sample| f32::from(*sample) / 32768.0)
                    .collect())
            }
            Self::Pcm => {
                if !frame.len().is_multiple_of(2) || frame.len() > PCM_FRAME * 2 * 6 {
                    return Err(anyhow!("not a pcm frame"));
                }
                Ok(from_pcm(frame))
            }
        }
    }
}

/// Turns the call's mixed sound into frames for the page.
pub enum Downlink {
    Opus(opus::Encoder),
    Pcm,
}

impl Downlink {
    pub fn new(codec: Codec) -> Result<Self> {
        Ok(match codec {
            Codec::Opus => Self::Opus(opus::Encoder::new(
                2,
                opus::Application::Audio,
                DOWN_BITRATE,
            )?),
            Codec::Pcm => Self::Pcm,
        })
    }

    /// One frame of interleaved stereo at 48 kHz.
    pub fn encode(&mut self, stereo: &[f32]) -> Result<Vec<u8>> {
        match self {
            Self::Opus(encoder) => {
                let mut out = vec![0u8; 1500];
                let length = encoder.encode_float(stereo, &mut out)?;
                out.truncate(length);
                Ok(out)
            }
            Self::Pcm => Ok(to_pcm(stereo)),
        }
    }
}

/// Opens the microphone on speech and closes it a while after, as a voice
/// activity gate: Discord shows the speaking ring only while it is open,
/// and a closed one sends nothing.
#[derive(Default)]
pub struct Gate {
    quiet: u32,
    pub open: bool,
}

impl Gate {
    /// Takes one frame's loudness; says whether the gate is open after it.
    pub fn hear(&mut self, decibels: f32) -> bool {
        if decibels > SPEAKING_FLOOR {
            self.quiet = 0;
            self.open = true;
        } else if self.open {
            self.quiet += 1;
            if self.quiet > GATE_HOLD {
                self.open = false;
            }
        }
        self.open
    }
}

// ---------------------------------------------------------------- bridge

struct Down {
    socket: u64,
    link: Downlink,
    out: mpsc::Sender<Bytes>,
}

struct Mic {
    microphone: Microphone,
    /// Starts (`true`) and stops the call's microphone track: stopping sends
    /// Opus silence and says this account stopped speaking.
    talk: Box<dyn Fn(bool) + Send>,
    gate: Gate,
}

impl Mic {
    fn new(microphone: Microphone, track: Track) -> Self {
        Self {
            microphone,
            talk: Box::new(move |on| {
                let _ = if on { track.play() } else { track.pause() };
            }),
            gate: Gate::default(),
        }
    }
}

/// Where the call's sound meets the page's: Yapfast's call hands it each
/// speaker's frame every 20 ms, and the page's socket hands it the
/// microphone's.
#[derive(Default)]
pub struct Bridge {
    down: Mutex<Option<Down>>,
    deafened: AtomicBool,
    muted: AtomicBool,
    heard: Mutex<HashMap<u64, Instant>>,
    ended: Mutex<Option<mpsc::UnboundedSender<String>>>,
    mic: Mutex<Option<Mic>>,
    /// Frames that went down, and that were dropped for a slow socket.
    pub sent: AtomicU64,
    pub dropped: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Bridge {
    /// Who spoke in the last moment, by Discord id, this account too.
    pub fn speaking(&self, me: Option<&str>) -> Vec<String> {
        let now = Instant::now();
        let mut heard = lock(&self.heard);
        heard.retain(|_, at| now.duration_since(*at) < SPEAKING_HOLD);
        let mut out: Vec<String> = heard.keys().map(u64::to_string).collect();
        if let Some(me) = me
            && lock(&self.mic).as_ref().is_some_and(|mic| mic.gate.open)
            && !self.muted.load(Ordering::Relaxed)
        {
            out.push(me.to_owned());
        }
        out.sort_unstable();
        out
    }

    /// One microphone frame of mono 48 kHz floats from the page.
    pub fn microphone(&self, samples: &[f32]) {
        let mut mic = lock(&self.mic);
        let Some(mic) = mic.as_mut() else { return };
        if self.muted.load(Ordering::Relaxed) {
            if mic.gate.open {
                mic.gate = Gate::default();
                (mic.talk)(false);
            }
            return;
        }
        let was = mic.gate.open;
        let open = mic.gate.hear(decibels_float(samples));
        if open {
            if !was {
                (mic.talk)(true);
            }
            mic.microphone.push(samples);
        } else if was {
            (mic.talk)(false);
        }
    }

    fn set_mic(&self, mic: Option<Mic>) {
        *lock(&self.mic) = mic;
    }

    /// The page on socket `socket` hears the call from now on, in `codec`.
    fn take_down(&self, socket: u64, codec: Codec, out: mpsc::Sender<Bytes>) -> Result<()> {
        let link = Downlink::new(codec)?;
        *lock(&self.down) = Some(Down { socket, link, out });
        Ok(())
    }

    fn drop_down(&self, socket: u64) {
        let mut down = lock(&self.down);
        if down.as_ref().is_some_and(|down| down.socket == socket) {
            *down = None;
        }
    }
}

impl Listener for Bridge {
    fn tick(&self, voices: &[(u64, &[i16])]) {
        let now = Instant::now();
        {
            let mut heard = lock(&self.heard);
            for (user, samples) in voices {
                if decibels(samples) > SPEAKING_FLOOR {
                    heard.insert(*user, now);
                }
            }
        }
        if voices.is_empty() || self.deafened.load(Ordering::Relaxed) {
            return;
        }
        let mut down = lock(&self.down);
        let Some(down) = down.as_mut() else { return };
        let frame = match down.link.encode(&mix(voices)) {
            Ok(frame) => frame,
            Err(error) => {
                tracing::warn!(
                    error = format!("{error:#}"),
                    "could not encode the call's sound"
                );
                return;
            }
        };
        if down.out.try_send(Bytes::from(frame)).is_ok() {
            self.sent.fetch_add(1, Ordering::Relaxed);
        } else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn disconnected(&self, reason: &str) {
        if let Some(ended) = lock(&self.ended).as_ref() {
            let _ = ended.send(reason.to_owned());
        }
    }
}

// ---------------------------------------------------------------- the call

enum Order {
    Join {
        guild: String,
        channel: String,
    },
    Leave,
    Mute(bool),
    Deaf(bool),
    /// The page that had the sound went away.
    Orphaned,
    /// A page took the sound.
    Claimed,
}

/// The one call this server holds, and the pages' way to it.
pub struct Calls {
    orders: mpsc::UnboundedSender<Order>,
    state: watch::Receiver<CallState>,
    pub bridge: Arc<Bridge>,
    /// The socket that has the sound, 0 for none.
    owner: AtomicU64,
    sockets: AtomicU64,
    me: watch::Receiver<Arc<Snapshot>>,
}

impl Calls {
    /// Starts the call keeper on the running Tokio runtime.
    pub fn start(discord: Discord) -> Arc<Self> {
        let (orders, receiver) = mpsc::unbounded_channel();
        let (state_out, state) = watch::channel(CallState::default());
        let bridge = Arc::new(Bridge::default());
        let me = discord.snapshots();
        tokio::spawn(keeper(discord, bridge.clone(), receiver, state_out));
        Arc::new(Self {
            orders,
            state,
            bridge,
            owner: AtomicU64::new(0),
            sockets: AtomicU64::new(0),
            me,
        })
    }

    pub fn state(&self) -> CallState {
        self.state.borrow().clone()
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }
}

/// Whether this account may join voice channel `channel` of `guild`, and its
/// and its server's names.
pub fn joinable(snapshot: &Snapshot, guild: &str, channel: &str) -> Option<(String, String)> {
    let server = snapshot
        .servers
        .iter()
        .find(|server| server.server.id == guild)?;
    let found = server
        .voice_channels()
        .find(|candidate| candidate.channel.id == channel)?;
    (found.marks.access == Access::Join && !found.channel.obfuscated)
        .then(|| (found.channel.name.clone(), server.server.name.clone()))
}

/// Takes orders between calls, and runs each call.
async fn keeper(
    discord: Discord,
    bridge: Arc<Bridge>,
    mut orders: mpsc::UnboundedReceiver<Order>,
    state: watch::Sender<CallState>,
) {
    let mut next: Option<(String, String)> = None;
    loop {
        let (guild, channel) = match next.take() {
            Some(join) => join,
            None => match orders.recv().await {
                Some(Order::Join { guild, channel }) => (guild, channel),
                Some(Order::Mute(on)) => {
                    state.send_modify(|state| state.muted = on);
                    continue;
                }
                Some(Order::Deaf(on)) => {
                    state.send_modify(|state| state.deafened = on);
                    continue;
                }
                Some(_) => continue,
                None => return,
            },
        };
        next = call(&discord, &bridge, &mut orders, &state, guild, channel).await;
    }
}

type Joining<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(VoiceServer, Call)>> + Send + 'a>>;

fn connect<'a>(
    server: VoiceServer,
    guild: &'a str,
    channel: String,
    bridge: Arc<Bridge>,
) -> Joining<'a> {
    Box::pin(async move {
        let listener: Arc<dyn Listener> = bridge;
        let call = Call::connect(&server, guild, &channel, listener).await?;
        Ok((server, call))
    })
}

/// Why a call ended.
enum End {
    /// Left here, or a page went away for good.
    Left,
    /// Another join was asked for: this one ends, that one starts.
    Switch(String, String),
    /// Joined on another device, which has the call now: leaving here would
    /// end that one too.
    Elsewhere,
    Failed(String),
}

/// One call, from asking Discord to join until it ends; answers the next
/// join asked for meanwhile, if any.
async fn call(
    discord: &Discord,
    bridge: &Arc<Bridge>,
    orders: &mut mpsc::UnboundedReceiver<Order>,
    state: &watch::Sender<CallState>,
    guild: String,
    channel: String,
) -> Option<(String, String)> {
    let snapshots = discord.snapshots();
    let Some((name, server_name)) = joinable(&snapshots.borrow(), &guild, &channel) else {
        state.send_modify(|state| state.error = Some("You can't join that channel.".into()));
        return None;
    };
    state.send_modify(|state| {
        state.phase = Phase::Joining;
        state.guild = Some(guild.clone());
        state.channel = Some(channel.clone());
        state.name = name;
        state.server = server_name;
        state.error = None;
    });
    let (ended, mut endings) = mpsc::unbounded_channel();
    *lock(&bridge.ended) = Some(ended);
    let end = run(
        discord,
        bridge,
        orders,
        state,
        &guild,
        channel,
        &mut endings,
    )
    .await;
    *lock(&bridge.ended) = None;
    bridge.set_mic(None);
    lock(&bridge.heard).clear();
    let (error, next) = match end {
        End::Left => (None, None),
        End::Switch(guild, channel) => (None, Some((guild, channel))),
        End::Elsewhere => (
            Some("You joined the call on another device.".to_owned()),
            None,
        ),
        End::Failed(error) => (Some(error), None),
    };
    state.send_modify(|state| {
        state.phase = Phase::Idle;
        state.guild = None;
        state.channel = None;
        state.error = error;
    });
    next
}

async fn run(
    discord: &Discord,
    bridge: &Arc<Bridge>,
    orders: &mut mpsc::UnboundedReceiver<Order>,
    state: &watch::Sender<CallState>,
    guild: &str,
    mut channel: String,
    endings: &mut mpsc::UnboundedReceiver<String>,
) -> End {
    let mut snapshots = discord.snapshots();
    // From before joining, so that a move while connecting is heard.
    let mut live = discord.live();
    let mut joining: Joining<'_> = {
        let (channel, bridge) = (channel.clone(), bridge.clone());
        Box::pin(async move {
            let server = discord.join(guild, &channel).await?;
            connect(server, guild, channel, bridge).await
        })
    };
    // The page had no say while joining: an orphan's wait starts at the join.
    let mut orphaned: Option<tokio::time::Instant> = None;
    let deadline = tokio::time::sleep(JOIN_DEADLINE);
    tokio::pin!(deadline);
    let joined = loop {
        tokio::select! {
            biased;
            order = orders.recv() => match order {
                None | Some(Order::Leave) => {
                    discord.leave(guild);
                    return End::Left;
                }
                Some(Order::Join { guild: to_guild, channel: to }) => {
                    if to != channel {
                        discord.leave(guild);
                        return End::Switch(to_guild, to);
                    }
                }
                Some(Order::Mute(on)) => state.send_modify(|state| state.muted = on),
                Some(Order::Deaf(on)) => state.send_modify(|state| state.deafened = on),
                Some(Order::Orphaned) => orphaned = Some(tokio::time::Instant::now() + ORPHAN_GRACE),
                Some(Order::Claimed) => orphaned = None,
            },
            () = &mut deadline => {
                discord.leave(guild);
                return End::Failed("Discord voice took too long to connect. Try again.".into());
            }
            result = &mut joining => break result,
            event = live.recv() => match event {
                Ok(Live::VoiceElsewhere { .. }) => return End::Elsewhere,
                Ok(Live::VoiceChannel { guild: moved, channel: to }) if moved == guild && to != channel => {
                    channel = to;
                    state.send_modify(|state| state.channel = Some(channel.clone()));
                }
                Ok(Live::VoiceMoved { guild: moved, server }) if moved == guild => {
                    joining = connect(server, guild, channel.clone(), bridge.clone());
                }
                _ => {}
            },
        }
    };
    let (mut server, mut call) = match joined {
        Ok(joined) => joined,
        Err(error) => {
            tracing::warn!(error = format!("{error:#}"), "could not join the call");
            discord.leave(guild);
            return End::Failed(format!("Couldn't join: {error}"));
        }
    };
    let (microphone, input) = live_microphone();
    let track = call.play(input);
    let _ = track.pause();
    bridge.set_mic(Some(Mic::new(microphone, track)));
    let apply = |state: &CallState| {
        bridge
            .muted
            .store(state.muted || state.deafened, Ordering::Relaxed);
        bridge.deafened.store(state.deafened, Ordering::Relaxed);
    };
    let tell = |channel: &str, state: &CallState| {
        discord.set_self(
            guild,
            channel,
            state.muted || state.deafened,
            state.deafened,
            false,
        );
    };
    state.send_modify(|state| state.phase = Phase::Connected);
    apply(&state.borrow());
    tell(&channel, &state.borrow());
    tracing::info!("joined a call");

    let connected = call.connected();
    let mut heard = 0;
    let mut ticks = tokio::time::interval(Duration::from_millis(150));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let end = loop {
        if connected.changes() != heard {
            let (changes, users) = connected.read();
            heard = changes;
            discord.heard_in_call(guild, &channel, &users);
        }
        let orphan_wait = async {
            match orphaned {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            order = orders.recv() => match order {
                None | Some(Order::Leave) => break End::Left,
                Some(Order::Join { guild: to_guild, channel: to }) => {
                    if to != channel {
                        break End::Switch(to_guild, to);
                    }
                }
                Some(Order::Mute(on)) => {
                    state.send_modify(|state| state.muted = on);
                    apply(&state.borrow());
                    tell(&channel, &state.borrow());
                }
                Some(Order::Deaf(on)) => {
                    state.send_modify(|state| state.deafened = on);
                    apply(&state.borrow());
                    tell(&channel, &state.borrow());
                }
                Some(Order::Orphaned) => orphaned = Some(tokio::time::Instant::now() + ORPHAN_GRACE),
                Some(Order::Claimed) => orphaned = None,
            },
            () = orphan_wait => {
                tracing::info!("no page took the call's sound; leaving");
                break End::Left;
            }
            event = live.recv() => match event {
                Ok(Live::VoiceElsewhere { .. }) => break End::Elsewhere,
                Ok(Live::VoiceChannel { guild: moved, channel: to }) if moved == guild && to != channel => {
                    channel = to;
                    state.send_modify(|state| state.channel = Some(channel.clone()));
                    discord.heard_in_call(guild, &channel, &[]);
                    heard = connected.changes();
                }
                Ok(Live::VoiceMoved { guild: moved, server: next })
                    if moved == guild
                        && (next.endpoint != server.endpoint
                            || next.token != server.token
                            || next.session_id != server.session_id) =>
                {
                    match tokio::time::timeout(MOVE_TIMEOUT, call.move_to(&next, &channel)).await {
                        Ok(Ok(())) => server = next,
                        Ok(Err(error)) => {
                            tracing::warn!(error = format!("{error:#}"), "could not follow the call");
                            break End::Failed("Discord moved the call and it could not follow. Join again.".into());
                        }
                        Err(_) => break End::Failed("Discord moved the call, which took too long. Join again.".into()),
                    }
                }
                _ => {}
            },
            Some(reason) = endings.recv() => {
                tracing::warn!(%reason, "Discord voice disconnected");
                break End::Failed("Discord voice disconnected. Join again to reconnect.".into());
            }
            changed = snapshots.changed() => {
                if changed.is_err() || snapshots.borrow().status != Status::Online {
                    break End::Failed("Lost the connection to Discord.".into());
                }
            }
            _ = ticks.tick() => {}
        }
    };
    call.leave();
    discord.heard_in_call(guild, &channel, &[]);
    if !matches!(end, End::Elsewhere) {
        discord.leave(guild);
    }
    end
}

// ---------------------------------------------------------------- the socket

#[derive(Deserialize)]
struct Op {
    op: String,
    guild: Option<String>,
    channel: Option<String>,
    on: Option<bool>,
    up: Option<Codec>,
    down: Option<Codec>,
}

/// How often the page hears who speaks, while it changes.
const SPEAKING_EVERY: Duration = Duration::from_millis(100);
const PING: Duration = Duration::from_secs(25);

/// One page's call socket.
pub async fn socket(calls: Arc<Calls>, socket: ws::WebSocket) {
    let id = calls.sockets.fetch_add(1, Ordering::Relaxed) + 1;
    let (mut out, mut incoming) = socket.split();
    let mut state = calls.state.clone();
    let (sound, mut sounds) = mpsc::channel::<Bytes>(DOWN_QUEUE);
    let mut uplink: Option<Uplink> = None;
    let mut spoke: Vec<String> = Vec::new();
    let mut owned = false;
    let start = tokio::time::Instant::now();
    let mut speaking = tokio::time::interval(SPEAKING_EVERY);
    speaking.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut ping = tokio::time::interval_at(start + PING, PING);
    let said = |state: &CallState| {
        ws::Message::Text(json!({"t": "call", "call": state}).to_string().into())
    };
    // The first says whether another page has the sound, which this one then
    // leaves to it until asked.
    let owned_elsewhere = calls.owner.load(Ordering::Relaxed) != 0;
    let first = json!({"t": "call", "call": calls.state(), "owned": owned_elsewhere});
    if out
        .send(ws::Message::Text(first.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    loop {
        let message = tokio::select! {
            frame = incoming.next() => match frame {
                Some(Ok(ws::Message::Binary(frame))) => {
                    if owned && calls.owner.load(Ordering::Relaxed) == id
                        && let Some(uplink) = uplink.as_mut()
                    {
                        match uplink.decode(&frame) {
                            Ok(samples) => {
                                for chunk in samples.chunks(FRAME) {
                                    calls.bridge.microphone(chunk);
                                }
                            }
                            Err(error) => tracing::debug!(error = format!("{error:#}"), "a bad microphone frame"),
                        }
                    }
                    continue;
                }
                Some(Ok(ws::Message::Text(text))) => {
                    let Ok(op) = serde_json::from_str::<Op>(&text) else { continue };
                    match op.op.as_str() {
                        "join" => if let (Some(guild), Some(channel)) = (op.guild, op.channel) {
                            calls.order(Order::Join { guild, channel });
                        },
                        "leave" => calls.order(Order::Leave),
                        "mute" => calls.order(Order::Mute(op.on.unwrap_or(true))),
                        "deaf" => calls.order(Order::Deaf(op.on.unwrap_or(true))),
                        "audio" => {
                            let (up, down) = (op.up.unwrap_or(Codec::Opus), op.down.unwrap_or(Codec::Opus));
                            match (Uplink::new(up), calls.bridge.take_down(id, down, sound.clone())) {
                                (Ok(link), Ok(())) => {
                                    uplink = Some(link);
                                    owned = true;
                                    calls.owner.store(id, Ordering::Relaxed);
                                    calls.order(Order::Claimed);
                                }
                                _ => tracing::warn!("could not start the call's codecs"),
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                Some(Ok(ws::Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => continue,
            },
            changed = state.changed() => {
                if changed.is_err() {
                    break;
                }
                let now = state.borrow_and_update().clone();
                said(&now)
            }
            Some(frame) = sounds.recv() => ws::Message::Binary(frame),
            _ = speaking.tick() => {
                if owned && calls.owner.load(Ordering::Relaxed) != id {
                    owned = false;
                    uplink = None;
                    ws::Message::Text(json!({"t": "audio", "on": false}).to_string().into())
                } else {
                    let now = if calls.state.borrow().phase == Phase::Connected {
                        let me = calls.me.borrow().user_id.clone();
                        calls.bridge.speaking(me.as_deref())
                    } else {
                        Vec::new()
                    };
                    if now == spoke {
                        continue;
                    }
                    spoke = now;
                    ws::Message::Text(json!({"t": "speaking", "users": spoke}).to_string().into())
                }
            }
            _ = ping.tick() => ws::Message::Ping(Vec::new().into()),
        };
        if out.send(message).await.is_err() {
            break;
        }
    }
    // The page with the sound went away, or a page closed while none has
    // it: the call waits a while for one to take it, then leaves.
    if calls
        .owner
        .compare_exchange(id, 0, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        calls.bridge.drop_down(id);
        calls.bridge.set_mic_quiet();
        calls.order(Order::Orphaned);
    } else if calls.owner.load(Ordering::Relaxed) == 0 {
        calls.order(Order::Orphaned);
    }
}

impl Bridge {
    /// The page with the microphone went away: close the gate.
    fn set_mic_quiet(&self) {
        if let Some(mic) = lock(&self.mic).as_mut()
            && mic.gate.open
        {
            mic.gate = Gate::default();
            (mic.talk)(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f32, amplitude: f32, samples: usize) -> Vec<f32> {
        (0..samples)
            .map(|n| {
                amplitude * (2.0 * std::f32::consts::PI * frequency * n as f32 / 48_000.0).sin()
            })
            .collect()
    }

    #[test]
    fn opus_goes_up_and_down_and_comes_back_as_it_went() {
        // Up: the page's mono frame, as WebCodecs encodes it, decoded here.
        let mono = tone(440.0, 0.5, FRAME);
        let mut encoder = opus::Encoder::new(1, opus::Application::Voice, 32_000).unwrap();
        let mut packet = vec![0u8; 1500];
        let mut uplink = Uplink::new(Codec::Opus).unwrap();
        let mut heard = Vec::new();
        for _ in 0..10 {
            let length = encoder.encode_float(&mono, &mut packet).unwrap();
            assert!(length < 200, "a voice frame is small: {length}");
            heard = uplink.decode(&packet[..length]).unwrap();
        }
        assert_eq!(heard.len(), FRAME);
        let level = decibels_float(&heard);
        assert!((level - decibels_float(&mono)).abs() < 2.0, "{level}");

        // Down: the call's stereo, encoded for the page.
        let stereo: Vec<f32> = mono.iter().flat_map(|s| [*s, *s]).collect();
        let mut downlink = Downlink::new(Codec::Opus).unwrap();
        let mut decoder = opus::Decoder::new(2).unwrap();
        let mut pcm = vec![0i16; FRAME * 2];
        for _ in 0..10 {
            let frame = downlink.encode(&stereo).unwrap();
            assert!(frame.len() < 400, "{}", frame.len());
            assert_eq!(decoder.decode(&frame, &mut pcm, false).unwrap(), FRAME);
        }
        assert!((decibels(&pcm) - decibels_float(&stereo)).abs() < 2.0);
    }

    #[test]
    fn pcm_is_mono_at_16_khz_and_back_at_48() {
        let mono = tone(300.0, 0.5, FRAME);
        let stereo: Vec<f32> = mono.iter().flat_map(|s| [*s, *s]).collect();
        let frame = Downlink::Pcm.encode(&stereo).unwrap();
        assert_eq!(frame.len(), PCM_FRAME * 2);
        let back = Uplink::Pcm.decode(&frame).unwrap();
        assert_eq!(back.len(), FRAME);
        // A slow tone survives the trip closely.
        let error: f32 = back
            .iter()
            .zip(&mono)
            .skip(3)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(error < 0.05, "{error}");
        assert!(Uplink::Pcm.decode(&[1, 2, 3]).is_err(), "half a sample");
    }

    #[test]
    fn voices_mix_and_clip() {
        let loud = [20_000i16; FRAME * 2];
        let quiet = [1_000i16; FRAME * 2];
        let mixed = mix(&[(1, &loud), (2, &quiet)]);
        assert!((mixed[0] - 21_000.0 / 32768.0).abs() < 1e-4);
        let clipped = mix(&[(1, &loud), (2, &loud)]);
        assert_eq!(clipped[5], 1.0);
        assert_eq!(mix(&[]).iter().copied().fold(0.0, f32::max), 0.0);
    }

    #[test]
    fn the_gate_opens_on_speech_and_holds_a_while() {
        let mut gate = Gate::default();
        assert!(!gate.hear(-70.0), "silence keeps it closed");
        assert!(gate.hear(-20.0));
        for _ in 0..GATE_HOLD {
            assert!(gate.hear(-70.0), "held after the last word");
        }
        assert!(!gate.hear(-70.0), "and closed after");
    }

    /// A tick hands the page the mix while it listens, never while deafened,
    /// and drops frames rather than queue past a slow socket.
    #[tokio::test]
    async fn the_call_reaches_the_page_that_took_the_sound() {
        let bridge = Bridge::default();
        let (out, mut frames) = mpsc::channel(DOWN_QUEUE);
        let voice = tone(440.0, 0.3, FRAME * 2)
            .iter()
            .map(|s| (s * 32767.0) as i16)
            .collect::<Vec<_>>();
        bridge.tick(&[(7, &voice)]);
        assert!(frames.try_recv().is_err(), "nobody listens yet");
        assert_eq!(bridge.speaking(None), ["7"], "but the ring shows");
        bridge.take_down(1, Codec::Pcm, out).unwrap();
        bridge.tick(&[(7, &voice)]);
        assert_eq!(frames.try_recv().unwrap().len(), PCM_FRAME * 2);
        bridge.deafened.store(true, Ordering::Relaxed);
        bridge.tick(&[(7, &voice)]);
        assert!(frames.try_recv().is_err(), "deafened");
        bridge.deafened.store(false, Ordering::Relaxed);
        for _ in 0..DOWN_QUEUE + 5 {
            bridge.tick(&[(7, &voice)]);
        }
        assert_eq!(bridge.dropped.load(Ordering::Relaxed), 5);
        bridge.drop_down(2);
        assert!(lock(&bridge.down).is_some(), "another socket can't drop it");
        bridge.drop_down(1);
        assert!(lock(&bridge.down).is_none());
    }

    #[test]
    fn the_microphone_goes_out_only_while_speaking_and_not_muted() {
        let bridge = Bridge::default();
        let (microphone, _input) = live_microphone();
        let talking = Arc::new(AtomicBool::new(false));
        let talk = {
            let talking = talking.clone();
            Box::new(move |on| talking.store(on, Ordering::Relaxed))
        };
        bridge.set_mic(Some(Mic {
            microphone,
            talk,
            gate: Gate::default(),
        }));
        bridge.microphone(&vec![0.0; FRAME]);
        assert!(!talking.load(Ordering::Relaxed), "silence sends nothing");
        bridge.microphone(&tone(440.0, 0.5, FRAME));
        assert_eq!(bridge.speaking(Some("9")), ["9"]);
        assert!(talking.load(Ordering::Relaxed), "speech opens the track");
        bridge.muted.store(true, Ordering::Relaxed);
        bridge.microphone(&tone(440.0, 0.5, FRAME));
        assert!(bridge.speaking(Some("9")).is_empty(), "muted shows no ring");
        assert!(!talking.load(Ordering::Relaxed), "and stops the track");
    }
}
