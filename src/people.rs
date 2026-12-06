//! People: the profile card a name opens, the colour of a name from the roles
//! it has in a server, and the member list of the channel in view.

use serde::Serialize;
use yapfast_discord::{
    member_list::{ListedMember, Presence},
    profile::Profile,
    ready::{PRIVATE, Server},
    service::Snapshot,
};

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct RoleOut {
    pub name: String,
    pub color: Option<u32>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct CardOut {
    pub id: String,
    pub name: String,
    pub username: String,
    pub avatar: String,
    pub banner: Option<String>,
    /// The banner's colour when there is no picture, else none.
    pub accent: Option<u32>,
    pub pronouns: Option<String>,
    pub bio: Option<String>,
    /// Their roles in the server, highest first.
    pub roles: Vec<RoleOut>,
    /// Unix milliseconds.
    pub joined: Option<u64>,
    pub created: u64,
    pub mutual_servers: usize,
    pub mutual_friends: usize,
    pub bot: bool,
}

/// A server by id, none for a DM.
pub fn server<'a>(snapshot: &'a Snapshot, guild: &str) -> Option<&'a Server> {
    if guild == PRIVATE {
        return None;
    }
    snapshot
        .servers
        .iter()
        .find(|server| server.server.id == guild)
        .map(|server| &*server.server)
}

/// The colour of the highest of `roles` that has one.
pub fn role_color(server: &Server, roles: &[String]) -> Option<u32> {
    roles
        .iter()
        .filter_map(|role| server.role_colors.get(role))
        .filter(|(_, color)| *color != 0)
        .max_by_key(|(position, _)| *position)
        .map(|(_, color)| *color)
}

/// The colour of someone's name in a server, from the roles the service
/// knows they have; none in a DM or when they have no coloured role.
pub fn name_color(snapshot: &Snapshot, guild: &str, user: &str) -> Option<u32> {
    let server = server(snapshot, guild)?;
    let names = snapshot.names.read();
    role_color(server, names.roles(guild, user))
}

