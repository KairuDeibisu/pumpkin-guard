//! What WorldGuard's `Materials.java` knows about blocks and items. `tools/materials.py` makes
//! the table.

use std::{collections::HashMap, sync::LazyLock};

/// `name letters`, for the letters see [`has`].
static TABLE: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    include_str!("materials.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap_or((line, "")))
        .collect()
});

/// - `r`, `l`: a right or left click changes the block
/// - `m`: the item changes blocks
/// - `i`: has an inventory, `b`: bed, `a`: anvil, `s`: sign, `g`: log, `h`: cushion
/// - `u`: the flag `use` is for it
/// - `c`: using it is building
///
/// What isn't known is taken to change with every click.
fn has(material: &str, letter: char) -> bool {
    TABLE.get(plain(material)).map_or("rlm".contains(letter), |letters| letters.contains(letter))
}

pub fn plain(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

pub fn is_inventory(block: &str) -> bool {
    has(block, 'i')
}
pub fn is_bed(block: &str) -> bool {
    has(block, 'b')
}
pub fn is_anvil(block: &str) -> bool {
    has(block, 'a')
}
pub fn is_used(block: &str) -> bool {
    has(block, 'u')
}
pub fn is_building_if_used(block: &str) -> bool {
    has(block, 'c')
}
pub fn is_cushion(item: &str) -> bool {
    has(item, 'h')
}
pub fn is_fire(block: &str) -> bool {
    ["fire", "soul_fire"].contains(&plain(block))
}

pub fn is_modified_on_click(block: &str, right: bool) -> bool {
    has(block, if right { 'r' } else { 'l' })
}

pub fn is_applied_to(item: &str, block: &str) -> bool {
    has(item, 'm') || is_tool_for(plain(item), plain(block))
}

fn is_tool_for(tool: &str, block: &str) -> bool {
    let waxed = block.starts_with("waxed_") && block.contains("copper");
    match tool {
        "honeycomb" => is_unwaxed_copper(block) || has(block, 's'),
        "glow_ink_sac" | "ink_sac" => has(block, 's'),
        "shears" => ["pumpkin", "bee_nest", "beehive"].contains(&block),
        "brush" => ["suspicious_gravel", "suspicious_sand"].contains(&block),
        "written_book" | "writable_book" => block == "lectern",
        _ if tool.ends_with("_dye") => has(block, 's'),
        _ if tool.ends_with("_hoe") => {
            ["grass_block", "dirt", "dirt_path", "rooted_dirt"].contains(&block)
        }
        _ if tool.ends_with("_shovel") => {
            ["grass_block", "campfire", "soul_campfire"].contains(&block)
        }
        _ if tool.ends_with("_axe") => {
            waxed || has(block, 'g') || block.ends_with("_wood") && !block.starts_with("stripped")
                || ["pumpkin", "bamboo_block"].contains(&block)
        }
        _ => false,
    }
}

fn is_unwaxed_copper(block: &str) -> bool {
    [
        "copper_block", "chiseled_copper", "copper_door", "copper_trapdoor", "copper_grate",
        "copper_bulb", "copper_bars", "copper_torch", "copper_chest", "copper_chain",
        "copper_wall_torch", "copper_lantern", "copper_golem_statue",
    ]
    .contains(&block)
        || ["exposed_", "weathered_", "oxidized_", "cut_copper"].iter().any(|p| block.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_that_change_blocks() {
        assert!(is_modified_on_click("minecraft:chest", true));
        assert!(!is_modified_on_click("minecraft:chest", false));
        assert!(!is_modified_on_click("minecraft:stone", true));
        assert!(!is_modified_on_click("minecraft:crafting_table", true));
        assert!(is_modified_on_click("minecraft:made_up", true));
        assert!(is_inventory("minecraft:barrel") && is_inventory("minecraft:red_shulker_box"));
        assert!(is_bed("minecraft:red_bed") && is_used("minecraft:oak_door"));
        assert!(!is_used("minecraft:made_up") && is_building_if_used("minecraft:repeater"));
    }

    #[test]
    fn items_that_change_blocks() {
        assert!(is_applied_to("minecraft:bone_meal", "minecraft:stone"));
        assert!(is_applied_to("minecraft:iron_axe", "minecraft:oak_log"));
        assert!(is_applied_to("minecraft:iron_axe", "minecraft:waxed_copper_block"));
        assert!(!is_applied_to("minecraft:iron_axe", "minecraft:stone"));
        assert!(!is_applied_to("minecraft:stone_pickaxe", "minecraft:oak_log"));
        assert!(is_applied_to("minecraft:red_dye", "minecraft:oak_sign"));
        assert!(is_applied_to("minecraft:honeycomb", "minecraft:exposed_copper"));
        assert!(!is_applied_to("minecraft:bread", "minecraft:grass_block"));
    }
}
