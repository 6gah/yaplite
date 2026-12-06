//! The servers, channels and DMs the page shows, from the account's
//! snapshot: only what this account may see, text only.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use serde::Serialize;
use yapfast_discord::{
    marked::{ChannelMarks, MarkedChannel, MarkedServer},
    ready::{Access, Channel, PRIVATE},
    service::{Snapshot, Status},
};

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Me {
    pub id: String,
    pub name: String,
    /// The largest file this account may send in a DM, in bytes.
    pub upload_limit: u64,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct GuildOut {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub unread: bool,
    pub mentions: u64,
    pub muted: bool,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct DmOut {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    pub group: bool,
    pub unread: bool,
    pub mentions: u64,
    pub muted: bool,
    /// A message request, not yet accepted in Discord.
    pub request: bool,
    /// A call is going on here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub call: bool,
    /// Discord is ringing this account for it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ring: bool,
    /// The last message read here, for the page's "new" line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_read: Option<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct ChannelOut {
    pub id: String,
    pub name: String,
    pub category: Option<String>,
    pub topic: Option<String>,
    pub unread: bool,
    pub mentions: u64,
    pub muted: bool,
    pub can_send: bool,
    /// `none` or `existing` when this account may not add a reaction of its
    /// own here, or only to those already there; left out when it may.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub react: Option<&'static str>,
    /// This account may not attach files here; left out when it may.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_attach: bool,
    /// The last message read here, for the page's "new" line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_read: Option<String>,
    /// A voice channel (with calls built in): `can_send` says whether this
    /// account may join it, and `people` who is in it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub voice: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<InVoice>,
}

/// Someone in a voice channel, as the sidebar shows them under it.
#[derive(Serialize, Debug, PartialEq, Eq, Hash)]
pub struct InVoice {
    pub id: String,
    pub name: String,
    pub avatar: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deaf: bool,
}

impl From<&yapfast_discord::service::VoiceMember> for InVoice {
    fn from(person: &yapfast_discord::service::VoiceMember) -> Self {
        Self {
            id: person.user_id.clone(),
            name: person.name.clone(),
            avatar: person.avatar.clone(),
            muted: person.muted,
            deaf: person.deafened,
        }
    }
}

/// Who is in voice channel `channel`, in Discord's order (by name).
pub fn in_voice(snapshot: &Snapshot, channel: &str) -> Vec<InVoice> {
    snapshot
        .voice
        .get(channel)
        .map_or_else(Vec::new, |people| people.iter().map(InVoice::from).collect())
}

/// Whom Discord is ringing for the DM call in `channel`, apart from those
/// already in it.
pub fn ringing(snapshot: &Snapshot, channel: &str) -> Vec<InVoice> {
    snapshot
        .conversations
        .iter()
        .find(|found| found.id == channel)
        .map_or_else(Vec::new, |found| {
            found
                .ringing
                .iter()
                .filter(|person| {
                    !snapshot
                        .voice
                        .get(channel)
                        .is_some_and(|here| here.iter().any(|in_call| in_call.user_id == person.user_id))
                })
                .map(InVoice::from)
                .collect()
        })
}

/// A voice channel a person may see and join: not hidden, not a stage.
fn voice_listed(channel: &MarkedChannel<'_>) -> bool {
    channel.marks.access != Access::Hidden && !channel.channel.obfuscated && !channel.channel.stage
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Lists {
    pub status: &'static str,
    pub me: Option<Me>,
    pub guilds: Vec<GuildOut>,
    pub dms: Vec<DmOut>,
    /// The call this server holds, `{guild, channel}`, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<serde_json::Value>,
    /// This server joins calls, DMs' too: the page shows the call button.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dmcall: bool,
}

pub fn status(snapshot: &Snapshot) -> &'static str {
    match snapshot.status {
        Status::Connecting => "connecting",
        Status::Online => "online",
        Status::Offline(_) => "offline",
    }
}

/// A text channel a person reads: not hidden from this account, and not one
/// that holds posts or a stage's talk.
fn readable(channel: &MarkedChannel<'_>) -> bool {
    channel.marks.access != Access::Hidden
        && !channel.channel.obfuscated
        && channel.channel.forum.is_none()
        && !channel.channel.media
        && !channel.channel.stage
}

fn can_send(server: &MarkedServer, marks: &ChannelMarks) -> bool {
    marks.access == Access::Join && !server.marks.pending
}

pub fn lists(snapshot: &Snapshot) -> Lists {
    let me = snapshot.user_id.as_ref().map(|id| Me {
        id: id.clone(),
        name: snapshot
            .account
            .as_ref()
            .map(|account| account.name.clone())
            .unwrap_or_default(),
        upload_limit: upload_limit(snapshot, None),
    });
    let guilds = snapshot
        .servers
        .iter()
        .map(|server| {
            let (mut unread, mut mentions) = (false, 0);
            for channel in server.text_channels().filter(readable) {
                if !channel.marks.muted {
                    unread |= channel.marks.unread;
                }
                mentions += channel.marks.mentions;
            }
            GuildOut {
                id: server.server.id.clone(),
                name: server.server.name.clone(),
                icon: server.server.icon.clone(),
                unread: unread && !server.marks.muted,
                mentions,
                muted: server.marks.muted,
            }
        })
        .collect();
    let dms = snapshot
        .conversations
        .iter()
        .filter(|conversation| !conversation.spam)
        .map(|conversation| DmOut {
            id: conversation.id.clone(),
            name: conversation.name.clone(),
            avatar: conversation.avatar.clone(),
            group: conversation.group,
            unread: conversation.unread,
            mentions: conversation.mentions,
            muted: conversation.muted,
            request: conversation.request,
            call: conversation.call,
            ring: snapshot.user_id.as_ref().is_some_and(|me| {
                conversation.ringing.iter().any(|person| &person.user_id == me)
            }),
            last_read: snowflake(conversation.last_read),
        })
        .collect();
    Lists {
        status: status(snapshot),
        me,
        guilds,
        dms,
        call: None,
        dmcall: false,
    }
}

/// The largest file this account may send, in bytes, with the boosts of the
/// server it is sent in.
pub fn upload_limit(snapshot: &Snapshot, tier: Option<u8>) -> u64 {
    let premium = snapshot
        .account
        .as_ref()
        .map_or(0, |account| account.premium_type);
    yapfast_discord::api::upload_limit(premium, tier)
}

/// What this account may do with reactions in a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reacts {
    Any,
    /// Only to reactions already there.
    Existing,
    None,
}

impl Reacts {
    fn word(self) -> Option<&'static str> {
        match self {
            Reacts::Any => None,
            Reacts::Existing => Some("existing"),
            Reacts::None => Some("none"),
        }
    }
}