pub fn card(snapshot: &Snapshot, guild: &str, profile: &Profile) -> CardOut {
    let names = snapshot.names.read();
    let server = server(snapshot, guild);
    let mut roles: Vec<(i64, RoleOut)> = server
        .map(|server| {
            profile
                .roles
                .iter()
                .filter_map(|id| {
                    let name = server.role_names.get(id)?;
                    // @everyone is named by the server's own id and is no badge.
                    (*id != server.id).then(|| {
                        let position = server.role_positions.get(id).copied().unwrap_or_default();
                        let color = server
                            .role_colors
                            .get(id)
                            .map(|(_, color)| *color)
                            .filter(|color| *color != 0);
                        (
                            position,
                            RoleOut {
                                name: name.clone(),
                                color,
                            },
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    roles.sort_by_key(|(position, _)| std::cmp::Reverse(*position));
    CardOut {
        id: profile.user_id.clone(),
        name: profile.name.clone(),
        username: profile.username.clone(),
        avatar: profile.avatar.clone(),
        banner: profile.banner.clone(),
        accent: profile.accent,
        pronouns: profile.pronouns.clone().filter(|text| !text.is_empty()),
        bio: profile
            .bio
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(|text| names.render(server, text)),
        roles: roles.into_iter().map(|(_, role)| role).collect(),
        joined: profile.joined,
        created: profile.created,
        mutual_servers: profile.mutual_servers.len(),
        mutual_friends: profile.mutual_friends.len(),
        bot: names.is_bot(&profile.user_id),
    }
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct MemberOut {
    pub id: String,
    pub name: String,
    pub avatar: String,
    /// The heading they are listed under, such as `Mods - 2`.
    pub group: String,
    pub color: Option<u32>,
    pub online: bool,
    pub bot: bool,
}

pub fn members(list: &[ListedMember]) -> Vec<MemberOut> {
    list.iter()
        .map(|member| MemberOut {
            id: member.user_id.clone(),
            name: member.name.clone(),
            avatar: member.avatar.clone(),
            group: member.group.replace(" \u{2014} ", " - "),
            color: member.color.filter(|color| *color != 0),
            online: member.presence != Presence::Offline,
            bot: member.bot,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{Arc, RwLock},
    };

    use serde_json::json;
    use yapfast_discord::{
        marked::{MarkedServer, ServerMarks},
        message::Names,
        profile::MutualServer,
        service::SharedNames,
    };

    use super::*;

    /// Server 1 with roles Mod (position 5, red), Fan (position 2, green),
    /// Plain (position 9, no colour); member 7 has Fan and Mod.
    fn snapshot() -> Snapshot {
        let server = Server {
            id: "1".into(),
            name: "Server".into(),
            role_names: Arc::new(HashMap::from([
                ("1".to_owned(), "@everyone".to_owned()),
                ("10".to_owned(), "Mod".to_owned()),
                ("11".to_owned(), "Fan".to_owned()),
                ("12".to_owned(), "Plain".to_owned()),
            ])),
            role_colors: Arc::new(HashMap::from([
                ("10".to_owned(), (5, 0xff0000)),
                ("11".to_owned(), (2, 0x00ff00)),
            ])),
            role_positions: Arc::new(HashMap::from([
                ("10".to_owned(), 5),
                ("11".to_owned(), 2),
                ("12".to_owned(), 9),
            ])),
            ..Server::default()
        };
        let mut names = Names::default();
        names.learn_user(&json!({"id": "7", "username": "bob", "global_name": "Bob"}));
        names.learn_member(
            "1",
            &json!({"user_id": "7", "roles": ["11", "10", "12"], "nick": null}),
        );
        Snapshot {
            servers: vec![MarkedServer::marked(server, ServerMarks::default(), |_| {
                Default::default()
            })],
            names: SharedNames::new(Arc::new(RwLock::new(names))),
            ..Snapshot::default()
        }
    }

    #[test]
    fn a_name_takes_the_colour_of_its_highest_coloured_role() {
        let snapshot = snapshot();
        assert_eq!(name_color(&snapshot, "1", "7"), Some(0xff0000));
        assert_eq!(name_color(&snapshot, "1", "8"), None, "unknown member");
        assert_eq!(
            name_color(&snapshot, "@me", "7"),
            None,
            "no colours in a DM"
        );
        assert_eq!(name_color(&snapshot, "404", "7"), None);
    }

    #[test]
    fn a_message_carries_the_avatar_and_the_name_colour() {
        let snapshot = snapshot();
        let message = yapfast_discord::message::Message {
            id: "1".into(),
            author_id: "7".into(),
            author: "bob".into(),
            ..Default::default()
        };
        let out = crate::render::message(&snapshot, "1", &message);
        assert_eq!(out.color, Some(0xff0000));
        assert!(
            out.avatar.contains("/embed/avatars/") || out.avatar.contains("avatars/7"),
            "{}",
            out.avatar
        );
        let dm = crate::render::message(&snapshot, "@me", &message);
        assert_eq!(dm.color, None, "no role colours in a DM");
    }

    #[test]
    fn the_card_lists_roles_highest_first_without_everyone() {
        let snapshot = snapshot();
        let profile = Profile {
            user_id: "7".into(),
            name: "Bobby".into(),
            username: "bob".into(),
            avatar: "https://cdn.discordapp.com/avatars/7/a.png".into(),
            pronouns: Some("he/him".into()),
            bio: Some("hi <@7>, **bold**".into()),
            roles: vec![
                "1".into(),
                "11".into(),
                "10".into(),
                "12".into(),
                "99".into(),
            ],
            joined: Some(1_600_000_000_000),
            created: 1_500_000_000_000,
            mutual_servers: vec![MutualServer::default(), MutualServer::default()],
            ..Profile::default()
        };
        let card = card(&snapshot, "1", &profile);
        let roles: Vec<_> = card
            .roles
            .iter()
            .map(|r| (r.name.as_str(), r.color))
            .collect();
        assert_eq!(
            roles,
            [
                ("Plain", None),
                ("Mod", Some(0xff0000)),
                ("Fan", Some(0x00ff00))
            ]
        );
        assert_eq!(card.bio.as_deref(), Some("hi @Bob, **bold**"));
        assert_eq!(card.pronouns.as_deref(), Some("he/him"));
        assert_eq!(card.mutual_servers, 2);
        let outside = super::card(&snapshot, "@me", &profile);
        assert!(outside.roles.is_empty(), "roles belong to a server");
    }

    #[test]
    fn empty_pronouns_and_bio_are_left_out() {
        let profile = Profile {
            pronouns: Some(String::new()),
            bio: Some("  \n".into()),
            ..Profile::default()
        };
        let card = card(&snapshot(), "1", &profile);
        assert_eq!((card.pronouns, card.bio), (None, None));
    }
}
