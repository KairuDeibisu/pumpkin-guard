//! `config.json`, with the same option names as WorldGuard's `config.yml`.

use std::{fs, io};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Config {
    pub event_handling: EventConfig,
    pub regions: RegionConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct EventConfig {
    /// Lets hoppers move items in and out of every region.
    pub ignore_hopper_item_move_events: bool,
    /// Breaks a hopper that tried to.
    pub break_hoppers_on_denied_move: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct RegionConfig {
    /// Whether a denied explosion also can't hurt players and mobs.
    /// WorldGuard's own default is true.
    pub explosion_flags_block_entity_damage: bool,
    pub max_claim_volume: i64,
    pub claim_only_inside_existing_regions: bool,
    pub set_parent_on_claim: String,
    pub max_region_count_per_player: RegionCount,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RegionCount {
    /// Below 0 means no limit.
    pub default: i64,
}

impl Default for EventConfig {
    fn default() -> Self {
        Self { ignore_hopper_item_move_events: false, break_hoppers_on_denied_move: true }
    }
}

impl Default for RegionConfig {
    fn default() -> Self {
        Self {
            explosion_flags_block_entity_damage: false,
            max_claim_volume: 30000,
            claim_only_inside_existing_regions: false,
            set_parent_on_claim: String::new(),
            max_region_count_per_player: RegionCount::default(),
        }
    }
}

impl Default for RegionCount {
    fn default() -> Self {
        Self { default: 7 }
    }
}

impl Config {
    /// Creates the file with the defaults, and adds options it doesn't have yet.
    pub fn load(path: &str) -> io::Result<Self> {
        let raw = match fs::read(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let config = if raw.is_empty() { Self::default() } else { serde_json::from_slice(&raw)? };
        let complete = serde_json::to_vec_pretty(&config)?;
        if complete != raw {
            fs::write(path, complete)?;
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_keep_their_options() {
        let old = r#"{"regions":{"explosion-flags-block-entity-damage":true}}"#;
        let config: Config = serde_json::from_str(old).unwrap();
        assert!(config.regions.explosion_flags_block_entity_damage);
        assert_eq!(config.regions.max_claim_volume, 30000);
        assert!(config.event_handling.break_hoppers_on_denied_move);
    }
}