/// What reacting may do in a server's channel, as Discord's client decides
/// apart from sending (Yapfast's rule): nothing while timed out, unless the
/// owner or an administrator, or without Read Message History; any reaction
/// with Add Reactions; else only adding to those already there.
fn reacts(server: &MarkedServer, channel: &Channel, me: &str) -> Reacts {
    use yapfast_discord::ready::permission::{ADD_REACTIONS, ALL, READ_MESSAGE_HISTORY};
    if server.roles.is_empty() {
        return Reacts::Any;
    }
    let permissions = server.channel_permissions(channel, me, &server.marks.roles);
    if server.my_timeout.is_some() && permissions != ALL || permissions & READ_MESSAGE_HISTORY == 0
    {
        Reacts::None
    } else if permissions & ADD_REACTIONS != 0 {
        Reacts::Any
    } else {
        Reacts::Existing
    }
}

fn snowflake(id: u64) -> Option<String> {
    (id != 0).then(|| id.to_string())
}

/// The readable text channels of server `id`, in Discord's order: those in
/// no category first, then each category's, by position.
pub fn channels(snapshot: &Snapshot, id: &str) -> Option<Vec<ChannelOut>> {
    let server = snapshot
        .servers
        .iter()
        .find(|server| server.server.id == id)?;
    let category_position = |parent: &Option<String>| {
        parent
            .as_ref()
            .and_then(|parent| server.server.categories.get(parent))
            .map_or(-1, |category| category.position)
    };
    let names = snapshot.names.read();
    let me = snapshot.user_id.as_deref().unwrap_or_default();
    let mut channels: Vec<(bool, MarkedChannel<'_>)> = server
        .text_channels()
        .filter(readable)
        .map(|channel| (false, channel))
        .collect();
    if cfg!(feature = "calls") {
        channels.extend(
            server
                .voice_channels()
                .filter(voice_listed)
                .map(|channel| (true, channel)),
        );
    }
    // Text before voice within a category, as Discord lists them.
    channels.sort_by(|(a_voice, a), (b_voice, b)| {
        let key = |voice: bool, c: &MarkedChannel<'_>| {
            (
                category_position(&c.channel.parent),
                c.channel.parent.clone(),
                voice,
                c.channel.position,
                c.channel.id.clone(),
            )
        };
        key(*a_voice, a).cmp(&key(*b_voice, b))
    });
    Some(
        channels
            .into_iter()
            .map(|(voice, channel)| ChannelOut {
                id: channel.channel.id.clone(),
                name: channel.channel.name.clone(),
                category: channel
                    .channel
                    .parent
                    .as_ref()
                    .and_then(|parent| server.server.categories.get(parent))
                    .map(|category| category.name.clone()),
                // Discord's markup, with its mentions and emoji as names.
                topic: channel
                    .channel
                    .topic
                    .as_deref()
                    .map(|topic| names.render(Some(&server.server), topic)),
                // A voice channel's own chat isn't opened here.
                unread: !voice && channel.marks.unread && !channel.marks.muted,
                mentions: if voice { 0 } else { channel.marks.mentions },
                muted: channel.marks.muted,
                can_send: can_send(server, &channel.marks),
                react: reacts(server, channel.channel, me).word(),
                no_attach: !server.may_attach(channel.channel, me, &server.marks.roles),
                last_read: snowflake(channel.marks.last_read),
                voice,
                people: if voice {
                    in_voice(snapshot, &channel.channel.id)
                } else {
                    Vec::new()
                },
            })
            .collect(),
    )
}

