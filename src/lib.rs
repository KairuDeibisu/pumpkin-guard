//! Pumpkin Guard: the regions of WorldGuard (https://github.com/EngineHub/WorldGuard) for Pumpkin.

mod actor;
mod args;
mod command;
mod config;
mod cui;
mod flags;
mod materials;
mod printout;
mod protect;
mod region;
mod select;
mod text;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    time::Instant,
};

use pumpkin_plugin_api::{
    Context, Plugin, PluginMetadata,
    permission::{Permission, PermissionDefault, PermissionLevel},
};

use config::Config;
use region::{Pos, Regions};
use select::Selection;

#[derive(Default)]
struct State {
    folder: String,
    regions: Regions,
    config: Config,
    /// Names of owners and members by UUID, as they were when they were added.
    names: BTreeMap<String, String>,
    /// By the UUID of the player.
    selections: HashMap<String, Selection>,
    /// Players who may have WorldEdit CUI, by UUID.
    viewers: HashMap<String, cui::Viewer>,
    /// Operators for whom regions count too.
    bypass_disabled: HashSet<String>,
    /// When a player was last told that something isn't allowed.
    told: HashMap<String, Instant>,
    /// Where falling blocks came from, by their entity id.
    falling: HashMap<i32, (Instant, Pos)>,
}

/// Never keep it across an await, or while asking for it again.
fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the regions. If they can't be saved, nothing changes.
fn commit(change: impl FnOnce(&mut Regions)) -> Result<(), String> {
    {
        let mut state = state();
        let mut regions = state.regions.clone();
        change(&mut regions);
        regions
            .save(&format!("{}/regions.json", state.folder))
            .map_err(|e| format!("The regions could not be saved: {e}"))?;
        state.regions = regions;
    }
    protect::watch_regions();
    Ok(())
}

/// Reads the regions of one or all worlds from the file again.
fn reload(world: Option<&str>) -> Result<(), String> {
    {
        let mut state = state();
        let mut loaded = Regions::load(&format!("{}/regions.json", state.folder))
            .map_err(|e| e.to_string())?;
        if let Some(world) = world {
            let regions = loaded.worlds.remove(world).unwrap_or_default();
            state.regions.worlds.insert(world.into(), regions);
        } else {
            state.regions = loaded;
        }
    }
    protect::watch_regions();
    Ok(())
}

/// Keeps the names of players for showing them. Losing them does no harm.
fn remember(players: impl IntoIterator<Item = (String, String)>) {
    let mut state = state();
    let mut changed = false;
    for (id, name) in players {
        changed |= state.names.insert(id, name.clone()) != Some(name);
    }
    if changed && let Ok(json) = serde_json::to_vec_pretty(&state.names) {
        _ = fs::write(format!("{}/names.json", state.folder), json);
    }
}

/// Permissions that only operators have, unless they are given to others.
const PERMISSIONS: [(&str, &str); 4] = [
    ("wand", "Get the selection wand"),
    ("selection.pos", "Select positions"),
    ("selection.hpos", "Select positions in sight"),
    ("selection.expand", "Expand the selection"),
];

struct PumpkinGuard;
impl Plugin for PumpkinGuard {
    fn new() -> Self {
        Self
    }
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: "pumpkin-guard".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            authors: vec!["Toolbelts".into()],
            description: "The regions of WorldGuard for Pumpkin".into(),
            dependencies: vec![],
            permissions: vec!["fs.read.data".into(), "fs.write.data".into()],
        }
    }
    async fn on_load(&self, context: Context) -> pumpkin_plugin_api::Result<()> {
        let folder = context.get_data_folder();
        let file = |name: &str| format!("{folder}/{name}.json");
        let read = |name: &str, e| format!("Could not read {}: {e}", file(name));
        let config = Config::load(&file("config")).map_err(|e| read("config", e))?;
        let regions = Regions::load(&file("regions")).map_err(|e| read("regions", e))?;
        let names = fs::read(file("names"))
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        *state() = State { folder: folder.clone(), regions, config, names, ..State::default() };
        let register = |node: &str, description: &str, default| {
            context.register_permission(&Permission {
                node: format!("{}{node}", actor::NAMESPACE),
                description: description.into(),
                default,
                children: vec![],
            })
        };
        // As in WorldGuard everyone can run it, and each part of it has its own permission.
        register("region", "Use /region", PermissionDefault::Allow)?;
        for (node, description) in PERMISSIONS {
            register(node, description, PermissionDefault::Op(PermissionLevel::Two))?;
        }
        command::register(&context).await;
        select::register(&context).await;
        protect::start(context);
        Ok(())
    }
}

pumpkin_plugin_api::register_plugin!(PumpkinGuard);
