# Pumpkin Guard

A port of the regions of [WorldGuard](https://github.com/EngineHub/WorldGuard) for Pumpkin, with the same commands, messages, flags and defaults. WorldGuard's [region documentation](https://worldguard.enginehub.org/en/latest/regions/) applies, except for what is listed below.

## Protect an area

1. `//wand` gives a wooden axe. Left-click one corner and right-click the other. `//pos1`, `//pos2`, `//hpos1`, `//hpos2` and `//expand vert` work too. These come from WorldEdit.
2. `/rg define spawn` protects it. Only its owners and members can now change anything there.
3. `/rg addmember spawn Steve` lets somebody in, `/rg flag spawn pvp deny` sets a flag, `/rg flags spawn` lists all flags to click on.

`/region` alone lists all commands. From the console, add `-w overworld`.

Operators (level 2+) may use all commands and are not stopped by regions. `/rg bypass off` turns that off for yourself, for testing. Other players need permissions, which are WorldGuard's with `pumpkin-guard:` in place of `worldguard.`, such as `pumpkin-guard:region.claim`.

As in WorldGuard, fire spreads into regions unless `fire-spread` is `deny`.

## See selections and regions

Optional, for Java players: with the Fabric mod [WorldEdit CUI](https://modrinth.com/mod/worldedit-cui), and Fabric API, the game draws the selection as a red box. Nothing has to be set up, and players without the mod notice nothing.

- `/rg select spawn` selects a region, which shows it.
- `/rg show` shows all regions of the world as blue boxes, until `/rg show` again or leaving. Only regions that the player may see with `/rg info` are shown.
- `//sel` clears the selection.

## Differences from WorldGuard

- `/rg show` does not exist in WorldGuard.
- Flags: `passthrough`, `build`, `block-break`, `block-place`, `use`, `interact`, `damage-animals`, `pvp`, `sleep`, `respawn-anchors`, `tnt`, `chest-access`, `vehicle-place`, `vehicle-destroy`, `lighter`, `ride`, `use-anvil`, `creeper-explosion`, `enderdragon-block-damage`, `ghast-fireball`, `other-explosion`, `wither-damage`, `enderman-grief`, `pistons`, `fire-spread` and `deny-message`. Others don't exist yet.
- Only cuboid and global regions, no polygons, templates or permission groups (`g:`).
- Names of owners and members must be known to the server: online, whitelisted, an operator or added before. Others can be added by UUID.
- `explosion-flags-block-entity-damage` is `false` by default: denied explosions still hurt.

Pumpkin doesn't report these to plugins, so regions can't stop them:

- trampling farmland, and dispensers that act across the border
- trees that grow into a region, and bone meal used outside that spreads into it
- arrows and explosions that break item frames, paintings and end crystals
- the second half of a door or bed that is placed across the border
- who lit TNT: in a region it breaks nothing, also for owners, unless `tnt` is `allow`

## Files

In `plugins/data/pumpkin-guard`. `regions.json` has the regions, `names.json` the names of owners and members. `config.json` is read when the server starts:

| Option | Default | Meaning |
| --- | --- | --- |
| `event-handling.ignore-hopper-item-move-events` | `false` | `true` lets hoppers move items in and out of all regions. |
| `event-handling.break-hoppers-on-denied-move` | `true` | Breaks a hopper that tries to take from or put into a region it isn't part of. |
| `regions.explosion-flags-block-entity-damage` | `false` | `true` makes denied explosions harmless to players and mobs too. |
| `regions.max-claim-volume` | `30000` | Largest area for `/rg claim`. |
| `regions.claim-only-inside-existing-regions` | `false` | |
| `regions.set-parent-on-claim` | | Region that becomes the parent of claimed ones. |
| `regions.max-region-count-per-player.default` | `7` | Regions one player may own by claiming. |

Build: `cargo build --release --target wasm32-wasip3`. The plugin needs the `fs.read.data` and `fs.write.data` permissions in `pumpkin.toml`.

Licensed under the LGPL-3.0-or-later (`LICENSE.txt`, `COPYING`), like WorldGuard, by EngineHub and contributors.
