//! A message as the page gets it: text only. Mentions become names, custom
//! emoji become `:name:`, timestamps become dates; attachments, stickers and
//! embeds become plain labels and links.

use crate::people;
use serde::Serialize;
use yapfast_discord::{
    message::{Message, Reply, Shown, snowflake_ms},
    ready::PRIVATE,
    service::Snapshot,
};

#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub struct LinkOut {
    pub name: String,
    pub url: String,
    /// `image`, `video`, `audio`, `sticker` or `file`.
    pub kind: &'static str,
    pub size: Option<u64>,
    /// For a picture or a video: the media proxy's address of a still of
    /// it, which the page asks `/img` for at the size it shows.
    pub preview: Option<String>,
    /// Its width and height, when Discord says.
    pub dims: Option<(u32, u32)>,
    pub spoiler: bool,
    pub animated: bool,
    /// Its alt text.
    pub alt: Option<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub struct EmbedOut {
    pub provider: Option<String>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub text: Option<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub struct ReactionOut {
    /// What the page shows for it: the emoji, or `:name:`.
    pub emoji: String,
    /// What Discord's API names it by: the emoji, or `name:id`.
    pub api: String,
    pub count: usize,
    pub me: bool,
}

#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub struct ReplyOut {
    pub id: String,
    pub author: String,
    pub text: String,
    pub deleted: bool,
}

#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub struct MessageOut {
    pub id: String,
    pub channel: String,
    pub author_id: String,
    pub author: String,
    /// The address of their avatar in this server, which `/img` fetches.
    pub avatar: String,
    /// The colour of their name here, from their roles.
    pub color: Option<u32>,
    pub bot: bool,
    pub mine: bool,
    /// When it was sent, in Unix milliseconds, from its snowflake.
    pub at: u64,
    pub edited: bool,
    /// This account may change its text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
    /// This account may delete it, as its author.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deletable: bool,
    pub text: String,
    /// Its text as Discord holds it, with mentions as `<@id>`, for editing:
    /// only when this account may edit it and the text differs from `text`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    /// A join, a pin or a call, which the page shows instead of text.
    pub system: Option<String>,
    pub forwarded: bool,
    pub reply: Option<ReplyOut>,
    pub files: Vec<LinkOut>,
    pub embeds: Vec<EmbedOut>,
    pub reactions: Vec<ReactionOut>,
}

/// The longest quote of a reply the page shows, in characters.
const QUOTE: usize = 140;

fn shorten(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= QUOTE {
        return flat;
    }
    let mut short: String = flat.chars().take(QUOTE).collect();
    short.push_str("...");
    short
}