/// Where a channel is: its server (or [`PRIVATE`] for a DM), its name, and
/// whether this account may write there.
#[derive(Debug, PartialEq, Eq)]
pub struct Place {
    pub guild: String,
    pub name: String,
    pub can_send: bool,
    pub reacts: Reacts,
    pub attach: bool,
    /// May mention @everyone and every role here.
    pub everyone: bool,
    /// The largest file this account may send here, in bytes.
    pub upload_limit: u64,
}

/// The place of a channel this account can see, none for any other.
pub fn locate(snapshot: &Snapshot, channel: &str) -> Option<Place> {
    if let Some(conversation) = snapshot
        .conversations
        .iter()
        .find(|conversation| conversation.id == channel)
    {
        return Some(Place {
            guild: PRIVATE.to_owned(),
            name: conversation.name.clone(),
            can_send: true,
            reacts: Reacts::Any,
            attach: true,
            everyone: false,
            upload_limit: upload_limit(snapshot, None),
        });
    }
    snapshot.servers.iter().find_map(|server| {
        let found = server
            .text_channels()
            .find(|candidate| candidate.channel.id == channel)?;
        let me = snapshot.user_id.as_deref().unwrap_or_default();
        let roles = &server.marks.roles;
        readable(&found).then(|| Place {
            guild: server.server.id.clone(),
            name: found.channel.name.clone(),
            can_send: can_send(server, &found.marks),
            reacts: reacts(server, found.channel, me),
            attach: server.may_attach(found.channel, me, roles),
            everyone: server.may_mention_everyone(found.channel, me, roles),
            upload_limit: upload_limit(snapshot, Some(server.premium_tier)),
        })
    })
}

