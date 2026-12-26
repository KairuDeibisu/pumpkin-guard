//! Who runs a command, and what they may do. WorldGuard's `RegionPermissionModel`.

use pumpkin_plugin_api::{
    Player, Server, World as ServerWorld, command::CommandSender,
    permission::PermissionLevel, text::TextComponent, uuid,
};

use crate::{
    region::{Pos, World},
    state,
    text::{Color, Text, of},
};

/// `worldguard.` in WorldGuard. Pumpkin wants the name of the plugin first.
pub const NAMESPACE: &str = "pumpkin-guard:";

pub fn id(player: &Player) -> String {
    uuid::to_string(player.get_id())
}

pub fn block_pos(player: &Player) -> Pos {
    let (x, y, z) = player.get_position();
    Pos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32)
}

/// A permission set for the player, or for a group of them with `.*`, counts first. Otherwise
/// operators may do everything and others nothing.
pub fn has_permission(player: &Player, node: &str) -> bool {
    let node = format!("{NAMESPACE}{node}");
    if let Some(set) = player.has_permission_set(&node) {
        return set;
    }
    let mut group = node.as_str();
    while let Some((parent, _)) = group.rsplit_once('.') {
        if let Some(set) = player.has_permission_set(&format!("{parent}.*")) {
            return set;
        }
        group = parent;
    }
    !matches!(player.get_permission_level(), PermissionLevel::Zero | PermissionLevel::One)
}

/// Whether regions don't stop this player.
pub fn bypasses(player: &Player, world: &str) -> bool {
    !state().bypass_disabled.contains(&id(player))
        && has_permission(player, &format!("region.bypass.{world}"))
}

/// Permissions of owners, members and others differ.
pub fn player_may_with(
    player: &Player,
    id: &str,
    name: &str,
    node: &str,
    world: &World,
    region: &str,
) -> bool {
    let may = |node: String| has_permission(player, &format!("region.{node}"));
    let lower = region.to_lowercase();
    if world.is_owner(region, id, name) {
        may(format!("{node}.own.{lower}")) || may(format!("{node}.member.{lower}"))
    } else if world.is_member(region, id, name) {
        may(format!("{node}.member.{lower}"))
    } else {
        may(format!("{node}.{lower}"))
    }
}

pub struct Actor {
    pub sender: CommandSender,
    pub player: Option<Player>,
    pub id: String,
    pub name: String,
}

impl Actor {
    pub fn new(sender: CommandSender) -> Self {
        let player = sender.as_player();
        let id = player.as_ref().map(id).unwrap_or_default();
        let name = player.as_ref().map_or_else(|| sender.get_name(), Player::get_name);
        Self { sender, player, id, name }
    }

    pub fn send(&self, text: Text) {
        self.sender.send_message(text.into_component());
    }
    /// WorldEdit's normal messages are light purple.
    pub fn print(&self, text: &str) {
        self.send(of(text, Color::LightPurple));
    }
    pub fn print_debug(&self, text: &str) {
        self.send(of(text, Color::Gray));
    }


    /// The console and command blocks may do everything.
    pub fn may(&self, node: &str) -> bool {
        self.player.as_ref().is_none_or(|player| has_permission(player, &format!("region.{node}")))
    }

    pub fn may_with(&self, node: &str, world: &World, region: &str) -> bool {
        let Some(player) = &self.player else { return true };
        player_may_with(player, &self.id, &self.name, node, world, region)
    }

    pub fn may_set_flag(&self, world: &World, region: &str, flag: &str) -> bool {
        self.may_with(&format!("flag.flags.{flag}"), world, region)
    }

    pub fn may_set_flag_to(
        &self,
        world: &World,
        region: &str,
        flag: &str,
        value: Option<&str>,
    ) -> bool {
        let value = value.map_or_else(
            || "unset".into(),
            |value| {
                let value = value.trim().to_lowercase();
                value
                    .chars()
                    .filter(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
                    .take(20)
                    .collect::<String>()
            },
        );
        self.may_with(&format!("flag.flags.{flag}.{value}"), world, region)
    }
}

/// The world by its dimension, like `minecraft:the_nether` or just `the_nether`.
pub fn match_world(server: &Server, name: &str) -> Option<ServerWorld> {
    server.get_all_worlds().into_iter().find(|world| {
        let dimension = world.get_dimension();
        dimension.eq_ignore_ascii_case(name)
            || dimension
                .strip_prefix("minecraft:")
                .is_some_and(|short| short.eq_ignore_ascii_case(name))
    })
}

/// The UUID of a player that the server knows. There is no lookup of others.
pub fn resolve(server: &Server, name: &str) -> Option<(String, String)> {
    let same = |other: &str| other.eq_ignore_ascii_case(name);
    if let Some(player) = server.get_player_by_name(name).filter(|p| same(&p.get_name())) {
        return Some((id(&player), player.get_name()));
    }
    let listed = server.get_whitelist_manager().list_entries().into_iter();
    let operators = server.get_op_manager().list_ops().into_iter();
    listed
        .map(|entry| (entry.uuid, entry.name))
        .chain(operators.map(|entry| (entry.uuid, entry.name)))
        .find(|(_, other)| same(other))
        .map(|(id, name)| (uuid::to_string(id), name))
        .or_else(|| {
            let state = state();
            let known = state.names.iter().find(|(_, other)| same(other));
            known.map(|(id, name)| (id.clone(), name.clone()))
        })
}

pub fn send_overlayless(player: &Player, text: Text) {
    let text: TextComponent = text.into_component();
    player.send_system_message(text, false);
}
