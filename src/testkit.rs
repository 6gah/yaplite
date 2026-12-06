//! A stand-in for Discord, for the tests of the web side.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use anyhow::{Result, bail};
use tokio::sync::{broadcast, watch};
use yapfast_discord::{
    marked::{ChannelMarks, MarkedServer, ServerMarks},
    message::{Message, Page},
    profile::Profile,
    ready::{Access, Category, Channel, Server},
    service::{Conversation, Live, Snapshot, Status},
};

use crate::backend::Backend;

fn channel(id: &str, name: &str, position: i64, parent: Option<&str>) -> Channel {
    Channel {
        id: id.into(),
        name: name.into(),
        position,
        parent: parent.map(str::to_owned),
        ..Channel::default()
    }
}

/// A server with a hidden, a locked and a forum channel, and two
/// categories listed out of order.
pub fn sample() -> Snapshot {
    let mut forum = channel("14", "forum", 9, None);
    forum.forum = Some(Box::default());
    let mut general = channel("12", "general", 0, Some("c1"));
    general.topic = Some("Plans in <#12> with <:wave:5> and **bold**".into());
    let server = Server {
        id: "1".into(),
        name: "Server".into(),
        text_channels: vec![
            channel("11", "rules", 1, Some("c2")),
            general,
            channel("13", "secret", 0, Some("c1")),
            forum,
            channel("15", "welcome", 0, None),
            channel("16", "announcements", 2, Some("c2")),
        ],
        categories: Arc::new(HashMap::from([
            (
                "c1".to_owned(),
                Category {
                    name: "Chat".into(),
                    position: 1,
                    ..Category::default()
                },
            ),
            (
                "c2".to_owned(),
                Category {
                    name: "Info".into(),
                    position: 0,
                    ..Category::default()
                },
            ),
        ])),
        ..Server::default()
    };
    let marked = MarkedServer::marked(server, ServerMarks::default(), |channel| {
        let mut marks = ChannelMarks::default();
        match channel.id.as_str() {
            "13" => marks.access = Access::Hidden,
            "16" => marks.access = Access::Locked,
            "12" => {
                marks.unread = true;
                marks.mentions = 2;
                marks.last_read = 1_480_000_000_000_000_010;
            }
            _ => {}
        }
        marks
    });
    let dm = Conversation {
        id: "21".into(),
        name: "Bob".into(),
        unread: true,
        mentions: 1,
        last_read: 1_480_000_000_000_000_005,
        ..Conversation::default()
    };
    let spam = Conversation {
        id: "22".into(),
        name: "Spammer".into(),
        spam: true,
        ..Conversation::default()
    };
    Snapshot {
        status: Status::Online,
        user_id: Some("9".into()),
        servers: vec![marked],
        conversations: vec![Arc::new(dm), Arc::new(spam)],
        ..Snapshot::default()
    }
}

/// The same account with `premium_type` Nitro (2 is Nitro, 0 none).
pub fn with_premium(mut snapshot: Snapshot, premium: u8) -> Snapshot {
    snapshot.account = serde_json::from_value(serde_json::json!({
        "name": "Alice", "avatar": "", "premium_type": premium,
    }))
    .ok();
    snapshot
}

/// The sample with permissions known: everyone may read, see and send, and
/// nothing more, so no new reaction, no file and no @everyone; `extra` is
/// added to that.
pub fn limited(mut snapshot: Snapshot, extra: u64) -> Snapshot {
    use yapfast_discord::ready::permission::{READ_MESSAGE_HISTORY, SEND_MESSAGES, VIEW_CHANNEL};
    let server = Arc::make_mut(&mut snapshot.servers[0].server);
    server.roles = Arc::new(HashMap::from([(
        "1".to_owned(),
        VIEW_CHANNEL | SEND_MESSAGES | READ_MESSAGE_HISTORY | extra,
    )]));
    snapshot
}

#[derive(Default)]
struct Calls {
    sent: Vec<(String, String, String, Option<String>)>,
    focused: Vec<(String, String)>,
    read: Vec<(String, String)>,
    profiles: Vec<(String, String)>,
    pictures: Vec<String>,
    limits: Vec<usize>,
    /// The names and sizes of the files of each send that had any.
    uploads: Vec<Vec<(String, usize)>>,
    reacted: Vec<(String, String, String, bool)>,
    edited: Vec<(String, String, String)>,
    deleted: Vec<(String, String)>,
    typed: Vec<String>,
    searched: Vec<(String, String)>,
    stickers: Vec<(String, String, String, Option<String>)>,
    pack_asks: usize,
}

#[derive(Clone)]
pub struct FakeBackend {
    snapshot: Arc<watch::Sender<Arc<Snapshot>>>,
    live: broadcast::Sender<Live>,
    history: Arc<Mutex<HashMap<String, Vec<Message>>>>,
    calls: Arc<Mutex<Calls>>,
    fail_sends: Arc<Mutex<bool>>,
}

pub fn message(id: u64, channel: &str, author: &str, text: &str) -> Message {
    Message {
        // A snowflake with a plausible time: 2026.
        id: (1_480_000_000_000_000_000 + id).to_string(),
        channel_id: channel.into(),
        author_id: "7".into(),
        author: author.into(),
        content: text.into(),
        ..Message::default()
    }
}