/// A number that changes whenever anything the lists show changes, including
/// each channel's unread marks, so the page refetches only then.
pub fn digest(snapshot: &Snapshot) -> u64 {
    let mut hasher = DefaultHasher::new();
    serde_json::to_string(&lists(snapshot))
        .unwrap_or_default()
        .hash(&mut hasher);
    for server in &snapshot.servers {
        for channel in server.text_channels().filter(readable) {
            (
                &channel.channel.id,
                &channel.channel.name,
                channel.marks.unread,
                channel.marks.mentions,
                channel.marks.muted,
                channel.marks.access == Access::Join,
                channel.marks.last_read,
            )
                .hash(&mut hasher);
        }
        // Who is in voice, and whether this account may join.
        if cfg!(feature = "calls") {
            for channel in server.voice_channels().filter(voice_listed) {
                (
                    &channel.channel.id,
                    &channel.channel.name,
                    channel.marks.access == Access::Join,
                )
                    .hash(&mut hasher);
                in_voice(snapshot, &channel.channel.id).hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    use crate::testkit::sample;

    #[test]
    fn lists_servers_and_dms_without_spam() {
        let lists = lists(&sample());
        assert_eq!(lists.status, "online");
        assert_eq!(lists.guilds.len(), 1);
        assert!(lists.guilds[0].unread);
        assert_eq!(lists.guilds[0].mentions, 2);
        assert_eq!(lists.dms.len(), 1, "a spam request is left out");
        assert_eq!(lists.dms[0].name, "Bob");
        assert_eq!(
            lists.dms[0].last_read.as_deref(),
            Some("1480000000000000005")
        );
        assert_eq!(lists.me.unwrap().id, "9");
    }

    #[test]
    fn channels_keep_to_what_the_account_may_see_in_discords_order() {
        let channels = channels(&sample(), "1").unwrap();
        let names: Vec<_> = channels.iter().map(|c| c.name.as_str()).collect();
        // Uncategorised first, then Info (position 0), then Chat (position 1);
        // the hidden channel and the forum are gone.
        assert_eq!(names, ["welcome", "rules", "announcements", "general"]);
        assert_eq!(channels[2].category.as_deref(), Some("Info"));
        assert!(channels[0].can_send);
        assert!(!channels[2].can_send, "a locked channel is read only");
        assert!(channels[3].unread && channels[3].mentions == 2);
        assert_eq!(
            channels[3].last_read.as_deref(),
            Some("1480000000000000010")
        );
        assert_eq!(channels[0].last_read, None, "never read is no id");
        assert_eq!(
            channels[3].topic.as_deref(),
            Some("Plans in #general with :wave: and **bold**"),
            "the topic's mentions and emoji read as names"
        );
        assert!(super::channels(&sample(), "nope").is_none());
    }

    #[test]
    fn locates_only_visible_channels() {
        let snapshot = sample();
        let general = locate(&snapshot, "12").unwrap();
        assert_eq!(
            (general.guild.as_str(), general.name.as_str()),
            ("1", "general")
        );
        assert!(general.can_send);
        assert!(locate(&snapshot, "13").is_none(), "hidden");
        assert!(locate(&snapshot, "14").is_none(), "a forum");
        assert!(locate(&snapshot, "999").is_none());
        let dm = locate(&snapshot, "21").unwrap();
        assert_eq!(dm.guild, "@me");
        assert!(!locate(&snapshot, "16").unwrap().can_send);
    }

    /// With calls built in, voice channels list after the text channels of
    /// their category, with who is in them, and the digest follows them.
    #[cfg(feature = "calls")]
    #[test]
    fn voice_channels_list_who_is_in_them() {
        use yapfast_discord::service::VoiceMember;
        let mut snapshot = sample();
        let server = Arc::make_mut(&mut snapshot.servers[0].server);
        let mut lounge = Channel {
            id: "17".into(),
            name: "Lounge".into(),
            parent: Some("c1".into()),
            ..Channel::default()
        };
        lounge.position = -5;
        let mut stage = Channel {
            id: "18".into(),
            name: "Stage".into(),
            ..Channel::default()
        };
        stage.stage = true;
        server.voice_channels = vec![lounge, stage];
        let marks = (*snapshot.servers[0].marks).clone();
        snapshot.servers[0] =
            MarkedServer::marked((*snapshot.servers[0].server).clone(), marks, |channel| {
                let mut marks = ChannelMarks::default();
                if channel.id == "13" {
                    marks.access = Access::Hidden;
                }
                marks
            });
        let before = digest(&snapshot);
        let bob = VoiceMember {
            user_id: "2".into(),
            name: "Bob".into(),
            avatar: "https://cdn.discordapp.com/avatars/2/b.png".into(),
            muted: true,
            deafened: false,
            server_muted: false,
            speaking_blocked: false,
            server_deafened: false,
            streaming: false,
            video: false,
            elsewhere: false,
            joined: None,
            style: None,
            tag: None,
        };
        snapshot.voice.insert("17".into(), vec![bob]);
        assert_ne!(
            before,
            digest(&snapshot),
            "who is in voice changes the digest"
        );
        let channels = channels(&snapshot, "1").unwrap();
        let names: Vec<_> = channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            ["welcome", "rules", "announcements", "general", "Lounge"],
            "no stage"
        );
        let lounge = &channels[4];
        assert!(lounge.voice && lounge.can_send && !lounge.unread);
        assert_eq!(lounge.people.len(), 1);
        let json = serde_json::to_value(lounge).unwrap();
        assert_eq!(
            json["people"][0],
            serde_json::json!({"id": "2", "name": "Bob", "avatar": "https://cdn.discordapp.com/avatars/2/b.png", "muted": true})
        );
        assert!(
            locate(&snapshot, "17").is_none(),
            "a voice channel has no history here"
        );
    }

    #[test]
    fn the_digest_follows_marks_the_lists_do_not_show() {
        let mut snapshot = sample();
        let before = digest(&snapshot);
        assert_eq!(before, digest(&snapshot));
        let server = &mut snapshot.servers[0];
        let mut marks = (*server.marks).clone();
        marks.channels[4].unread = true;
        server.marks = Arc::new(marks);
        assert_ne!(before, digest(&snapshot));
    }
}
