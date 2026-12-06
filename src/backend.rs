//! What the web side needs from Discord, as a trait: Yapfast's service
//! implements it, and the tests use a stand-in.

use std::{future::Future, sync::Arc};

use anyhow::Result;
use tokio::sync::{broadcast, watch};
use yapfast_discord::{
    api::{Sending, Span},
    message::{Message, Page},
    profile::Profile,
    service::{Discord, Live, Snapshot},
};

pub trait Backend: Clone + Send + Sync + 'static {
    /// The account as it stands now.
    fn snap(&self) -> Arc<Snapshot>;
    /// Fires when the account changes.
    fn watch(&self) -> watch::Receiver<Arc<Snapshot>>;
    /// Message events for every channel, from now on.
    fn events(&self) -> broadcast::Receiver<Live>;
    /// A page of a channel's history, the newest or the one before `before`.
    fn page(
        &self,
        guild: &str,
        channel: &str,
        before: Option<&str>,
    ) -> impl Future<Output = Result<Page>> + Send;
    /// Sends text, as a reply when `reply` is set, with `files` given as
    /// their names and contents.
    fn post(
        &self,
        guild: &str,
        channel: &str,
        content: &str,
        reply: Option<&str>,
        files: Vec<(String, Vec<u8>)>,
    ) -> impl Future<Output = Result<Message>> + Send;
    /// Adds or takes back this account's reaction; `emoji` is in the API's
    /// form: the emoji itself, or `name:id`.
    fn react(
        &self,
        channel: &str,
        id: &str,
        emoji: &str,
        add: bool,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Changes the text of one of this account's messages.
    fn edit(
        &self,
        channel: &str,
        id: &str,
        content: &str,
    ) -> impl Future<Output = Result<Message>> + Send;
    /// Deletes a message.
    fn delete(&self, channel: &str, id: &str) -> impl Future<Output = Result<()>> + Send;
    /// Shows others that this account is typing, for about ten seconds.
    fn typing(&self, channel: &str) -> impl Future<Output = Result<()>> + Send;
    /// The ids of up to ten members of a server whose names start with `query`.
    fn find_members(
        &self,
        guild: &str,
        query: &str,
    ) -> impl Future<Output = Result<Vec<String>>> + Send;
    /// Discord's default sticker packs, as its picker lists them.
    fn sticker_packs(
        &self,
    ) -> impl Future<Output = Result<Vec<yapfast_discord::stickers::Collection>>> + Send;
    /// Posts sticker `id`: a message of the sticker alone, as a reply when
    /// `reply` is set. The gateway shows it.
    fn send_sticker(
        &self,
        guild: &str,
        channel: &str,
        id: &str,
        reply: Option<&str>,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Someone's profile, in a server or with `@me` outside any.
    fn profile(&self, guild: &str, user: &str) -> impl Future<Output = Result<Profile>> + Send;
    /// A picture from Discord's CDN, at most `limit` bytes.
    fn picture(&self, url: &str, limit: usize) -> impl Future<Output = Result<Vec<u8>>> + Send;
    /// The channel on screen: Discord sends a big server's messages only for it.
    fn focus(&self, guild: &str, channel: &str);
    /// Marks a channel read, on Discord too.
    fn read(&self, guild: &str, channel: &str);
    /// Sets the status (`online`, `idle`, `dnd` or `invisible`) and the
    /// custom status text (empty for none), on every device and in the
    /// gateway session.
    fn set_presence(&self, status: &str, text: &str) -> impl Future<Output = Result<()>> + Send;
}

impl Backend for Discord {
    fn snap(&self) -> Arc<Snapshot> {
        self.snapshots().borrow().clone()
    }

    fn watch(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshots()
    }

    fn events(&self) -> broadcast::Receiver<Live> {
        self.live()
    }

    async fn page(&self, guild: &str, channel: &str, before: Option<&str>) -> Result<Page> {
        let span = before.map_or(Span::Latest, Span::Before);
        self.history(guild, channel, span).await
    }

    async fn post(
        &self,
        guild: &str,
        channel: &str,
        content: &str,
        reply: Option<&str>,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<Message> {
        let nonce = yapfast_discord::message::nonce();
        let options = Sending {
            nonce: &nonce,
            reply,
            ping_reply: true,
            silent: false,
        };
        self.send(guild, channel, content, options, files).await
    }

    async fn react(&self, channel: &str, id: &str, emoji: &str, add: bool) -> Result<()> {
        Discord::react(self, channel, id, emoji, add).await
    }

    async fn edit(&self, channel: &str, id: &str, content: &str) -> Result<Message> {
        Discord::edit(self, channel, id, content).await
    }

    async fn delete(&self, channel: &str, id: &str) -> Result<()> {
        Discord::delete(self, channel, id).await
    }

    async fn typing(&self, channel: &str) -> Result<()> {
        Discord::typing(self, channel).await
    }

    async fn find_members(&self, guild: &str, query: &str) -> Result<Vec<String>> {
        self.search_members(guild, query).await
    }

    async fn sticker_packs(&self) -> Result<Vec<yapfast_discord::stickers::Collection>> {
        Discord::sticker_packs(self).await
    }

    async fn send_sticker(
        &self,
        guild: &str,
        channel: &str,
        id: &str,
        reply: Option<&str>,
    ) -> Result<()> {
        Discord::send_sticker(self, guild, channel, id, reply, true).await
    }

    async fn profile(&self, guild: &str, user: &str) -> Result<Profile> {
        Discord::profile(self, guild, user, |_| {}).await
    }

    async fn picture(&self, url: &str, limit: usize) -> Result<Vec<u8>> {
        self.download(url, limit).await
    }

    fn focus(&self, guild: &str, channel: &str) {
        self.view(guild, Some(channel));
    }

    fn read(&self, guild: &str, channel: &str) {
        self.mark_read(guild, channel, true);
    }

    async fn set_presence(&self, status: &str, text: &str) -> Result<()> {
        self.set_status(status).await?;
        let custom = (!text.is_empty()).then(|| yapfast_discord::settings::CustomStatus {
            text: text.to_owned(),
            emoji_name: None,
            emoji_id: None,
            expires_at_ms: None,
        });
        self.set_custom_status(custom).await
    }
}
