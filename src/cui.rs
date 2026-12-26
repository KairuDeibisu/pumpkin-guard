//! Shows the selection and regions to players who have the mod WorldEdit CUI. WorldEdit's side of
//! its protocol, from `LocalSession` and `CUIChannelListener`. Others are never sent anything.

use std::collections::VecDeque;

use pumpkin_plugin_api::{
    Player, Server,
    events::{EventHandler, EventRef, PlayerCustomPayloadEvent},
};

use crate::{
    actor,
    protect::Guard,
    region::{Pos, volume},
    select::Selection,
    state,
};

const CHANNEL: &str = "worldedit:cui";
/// Edges, grid and both corners. Blue, since the selection is red.
const REGION_COLOURS: &str = "+col|#3399FFCC|#3399FF66|#3399FFCC|#3399FFCC";

/// What is known about the mod of a player.
#[derive(Default)]
pub struct Viewer {
    supported: bool,
    failed_attempts: u8,
    shows_regions: bool,
    /// What the mod was last told, to only tell it changes.
    selection: Vec<String>,
    regions: Vec<String>,
    /// Boxes take several messages, which may not mix with those of another task.
    queue: VecDeque<String>,
    sending: bool,
}

impl Viewer {
    /// Whether to send everything, as the mod forgets it in a new world and then says hello again.
    fn hello(&mut self, text: &str) -> bool {
        if self.supported {
            return true;
        }
        if self.failed_attempts > 3 {
            return false;
        }
        let mut fields = text.trim_end_matches('|').split('|');
        let is_version = fields.next().is_some_and(|kind| kind.eq_ignore_ascii_case("v"));
        let Some(version) = fields.next().filter(|_| is_version) else { return false };
        self.supported = fields.next().is_none() && version.parse::<i32>().is_ok();
        if !self.supported {
            self.failed_attempts += 1;
        }
        self.supported
    }

    fn show(&mut self, selection: Vec<String>, regions: Vec<String>, all: bool) {
        if all || self.selection != selection {
            self.queue.extend(selection.iter().cloned());
            self.selection = selection;
        }
        if all || self.regions != regions {
            self.queue.push_back("+s|clear".into());
            self.queue.extend(regions.iter().cloned());
            self.regions = regions;
        }
    }
}

fn point(prefix: &str, corner: u8, pos: Pos, volume: i64) -> String {
    format!("{prefix}p|{corner}|{}|{}|{}|{volume}", pos.x, pos.y, pos.z)
}

fn describe_selection(selection: Option<&Selection>) -> Vec<String> {
    let (first, second) = selection.map_or((None, None), |s| (s.first, s.second));
    let volume = first.zip(second).map_or(-1, |(a, b)| volume(a, b));
    let corners = [(0, first), (1, second)];
    let points = corners.into_iter().filter_map(|(n, pos)| Some(point("", n, pos?, volume)));
    std::iter::once("s|cuboid".into()).chain(points).collect()
}

fn describe_regions(areas: impl Iterator<Item = (Pos, Pos)>) -> Vec<String> {
    let describe = |(number, (min, max)): (usize, (Pos, Pos))| {
        let volume = volume(min, max);
        [
            format!("+s|cuboid|00000000-0000-0000-0000-{number:012x}"),
            REGION_COLOURS.into(),
            point("+", 0, min, volume),
            point("+", 1, max, volume),
        ]
    };
    areas.enumerate().flat_map(describe).collect()
}