impl FakeBackend {
    pub fn new(snapshot: Snapshot) -> Self {
        Self {
            snapshot: Arc::new(watch::channel(Arc::new(snapshot)).0),
            live: broadcast::channel(64).0,
            history: Arc::default(),
            calls: Arc::default(),
            fail_sends: Arc::default(),
        }
    }

    pub fn set_history(&self, channel: &str, messages: Vec<Message>) {
        self.history
            .lock()
            .unwrap()
            .insert(channel.into(), messages);
    }

    pub fn change(&self, snapshot: Snapshot) {
        self.snapshot.send_replace(Arc::new(snapshot));
    }

    pub fn emit(&self, live: Live) {
        let _ = self.live.send(live);
    }

    pub fn fail_sends(&self) {
        *self.fail_sends.lock().unwrap() = true;
    }

    pub fn sent(&self) -> Vec<(String, String, String, Option<String>)> {
        self.calls.lock().unwrap().sent.clone()
    }

    pub fn focused(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().focused.clone()
    }

    pub fn profile_calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().profiles.clone()
    }

    pub fn picture_calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().pictures.clone()
    }

    pub fn picture_limits(&self) -> Vec<usize> {
        self.calls.lock().unwrap().limits.clone()
    }

    pub fn read_calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().read.clone()
    }

    pub fn uploads(&self) -> Vec<Vec<(String, usize)>> {
        self.calls.lock().unwrap().uploads.clone()
    }

    /// Channel, message, emoji and whether it was added.
    pub fn reacted(&self) -> Vec<(String, String, String, bool)> {
        self.calls.lock().unwrap().reacted.clone()
    }

    pub fn edited(&self) -> Vec<(String, String, String)> {
        self.calls.lock().unwrap().edited.clone()
    }

    pub fn deleted(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().deleted.clone()
    }

    pub fn typed(&self) -> Vec<String> {
        self.calls.lock().unwrap().typed.clone()
    }

    /// Guild, channel, sticker and reply of each sticker sent.
    pub fn stickers_sent(&self) -> Vec<(String, String, String, Option<String>)> {
        self.calls.lock().unwrap().stickers.clone()
    }

    /// How many times Discord's sticker packs were asked for.
    pub fn pack_asks(&self) -> usize {
        self.calls.lock().unwrap().pack_asks
    }

    pub fn searched(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().searched.clone()
    }

    /// The message with `id` in `channel`'s history, as it stands now.
    pub fn stored(&self, channel: &str, id: &str) -> Option<Message> {
        self.history
            .lock()
            .unwrap()
            .get(channel)?
            .iter()
            .find(|message| message.id == id)
            .cloned()
    }
}

/// This account's id in [`sample`].
const ME: &str = "9";

impl Backend for FakeBackend {
    fn snap(&self) -> Arc<Snapshot> {
        self.snapshot.borrow().clone()
    }

    fn watch(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshot.subscribe()
    }

    fn events(&self) -> broadcast::Receiver<Live> {
        self.live.subscribe()
    }

    async fn page(&self, _guild: &str, channel: &str, before: Option<&str>) -> Result<Page> {
        let all = self
            .history
            .lock()
            .unwrap()
            .get(channel)
            .cloned()
            .unwrap_or_default();
        let mut older: Vec<Message> = all
            .into_iter()
            .filter(|message| before.is_none_or(|before| message.id.as_str() < before))
            .collect();
        older.sort_by(|a, b| a.id.cmp(&b.id));
        let start = older.len().saturating_sub(50);
        let full = older.len() > 50;
        let messages = older.split_off(start);
        Ok(Page {
            oldest: messages.first().and_then(|message| message.id.parse().ok()),
            messages,
            full,
            newest: false,
        })
    }