/// Custom emoji in `content` as `U+E000 a:name:id U+E001` (`a` is `-` when
/// still), so the page can draw them: `Names::render` would leave only
/// `:name:`. Private-use characters already in the text are dropped.
fn keep_emoji(content: &str) -> String {
    let content: String = content
        .chars()
        .filter(|c| !matches!(c, '\u{E000}' | '\u{E001}'))
        .collect();
    let mut out = String::with_capacity(content.len());
    let mut rest = content.as_str();
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let tag = rest.find('>').map(|end| &rest[1..end]);
        let emoji = tag.and_then(|tag| {
            let (animated, tail) = match tag.strip_prefix("a:") {
                Some(tail) => ('a', tail),
                None => ('-', tag.strip_prefix(':')?),
            };
            let (name, id) = tail.split_once(':')?;
            let named =
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            let ided = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
            (named && ided).then(|| format!("\u{E000}{animated}:{name}:{id}\u{E001}"))
        });
        match (emoji, tag) {
            (Some(emoji), Some(tag)) => {
                out.push_str(&emoji);
                rest = &rest[tag.len() + 2..];
            }
            _ => {
                out.push('<');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn message(snapshot: &Snapshot, guild: &str, message: &Message) -> MessageOut {
    let color = people::name_color(snapshot, guild, &message.author_id);
    let names = snapshot.names.read();
    let server = people::server(snapshot, guild);
    let author = names
        .name(guild, &message.author_id)
        .unwrap_or(&message.author)
        .to_owned();
    let reply = message.reply.as_ref().map(|reply| match reply {
        Reply::Message {
            id,
            author_id,
            author,
            content,
        } => ReplyOut {
            id: id.clone(),
            author: names.name(guild, author_id).unwrap_or(author).to_owned(),
            text: shorten(&names.render(server, &keep_emoji(content))),
            deleted: false,
        },
        Reply::Deleted => ReplyOut {
            id: String::new(),
            author: String::new(),
            text: "Original message was deleted".into(),
            deleted: true,
        },
        Reply::Unknown { id } => ReplyOut {
            id: id.clone(),
            author: String::new(),
            text: "Original message not loaded".into(),
            deleted: false,
        },
    });
    let files = message
        .attachments
        .iter()
        .map(|attachment| {
            let kind = if attachment.shown == Shown::Sticker {
                "sticker"
            } else if attachment.image {
                "image"
            } else if attachment.audio {
                "audio"
            } else if attachment.video_url.is_some() {
                "video"
            } else {
                "file"
            };
            LinkOut {
                name: attachment.name.clone(),
                url: attachment.url.to_string(),
                kind,
                size: attachment.size,
                preview: matches!(kind, "image" | "video" | "sticker")
                    .then(|| attachment.preview_url.clone())
                    .flatten(),
                dims: attachment.dimensions,
                spoiler: attachment.spoiler,
                animated: attachment.animated,
                alt: attachment.description.clone(),
            }
        })
        .collect();
    let embeds = message
        .embeds
        .iter()
        .map(|embed| EmbedOut {
            provider: embed.provider.clone(),
            title: embed.title.clone().or_else(|| embed.author.clone()),
            url: embed.url.clone(),
            text: embed
                .description
                .as_deref()
                .map(|text| names.render(server, &keep_emoji(text))),
        })
        .collect();
    let reactions = message
        .reactions
        .iter()
        .map(|reaction| ReactionOut {
            emoji: reaction.key.clone(),
            api: reaction.emoji.clone(),
            count: reaction.count,
            me: reaction.me,
        })
        .collect();
    let mut text = names.render(server, &keep_emoji(&message.content));
    if let Some(poll) = &message.poll {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str("[poll] ");
        text.push_str(&poll.question);
    }
    let mine = snapshot.user_id.as_deref() == Some(&message.author_id);
    let editable = mine && message.editable;
    let raw = (editable && message.content != text).then(|| message.content.clone());
    MessageOut {
        id: message.id.clone(),
        channel: message.channel_id.clone(),
        author_id: message.author_id.clone(),
        author,
        avatar: names.avatar((guild != PRIVATE).then_some(guild), &message.author_id),
        color,
        bot: message.bot,
        mine,
        at: snowflake_ms(&message.id),
        edited: message.edited,
        editable,
        deletable: mine && !message.undeletable,
        text,
        raw,
        system: message.system.clone(),
        forwarded: message.forwarded,
        reply,
        files,
        embeds,
        reactions,
    }
}

/// Whether the page shows a message at all: not an app's private answer, nor
/// one still loading.
pub fn visible(message: &Message) -> bool {
    !message.ephemeral && !message.loading
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, RwLock};

    use serde_json::json;
    use yapfast_discord::{message::Names, service::SharedNames};

    use super::*;

    fn snapshot_with_names() -> Snapshot {
        let mut names = Names::default();
        names.learn_user(&json!({"id": "7", "username": "bob", "global_name": "Bob"}));
        Snapshot {
            user_id: Some("9".into()),
            names: SharedNames::new(Arc::new(RwLock::new(names))),
            ..Snapshot::default()
        }
    }

    fn base() -> Message {
        Message {
            id: "1400000000000000000".into(),
            channel_id: "5".into(),
            author_id: "7".into(),
            author: "bobby".into(),
            content: "hello <@7> in <#5> <:wave:123> <a:dance:456>".into(),
            ..Message::default()
        }
    }

    #[test]
    fn resolves_mentions_emoji_and_author_names() {
        let snapshot = snapshot_with_names();
        let out = message(&snapshot, "1", &base());
        assert_eq!(out.author, "Bob", "the known name beats the message's own");
        assert_eq!(
            out.text,
            "hello @Bob in #channel \u{E000}-:wave:123\u{E001} \u{E000}a:dance:456\u{E001}"
        );
        assert!(!out.mine);
        assert!(out.at > 1_700_000_000_000);
        let mine = Message {
            author_id: "9".into(),
            ..base()
        };
        assert!(message(&snapshot, "1", &mine).mine);
    }

    #[test]
    fn unknown_authors_keep_the_name_on_the_message() {
        let snapshot = Snapshot::default();
        let out = message(&snapshot, PRIVATE, &base());
        assert_eq!(out.author, "bobby");
        assert!(out.text.contains("@Discord user"));
    }

    #[test]
    fn replies_are_quoted_short_and_deleted_ones_say_so() {
        let snapshot = snapshot_with_names();
        let long = "word ".repeat(100);
        let reply = Message {
            reply: Some(Reply::Message {
                id: "3".into(),
                author_id: "7".into(),
                author: "bobby".into(),
                content: long,
            }),
            ..base()
        };
        let quote = message(&snapshot, "1", &reply).reply.unwrap();
        assert_eq!(quote.author, "Bob");
        assert!(quote.text.chars().count() <= QUOTE + 3 && quote.text.ends_with("..."));
        let gone = Message {
            reply: Some(Reply::Deleted),
            ..base()
        };
        assert!(message(&snapshot, "1", &gone).reply.unwrap().deleted);
    }

    #[test]
    fn files_and_stickers_become_labelled_links() {
        let snapshot = Snapshot::default();
        let attachment = |name: &str, shown| yapfast_discord::message::Attachment {
            name: name.into(),
            size: Some(12),
            url: format!("https://cdn.example/{name}").into(),
            image: false,
            dimensions: None,
            preview_url: None,
            view_url: None,
            still_url: None,
            video_url: None,
            audio: false,
            link_url: None,
            animated: false,
            shown,
            spoiler: false,
            description: None,
        };
        let mut photo = attachment("photo.png", Shown::Message);
        photo.image = true;
        photo.preview_url = Some(
            "https://media.discordapp.net/attachments/1/2/photo.png?width=550&height=400".into(),
        );
        photo.dimensions = Some((1100, 800));
        let sticker = attachment("Wave", Shown::Sticker);
        let doc = attachment("notes.pdf", Shown::Message);
        let with = Message {
            attachments: vec![photo, sticker, doc],
            ..base()
        };
        let out = message(&snapshot, "1", &with);
        assert_eq!(out.files[0].dims, Some((1100, 800)));
        assert!(
            out.files[0]
                .preview
                .as_deref()
                .is_some_and(|p| p.starts_with("https://media.discordapp.net/"))
        );
        assert_eq!(out.files[2].preview, None, "a file has no picture");
        let kinds: Vec<_> = out
            .files
            .iter()
            .map(|file| (file.name.clone(), file.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("photo.png".into(), "image"),
                ("Wave".into(), "sticker"),
                ("notes.pdf".into(), "file")
            ]
        );
    }

    #[test]
    fn private_answers_are_not_shown() {
        assert!(visible(&base()));
        assert!(!visible(&Message {
            ephemeral: true,
            ..base()
        }));
    }
    #[test]
    fn reactions_carry_both_names() {
        let snapshot = snapshot_with_names();
        let with = Message {
            reactions: vec![
                yapfast_discord::message::Reaction {
                    key: "\u{1f44d}".into(),
                    emoji: "\u{1f44d}".into(),
                    count: 2,
                    me: true,
                },
                yapfast_discord::message::Reaction {
                    key: ":pog:".into(),
                    emoji: "pog:55".into(),
                    count: 1,
                    me: false,
                },
            ],
            ..base()
        };
        let out = message(&snapshot, "1", &with).reactions;
        assert_eq!(
            out.iter()
                .map(|r| (r.emoji.as_str(), r.api.as_str(), r.count, r.me))
                .collect::<Vec<_>>(),
            [
                ("\u{1f44d}", "\u{1f44d}", 2, true),
                (":pog:", "pog:55", 1, false)
            ]
        );
    }

    #[test]
    fn custom_emoji_keep_their_id_for_the_page() {
        assert_eq!(
            keep_emoji("a <:ok_1:12> b <a:go:34>"),
            "a \u{E000}-:ok_1:12\u{E001} b \u{E000}a:go:34\u{E001}"
        );
        for odd in ["<:no id:1>", "<:x:>", "<:x:1", "<@1> <:x:1a>", "a < b"] {
            assert_eq!(keep_emoji(odd), odd, "{odd}");
        }
        assert_eq!(keep_emoji("x\u{E000}y"), "xy", "the marks cannot be forged");
    }

    #[test]
    fn own_messages_come_with_what_editing_needs() {
        let snapshot = snapshot_with_names();
        let mine = Message {
            author_id: "9".into(),
            editable: true,
            content: "hi <@7> <:wave:5>".into(),
            ..base()
        };
        let out = message(&snapshot, "1", &mine);
        assert!(out.editable && out.deletable);
        assert_eq!(out.text, "hi @Bob \u{E000}-:wave:5\u{E001}");
        assert_eq!(
            out.raw.as_deref(),
            Some("hi <@7> <:wave:5>"),
            "Discord's text"
        );
        // Plain text needs no second copy.
        let plain = Message {
            content: "hi".into(),
            ..mine.clone()
        };
        assert_eq!(message(&snapshot, "1", &plain).raw, None);
        // A notice of one's own may go, but not be edited; a call's may not go.
        let notice = Message {
            editable: false,
            ..mine.clone()
        };
        let out = message(&snapshot, "1", &notice);
        assert!(!out.editable && out.deletable && out.raw.is_none());
        let call = Message {
            undeletable: true,
            ..notice
        };
        assert!(!message(&snapshot, "1", &call).deletable);
        // Someone else's, even if Discord calls it editable: no.
        let theirs = Message {
            author_id: "7".into(),
            editable: true,
            ..mine
        };
        let out = message(&snapshot, "1", &theirs);
        assert!(!out.editable && !out.deletable && out.raw.is_none());
    }
}