/// Tells the mod of this player what changed, or everything.
pub async fn update(player: &Player, all: bool) {
    let id = actor::id(player);
    let shows_regions = match state().viewers.get(&id) {
        Some(viewer) if viewer.supported => viewer.shows_regions,
        _ => return,
    };
    let dimension = player.get_world().get_dimension();
    let regions = if shows_regions {
        let name = player.get_name();
        let world = state().regions.worlds.get(&dimension).cloned().unwrap_or_default();
        let visible = world
            .regions
            .iter()
            .filter(|(region, _)| actor::player_may_with(player, &id, &name, "info", &world, region))
            .filter_map(|(_, region)| region.area());
        describe_regions(visible)
    } else {
        Vec::new()
    };
    {
        let mut state = state();
        let state = &mut *state;
        let selection = state.selections.get(&id).filter(|s| s.world == dimension);
        let selection = describe_selection(selection);
        let Some(viewer) = state.viewers.get_mut(&id) else { return };
        viewer.show(selection, regions, all);
        if viewer.sending {
            return;
        }
        viewer.sending = true;
    }
    let java = player.as_java();
    while let Some(message) = next(&id) {
        if let Some(java) = &java {
            java.send_custom_payload(CHANNEL.into(), message.into_bytes()).await;
        }
    }
}

fn next(id: &str) -> Option<String> {
    let mut state = state();
    let viewer = state.viewers.get_mut(id)?;
    let message = viewer.queue.pop_front();
    viewer.sending = message.is_some();
    message
}

/// After regions may have changed.
pub async fn update_regions(server: &Server) {
    if !state().viewers.values().any(|viewer| viewer.shows_regions) {
        return;
    }
    for player in server.get_all_players() {
        let shows = state().viewers.get(&actor::id(&player)).is_some_and(|v| v.shows_regions);
        if shows {
            update(&player, false).await;
        }
    }
}

/// Turns the boxes of all regions on or off, and returns which. `None` without the mod.
pub fn show_regions(id: &str, on: Option<bool>) -> Option<bool> {
    let mut state = state();
    let viewer = state.viewers.get_mut(id).filter(|viewer| viewer.supported)?;
    viewer.shows_regions = on.unwrap_or(!viewer.shows_regions);
    Some(viewer.shows_regions)
}

impl EventHandler<PlayerCustomPayloadEvent> for Guard {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerCustomPayloadEvent>) {
        let Ok(data) = event.get() else { return };
        if data.channel != CHANNEL {
            return;
        }
        let text = String::from_utf8_lossy(&data.data);
        let id = actor::id(&data.player);
        let known = state().viewers.entry(id).or_default().hello(&text);
        if known {
            update(&data.player, true).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake() {
        let hello = |text: &str| Viewer::default().hello(text);
        assert!(hello("v|4"));
        assert!(hello("V|4|"));
        for wrong in ["", "v", "v|", "v|x", "v|4|5", "x|4"] {
            assert!(!hello(wrong), "{wrong}");
        }
        let mut viewer = Viewer::default();
        for _ in 0..4 {
            assert!(!viewer.hello("v|x"));
        }
        assert!(!viewer.hello("v|4"));
    }

    #[test]
    fn selections() {
        let mut selection = Selection::default();
        assert_eq!(describe_selection(None), ["s|cuboid"]);
        selection.second = Some(Pos::new(-1, 64, 2));
        assert_eq!(describe_selection(Some(&selection)), ["s|cuboid", "p|1|-1|64|2|-1"]);
        selection.first = Some(Pos::new(0, 64, 0));
        assert_eq!(
            describe_selection(Some(&selection)),
            ["s|cuboid", "p|0|0|64|0|6", "p|1|-1|64|2|6"]
        );
    }

    #[test]
    fn only_sends_changes() {
        let mut viewer = Viewer::default();
        let regions = || describe_regions([(Pos::new(0, 0, 0), Pos::new(1, 1, 1))].into_iter());
        viewer.show(describe_selection(None), regions(), true);
        assert_eq!(
            Vec::from(std::mem::take(&mut viewer.queue)),
            [
                "s|cuboid",
                "+s|clear",
                "+s|cuboid|00000000-0000-0000-0000-000000000000",
                REGION_COLOURS,
                "+p|0|0|0|0|8",
                "+p|1|1|1|1|8",
            ]
        );
        viewer.show(describe_selection(None), regions(), false);
        assert!(viewer.queue.is_empty());
        viewer.show(describe_selection(None), Vec::new(), false);
        assert_eq!(viewer.queue, ["+s|clear"]);
    }
}