    async fn post(
        &self,
        guild: &str,
        channel: &str,
        content: &str,
        reply: Option<&str>,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<Message> {
        if *self.fail_sends.lock().unwrap() {
            bail!("Missing Permissions");
        }
        let mut calls = self.calls.lock().unwrap();
        calls.sent.push((
            guild.into(),
            channel.into(),
            content.into(),
            reply.map(str::to_owned),
        ));
        if !files.is_empty() {
            calls
                .uploads
                .push(files.iter().map(|(n, d)| (n.clone(), d.len())).collect());
        }
        drop(calls);
        Ok(Message {
            author_id: "9".into(),
            author: "Alice".into(),
            ..message(900, channel, "Alice", content)
        })
    }

    async fn react(&self, channel: &str, id: &str, emoji: &str, add: bool) -> Result<()> {
        if *self.fail_sends.lock().unwrap() {
            bail!("Missing Permissions");
        }
        self.calls
            .lock()
            .unwrap()
            .reacted
            .push((channel.into(), id.into(), emoji.into(), add));
        Ok(())
    }

    async fn edit(&self, channel: &str, id: &str, content: &str) -> Result<Message> {
        if *self.fail_sends.lock().unwrap() {
            bail!("Missing Permissions");
        }
        let mut history = self.history.lock().unwrap();
        let Some(message) = history
            .get_mut(channel)
            .and_then(|all| all.iter_mut().find(|message| message.id == id))
        else {
            bail!("Unknown Message");
        };
        // Discord's own answer to an edit of someone else's message.
        if message.author_id != ME {
            bail!("Cannot edit a message authored by another user");
        }
        content.clone_into(&mut message.content);
        message.edited = true;
        let edited = message.clone();
        drop(history);
        self.calls
            .lock()
            .unwrap()
            .edited
            .push((channel.into(), id.into(), content.into()));
        Ok(edited)
    }

    async fn delete(&self, channel: &str, id: &str) -> Result<()> {
        if *self.fail_sends.lock().unwrap() {
            bail!("Missing Permissions");
        }
        let mut history = self.history.lock().unwrap();
        if let Some(all) = history.get_mut(channel) {
            if all
                .iter()
                .any(|message| message.id == id && message.author_id != ME)
            {
                bail!("Missing Permissions");
            }
            all.retain(|message| message.id != id);
        }
        drop(history);
        self.calls
            .lock()
            .unwrap()
            .deleted
            .push((channel.into(), id.into()));
        Ok(())
    }

    async fn typing(&self, channel: &str) -> Result<()> {
        self.calls.lock().unwrap().typed.push(channel.into());
        Ok(())
    }

    async fn find_members(&self, guild: &str, query: &str) -> Result<Vec<String>> {
        self.calls
            .lock()
            .unwrap()
            .searched
            .push((guild.into(), query.into()));
        let query = query.to_lowercase();
        Ok([("7", "bob"), ("8", "bobby"), ("10", "carol")]
            .into_iter()
            .filter(|(_, name)| name.starts_with(&query))
            .map(|(id, _)| id.to_owned())
            .collect())
    }

    async fn sticker_packs(&self) -> Result<Vec<yapfast_discord::stickers::Collection>> {
        self.calls.lock().unwrap().pack_asks += 1;
        let sticker = |id: &str, name: &str, format| yapfast_discord::stickers::Sticker {
            id: id.into(),
            name: name.into(),
            format,
            ..Default::default()
        };
        Ok(vec![yapfast_discord::stickers::Collection {
            id: "500".into(),
            name: "Wumpus".into(),
            stickers: vec![sticker("510", "Wave", 1), sticker("511", "Puff", 3)],
            cover: "510".into(),
        }])
    }

    async fn send_sticker(
        &self,
        guild: &str,
        channel: &str,
        id: &str,
        reply: Option<&str>,
    ) -> Result<()> {
        if *self.fail_sends.lock().unwrap() {
            bail!("Missing Permissions");
        }
        self.calls.lock().unwrap().stickers.push((
            guild.into(),
            channel.into(),
            id.into(),
            reply.map(str::to_owned),
        ));
        Ok(())
    }

    async fn profile(&self, guild: &str, user: &str) -> Result<Profile> {
        self.calls
            .lock()
            .unwrap()
            .profiles
            .push((guild.into(), user.into()));
        if user == "404" {
            bail!("Unknown User");
        }
        Ok(Profile {
            user_id: user.into(),
            name: "Bobby".into(),
            username: "bob".into(),
            avatar: "https://cdn.discordapp.com/avatars/7/a.png?size=128".into(),
            bio: Some("hello **there**".into()),
            roles: vec!["10".into()],
            joined: Some(1_600_000_000_000),
            created: 1_500_000_000_000,
            ..Profile::default()
        })
    }

    async fn picture(&self, url: &str, limit: usize) -> Result<Vec<u8>> {
        {
            let mut calls = self.calls.lock().unwrap();
            calls.pictures.push(url.into());
            calls.limits.push(limit);
        }
        match url {
            // A CDN that sends more than it was allowed: the backend's own check.
            u if u.contains("/huge") => {
                let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
                data.resize(limit + 1, 0);
                Ok(data)
            }
            u if u.contains("/missing") => bail!("not found"),
            u if u.contains("/evil") => Ok(b"<script>alert(1)</script>".to_vec()),
            _ => Ok(b"\x89PNG\r\n\x1a\nfake".to_vec()),
        }
    }

    fn focus(&self, guild: &str, channel: &str) {
        self.calls
            .lock()
            .unwrap()
            .focused
            .push((guild.into(), channel.into()));
    }

    fn read(&self, guild: &str, channel: &str) {
        self.calls
            .lock()
            .unwrap()
            .read
            .push((guild.into(), channel.into()));
    }

    async fn set_presence(&self, status: &str, text: &str) -> Result<()> {
        if text == "refuse" {
            bail!("Discord refused that");
        }
        self.snapshot.send_modify(|snapshot| {
            let mut next = (**snapshot).clone();
            next.presence = status.to_owned();
            next.custom_status =
                (!text.is_empty()).then(|| yapfast_discord::settings::CustomStatus {
                    text: text.to_owned(),
                    emoji_name: None,
                    emoji_id: None,
                    expires_at_ms: None,
                });
            *snapshot = Arc::new(next);
        });
        Ok(())
    }
}
