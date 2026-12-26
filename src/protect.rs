//! Stops what the regions don't allow. A port of WorldGuard's `EventAbstractionListener`,
//! `RegionProtectionListener` and `RegionFlagsListener`, as far as the server has the events.

use std::{
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use pumpkin_plugin_api::{
    Context, Entity, EntityType, Player, Server, World,
    common::{BlockPos, Hand},
    events::{
        BlockBreakEvent, BlockBurnEvent, BlockExplodeEvent, BlockPistonExtendEvent,
        BlockPistonRetractEvent, BlockPlaceEvent, BlockSpreadEvent, EntityChangeBlockEvent,
        EntityDamageByEntityEvent, EntityExplodeEvent, EntityMountEvent, EventHandler,
        EventPriority, EventRef, InventoryMoveItemEvent, InventoryOpenEvent, PacketReceivedEvent,
        PlayerBucketEmptyEvent, PlayerBucketFillEvent, PlayerCustomPayloadEvent,
        PlayerInteractEntityEvent,
        PlayerInteractEvent, PlayerLeashEntityEvent, PlayerLeaveEvent, PlayerShearEntityEvent,
        PlayerTakeLecternBookEvent, PlayerUnleashEntityEvent, SignChangeEvent, VehicleDamageEvent,
        VehicleDestroyEvent,
    },
    host::{
        bedrock_packets::{PlayerActionType, ServerboundPacket as Bedrock, TransactionData},
        event::{EntityInteractionAction, InteractAction, ServerboundPacket},
        world::{BlockDirection, BlockFlags, EquipmentSlot, PistonBehavior},
    },
    scheduler::schedule_delayed_task,
    uuid,
};

use crate::{
    actor::{self, bypasses, send_overlayless},
    flags::{DEFAULT_DENY_MESSAGE, DENY_MESSAGE},
    materials::{self, plain},
    region::{Pos, Query, Subject},
    select, state,
    text::legacy,
};

const MESSAGE_DELAY: Duration = Duration::from_millis(500);

const SIDES: [(i32, i32, i32); 6] =
    [(0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0), (0, 1, 0), (0, -1, 0)];

const fn from_host(pos: BlockPos) -> Pos {
    Pos::new(pos.x, pos.y, pos.z)
}
const fn to_host(pos: Pos) -> BlockPos {
    BlockPos { x: pos.x, y: pos.y, z: pos.z }
}
fn block_of((x, y, z): (f64, f64, f64)) -> Pos {
    Pos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32)
}

const fn offset(face: BlockDirection) -> (i32, i32, i32) {
    match face {
        BlockDirection::Down => (0, -1, 0),
        BlockDirection::Up => (0, 1, 0),
        BlockDirection::North => (0, 0, -1),
        BlockDirection::South => (0, 0, 1),
        BlockDirection::West => (-1, 0, 0),
        BlockDirection::East => (1, 0, 0),
    }
}

/// The offset of a direction by its name in any case.
fn named_offset(name: &str) -> Option<(i32, i32, i32)> {
    Some(match name.to_ascii_lowercase().as_str() {
        "down" => (0, -1, 0),
        "up" => (0, 1, 0),
        "north" => (0, 0, -1),
        "south" => (0, 0, 1),
        "west" => (-1, 0, 0),
        "east" => (1, 0, 0),
        _ => return None,
    })
}

enum Cause {
    /// Indirect is what a mob does because of the player. They get no message for that.
    Player { player: Player, indirect: bool },
    /// A block, or an entity of which nobody else is the cause.
    At(Pos),
    Unknown,
}

/// Something that is about to happen in a world.
struct Check {
    world: String,
    cause: Cause,
}

impl Check {
    fn player(player: Player, world: &World) -> Self {
        Self { world: world.get_dimension(), cause: Cause::Player { player, indirect: false } }
    }

    fn new(cause: Cause, world: &World) -> Self {
        Self { world: world.get_dimension(), cause }
    }

    /// Asks the regions at a place. Without any there is nothing to deny.
    fn ask(&self, pos: Pos, question: impl FnOnce(&Query<'_>, &Subject) -> bool) -> bool {
        let state = state();
        let Some(world) = state.regions.worlds.get(&self.world) else { return true };
        let query = world.at(pos);
        if query.is_empty() {
            return true;
        }
        let subject = match &self.cause {
            Cause::Player { player, .. } => {
                Subject::Player { id: actor::id(player), name: player.get_name() }
            }
            Cause::At(pos) => world.area_subject(*pos),
            Cause::Unknown => Subject::Unknown,
        };
        question(&query, &subject)
    }

    /// `testBuild`: allowed for members, or by one of the flags.
    fn build(&self, pos: Pos, flags: &[&str], what: &str) -> bool {
        self.decide(pos, what, |query, subject| query.test_build(subject, flags))
    }

    fn decide(
        &self,
        pos: Pos,
        what: &str,
        question: impl FnOnce(&Query<'_>, &Subject) -> bool,
    ) -> bool {
        if self.ask(pos, question) {
            return true;
        }
        if let Cause::Player { player, indirect } = &self.cause {
            if bypasses(player, &self.world) {
                return true;
            }
            if !indirect {
                self.tell(player, pos, what);
            }
        }
        false
    }

    fn tell(&self, player: &Player, pos: Pos, what: &str) {
        let id = actor::id(player);
        {
            let mut state = state();
            state.told.retain(|_, since| since.elapsed() < MESSAGE_DELAY);
            if state.told.contains_key(&id) {
                return;
            }
            state.told.insert(id.clone(), Instant::now());
        }
        let mut message = DEFAULT_DENY_MESSAGE.to_owned();
        self.ask(pos, |query, subject| {
            if let Some(text) = query.text(subject, DENY_MESSAGE) {
                text.clone_into(&mut message);
            }
            true
        });
        if message.is_empty() {
            return;
        }
        let message = message
            .replace("%name%", &player.get_name())
            .replace("%id%", &id)
            .replace("%world%", &self.world)
            .replace("%health%", &player.get_health().to_string())
            .replace("%what%", what);
        send_overlayless(player, legacy(&message));
    }

    fn use_block(&self, pos: Pos, block: &str) -> bool {
        let (flags, what): (&[&str], _) = if materials::is_building_if_used(block) {
            (&[], "use that")
        } else if materials::is_inventory(block) {
            (&["chest-access"], "open that")
        } else if materials::is_anvil(block) {
            (&["use-anvil"], "use that")
        } else if materials::is_bed(block) {
            (&["interact", "sleep"], "sleep")
        } else if plain(block) == "respawn_anchor" {
            (&["interact", "respawn-anchors"], "use anchors")
        } else if plain(block) == "tnt" {
            (&["interact", "tnt"], "use explosives")
        } else if materials::is_used(block) {
            (&["interact", "use"], "use that")
        } else {
            (&["interact"], "use that")
        };
        self.build(pos, flags, what)
    }

    /// A block and the other half of a bed or a double chest.
    fn use_connected(&self, world: &World, pos: Pos, block: &str) -> bool {
        self.use_block(pos, block)
            && connected(world, pos).is_none_or(|other| self.use_block(other, block))
    }

    fn left_click(&self, world: &World, pos: Pos, face: Option<BlockDirection>) -> bool {
        let block = world.get_block_state(to_host(pos)).block_name;
        if materials::is_modified_on_click(&block, false) && !self.use_connected(world, pos, &block) {
            return false;
        }
        let Some(next) = face.map(|face| pos.plus(offset(face))) else { return true };
        !materials::is_fire(&world.get_block_state(to_host(next)).block_name)
            || self.build(next, &["block-break"], "break that block")
    }

    fn right_click(
        &self,
        world: &World,
        pos: Pos,
        face: Option<BlockDirection>,
        item: &str,
    ) -> bool {
        let block = world.get_block_state(to_host(pos)).block_name;
        let next = pos.plus(face.map_or((0, 0, 0), offset));
        self.place_with(pos, next, plain(item), plain(&block)) && {
            let applied = !item.is_empty() && materials::is_applied_to(item, &block);
            (!(applied || materials::is_modified_on_click(&block, true))
                || self.use_connected(world, pos, &block))
                && (!applied || self.build(pos, &["block-place"], "place that block"))
        }
    }

    /// Items that put something into the world other than their own block.
    fn place_with(&self, clicked: Pos, next: Pos, item: &str, block: &str) -> bool {
        match item {
            "tnt" => self.use_block(clicked, "tnt"),
            "water_bucket" | "lava_bucket" => {
                self.build(next, &["block-place"], "place that block")
            }
            "flint_and_steel" | "fire_charge" => {
                // These light the block itself.
                let lit = block == "tnt" || block.contains("campfire") || block.contains("candle");
                lit || self.build(next, &["block-place", "lighter"], "place fire")
            }
            "armor_stand" | "end_crystal" | "painting" | "item_frame" | "glow_item_frame" => {
                self.build(next, &[], "place things")
            }
            _ if item.ends_with("minecart") => {
                self.build(clicked, &["vehicle-place"], "place vehicles")
            }
            _ if is_boat_item(item) => self.build(next, &["vehicle-place"], "place vehicles"),
            _ if item.ends_with("_spawn_egg") || !item.is_empty() && materials::is_cushion(item) => {
                self.build(next, &[], "place things")
            }
            _ => true,
        }
    }

    fn ride(&self, pos: Pos) -> bool {
        self.build(pos, &["ride", "interact"], "ride that")
    }

    fn use_entity(&self, entity: &Entity, sneaking: bool) -> bool {
        let (kind, pos) = (Kind::of(entity), block_of(entity.get_position()));
        match kind {
            Kind::Hostile | Kind::Ambient | Kind::Npc | Kind::Player => true,
            Kind::Building | Kind::Minecart { inventory: true } => {
                self.build(pos, &[], "change that")
            }
            // Sneaking opens the inventory instead of riding.
            Kind::Boat { chest: true } | Kind::Horse if sneaking => {
                self.build(pos, &["chest-access"], "open that")
            }
            // Riding is checked when it starts.
            Kind::Boat { .. } | Kind::Minecart { .. } | Kind::Horse => true,
            Kind::Saddled if has_saddle(entity) => true,
            Kind::Saddled | Kind::Creature | Kind::Other => {
                self.build(pos, &["interact"], "use that")
            }
        }
    }

    /// Leashing, taking off the leash and shearing.
    fn handle_animal(&self, entity: &Entity, flags: &[&str]) -> bool {
        let pos = block_of(entity.get_position());
        match Kind::of(entity) {
            Kind::Hostile | Kind::Ambient | Kind::Npc | Kind::Player => {
                self.decide(pos, "use that", |query, subject| {
                    query.states(subject, flags) != Some(false)
                })
            }
            Kind::Horse | Kind::Boat { .. } | Kind::Minecart { .. } => {
                self.build(pos, flags, "use that")
            }
            Kind::Building => self.build(pos, flags, "change that"),
            Kind::Saddled | Kind::Creature | Kind::Other => {
                self.build(pos, &[&["interact"], flags].concat(), "use that")
            }
        }
    }

    /// `creeper` is set when one explodes.
    fn damage(&self, victim: &Entity, creeper: bool) -> bool {
        let pos = block_of(victim.get_position());
        let kind = Kind::of(victim);
        // The option leaves it to the flag whether creepers hurt. Without it they always do.
        let harmless = state().config.regions.explosion_flags_block_entity_damage;
        let (flags, what): (&[&str], _) = match kind {
            Kind::Hostile | Kind::Ambient => {
                return !(creeper && harmless)
                    || self.decide(pos, "hit that", |query, subject| {
                        query.state(subject, "creeper-explosion") != Some(false)
                    });
            }
            Kind::Player => {
                if let Cause::Player { player, indirect: false } = &self.cause
                    && actor::id(player) != uuid::to_string(victim.get_uuid())
                {
                    return self.pvp(player, pos);
                }
                return !(creeper && harmless)
                    || self.decide(pos, "damage that", |query, subject| {
                        query.state(subject, "creeper-explosion") != Some(false)
                    });
            }
            Kind::Boat { .. } | Kind::Minecart { .. } => (&["vehicle-destroy"], "change that"),
            Kind::Building => (&[], "change that"),
            Kind::Npc | Kind::Creature | Kind::Horse | Kind::Saddled => {
                (&["damage-animals"], "harm that")
            }
            Kind::Other => (&["interact"], "hit that"),
        };
        if creeper {
            return self.decide(pos, what, |query, subject| {
                let denied = |flag| query.state(subject, flag) == Some(false);
                !flags.iter().any(|flag| denied(flag))
                    && !(harmless && denied("creeper-explosion"))
            });
        }
        self.build(pos, flags, what)
    }

    /// Nobody bypasses this.
    fn pvp(&self, attacker: &Player, victim: Pos) -> bool {
        let own = block_of(attacker.get_position());
        let allowed = self.ask(victim, |query, subject| {
            query.test_build(subject, &["pvp"]) && query.state(subject, "pvp") != Some(false)
        }) && self.ask(own, |query, subject| query.state(subject, "pvp") != Some(false));
        if !allowed {
            self.tell(attacker, victim, "PvP");
        }
        allowed
    }
}

/// How WorldGuard tells entities apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hostile,
    Ambient,
    Npc,
    Player,
    Boat { chest: bool },
    Minecart { inventory: bool },
    /// Horses and others that one rides without a saddle in the hand.
    Horse,
    /// Only ridden with a saddle.
    Saddled,
    /// Hanging things, armor stands, end crystals and allays.
    Building,
    Creature,
    Other,
}

impl Kind {
    fn of(entity: &Entity) -> Self {
        use EntityType as E;
        let kind = entity.get_type();
        match kind {
            E::Player => Self::Player,
            E::Villager | E::WanderingTrader => Self::Npc,
            E::Bat => Self::Ambient,
            E::Minecart | E::FurnaceMinecart | E::CommandBlockMinecart | E::SpawnerMinecart
            | E::TntMinecart => Self::Minecart { inventory: false },
            E::ChestMinecart | E::HopperMinecart => Self::Minecart { inventory: true },
            E::Horse | E::Donkey | E::Mule | E::Llama | E::TraderLlama | E::Camel | E::CamelHusk
            | E::SkeletonHorse | E::ZombieHorse | E::HappyGhast | E::Nautilus
            | E::ZombieNautilus => Self::Horse,
            E::Pig | E::Strider => Self::Saddled,
            E::ItemFrame | E::GlowItemFrame | E::Painting | E::LeashKnot | E::ArmorStand
            | E::EndCrystal | E::Allay => Self::Building,
            E::Blaze | E::Bogged | E::Breeze | E::CaveSpider | E::Creaking | E::Creeper
            | E::Drowned | E::ElderGuardian | E::EnderDragon | E::Enderman | E::Endermite
            | E::Evoker | E::Frostbite | E::Ghast | E::Giant | E::Guardian | E::Hoglin | E::Husk
            | E::Illusioner | E::MagmaCube | E::Parched | E::Phantom | E::Piglin
            | E::PiglinBrute | E::Pillager | E::Ravager | E::Shulker | E::Silverfish
            | E::Skeleton | E::Slime | E::Spider | E::Stray | E::Vex | E::Vindicator | E::Warden
            | E::Witch | E::Wither | E::WitherSkeleton | E::Zoglin | E::Zombie
            | E::ZombieVillager | E::ZombifiedPiglin => Self::Hostile,
            _ if is_boat(kind) => Self::Boat { chest: is_chest_boat(kind) },
            _ if entity.is_mob() => Self::Creature,
            _ => Self::Other,
        }
    }
}

const fn is_chest_boat(kind: EntityType) -> bool {
    use EntityType as E;
    matches!(
        kind,
        E::AcaciaChestBoat | E::BambooChestRaft | E::BirchChestBoat | E::CherryChestBoat
            | E::DarkOakChestBoat | E::JungleChestBoat | E::MangroveChestBoat | E::OakChestBoat
            | E::PaleOakChestBoat | E::PoplarChestBoat | E::SpruceChestBoat
    )
}

const fn is_boat(kind: EntityType) -> bool {
    use EntityType as E;
    is_chest_boat(kind)
        || matches!(
            kind,
            E::AcaciaBoat | E::BambooRaft | E::BirchBoat | E::CherryBoat | E::DarkOakBoat
                | E::JungleBoat | E::MangroveBoat | E::OakBoat | E::PaleOakBoat | E::PoplarBoat
                | E::SpruceBoat
        )
}

fn is_boat_item(item: &str) -> bool {
    item.ends_with("_boat") || item.ends_with("_raft")
}

fn has_saddle(entity: &Entity) -> bool {
    entity
        .as_living()
        .is_some_and(|living| living.get_equipment(EquipmentSlot::Saddle).is_some())
}

/// The other half of a bed or a double chest.
fn connected(world: &World, pos: Pos) -> Option<Pos> {
    let state = world.get_block_state(to_host(pos));
    let get = |name: &str| {
        state.properties.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    };
    let (x, _, z) = named_offset(get("facing")?)?;
    if materials::is_bed(&state.block_name) {
        let side = if get("part")? == "foot" { 1 } else { -1 };
        return Some(pos.plus((x * side, 0, z * side)));
    }
    if !state.block_name.ends_with("chest") {
        return None;
    }
    match get("type")? {
        "left" => Some(pos.plus((-z, 0, x))),
        "right" => Some(pos.plus((z, 0, -x))),
        _ => None,
    }
}

async fn item_in(player: &Player, hand: Hand) -> String {
    match player.get_item_in_hand(hand) {
        Some(item) => item.get_registry_key().await,
        None => String::new(),
    }
}

fn entity_in(server: &Server, world: &World, id: i32) -> Option<Entity> {
    world.get_entity_by_id(id).or_else(|| Some(player_by_entity(server, id)?.as_entity()))
}

fn player_by_entity(server: &Server, id: i32) -> Option<Player> {
    let id = u32::try_from(id).ok()?;
    server.get_all_players().into_iter().find(|player| player.as_entity().get_id() == id)
}

/// For events that don't say in which world they are.
fn entity_anywhere(server: &Server, id: i32) -> Option<(Entity, World)> {
    server
        .get_all_worlds()
        .into_iter()
        .find_map(|world| world.get_entity_by_id(id).map(|entity| (entity, world)))
}

/// Who is behind an entity. Mobs act for the player that they are after.
fn cause_of(server: &Server, entity: &Entity) -> Cause {
    use EntityType as E;
    let kind = entity.get_type();
    if kind == E::Player {
        return server
            .get_player_by_uuid(entity.get_uuid())
            .map_or(Cause::Unknown, |player| Cause::Player { player, indirect: false });
    }
    // The server doesn't tell who shot these or lit them.
    let unknown = matches!(
        kind,
        E::Tnt | E::SulfurCube | E::Fireball | E::SmallFireball | E::DragonFireball
            | E::WitherSkull | E::WindCharge | E::BreezeWindCharge | E::FireworkRocket
            | E::AreaEffectCloud
    );
    if unknown || matches!(Kind::of(entity), Kind::Boat { .. } | Kind::Minecart { .. }) {
        return Cause::Unknown;
    }
    entity
        .as_mob()
        .and_then(|mob| mob.get_target())
        .filter(|target| target.get_type() == E::Player)
        .and_then(|target| server.get_player_by_uuid(target.get_uuid()))
        .map_or_else(
            || Cause::At(block_of(entity.get_position())),
            |player| Cause::Player { player, indirect: true },
        )
}

fn cause_of_id(server: &Server, world: &World, id: Option<i32>) -> Cause {
    id.and_then(|id| entity_in(server, world, id))
        .map_or(Cause::Unknown, |entity| cause_of(server, &entity))
}

/// Handlers of everything that is protected.
#[derive(Clone, Copy)]
pub struct Guard;

/// Cancels the event if the block says that it isn't allowed.
macro_rules! guard {
    ($event:ident, |$server:ident, $data:ident| $allowed:block) => {
        impl EventHandler<$event> for Guard {
            async fn handle(&self, $server: Server, event: EventRef<'_, $event>) {
                let Ok($data) = event.get() else { return };
                if $data.cancelled {
                    return;
                }
                _ = &$server;
                let allowed: bool = async { $allowed }.await;
                if !allowed {
                    _ = event.update(|event| event.cancelled = true);
                }
            }
        }
    };
}

guard!(PlayerInteractEvent, |server, data| {
    let Some(pos) = data.clicked_pos.map(from_host) else {
        // Boats are put on water, which a click doesn't hit.
        let item = item_in(&data.player, data.hand).await;
        if !is_boat_item(&item) {
            return true;
        }
        let Some(hit) = data.player.get_target_block_exact(5.0, true) else { return true };
        let world = data.player.get_world();
        let check = Check::player(data.player, &world);
        return check.build(from_host(hit.pos), &["vehicle-place"], "place vehicles");
    };
    let left = data.action == InteractAction::LeftClickBlock;
    click(data.player, pos, data.clicked_face, data.hand, left).await
});

/// Whether a click on a block may go on.
async fn click(
    player: Player,
    pos: Pos,
    face: Option<BlockDirection>,
    hand: Hand,
    left: bool,
) -> bool {
    let world = player.get_world();
    let item = item_in(&player, hand).await;
    if hand == Hand::Right && select::is_wand(&player, &item) {
        select::wand_click(&player, &world.get_dimension(), left, pos).await;
        return false;
    }
    let check = Check::player(player, &world);
    if left {
        check.left_click(&world, pos, face)
    } else {
        check.right_click(&world, pos, face, &item)
    }
}

guard!(BlockBreakEvent, |server, data| {
    let Some(player) = data.player else { return true };
    let item = item_in(&player, Hand::Right).await;
    if select::is_wand(&player, &item) {
        return false;
    }
    let check = Check::player(player, &data.target_world);
    check.build(from_host(data.block_pos), &["block-break"], "break that block")
});

guard!(BlockPlaceEvent, |server, data| {
    let world = data.player.get_world();
    let check = Check::player(data.player, &world);
    let pos = from_host(data.block_pos);
    if materials::is_fire(&data.block_placed) {
        check.build(pos, &["block-place", "lighter"], "place fire")
    } else {
        check.build(pos, &["block-place"], "place that block")
    }
});

guard!(SignChangeEvent, |server, data| {
    let check = Check::player(data.player, &data.target_world);
    check.build(from_host(data.block_pos), &["block-place"], "place that block")
});

guard!(PlayerTakeLecternBookEvent, |server, data| {
    let world = data.player.get_world();
    let check = Check::player(data.player, &world);
    check.build(from_host(data.block_pos), &["chest-access"], "take that")
});

guard!(InventoryOpenEvent, |server, data| {
    let Some(pos) = data.block_pos.map(from_host) else { return true };
    let block = data.target_world.get_block_state(to_host(pos)).block_name;
    !materials::is_inventory(&block)
        || Check::player(data.player, &data.target_world)
            .use_connected(&data.target_world, pos, &block)
});

guard!(PlayerBucketEmptyEvent, |server, data| {
    let clicked = from_host(data.block_pos);
    let state = data.target_world.get_block_state(data.block_pos);
    let into = !data.player.as_entity().is_sneaking()
        && (state.block_name.ends_with("cauldron")
            || plain(&data.bucket) != "lava_bucket"
                && state.properties.iter().any(|(name, _)| name == "waterlogged"));
    // The event doesn't say which side was clicked.
    let side = data
        .player
        .get_target_block_exact(6.0, false)
        .filter(|hit| from_host(hit.pos) == clicked)
        .map(|hit| offset(hit.face));
    let pos = if into { clicked } else { clicked.plus(side.unwrap_or_default()) };
    let check = Check::player(data.player, &data.target_world);
    check.build(pos, &["block-place"], "place that block")
});

guard!(PlayerBucketFillEvent, |server, data| {
    let check = Check::player(data.player, &data.target_world);
    check.build(from_host(data.block_pos), &["block-break"], "break that block")
});

guard!(PlayerInteractEntityEvent, |server, data| {
    let world = data.player.get_world();
    let Some(entity) = entity_in(&server, &world, data.entity_id) else { return true };
    let check = Check::player(data.player, &world);
    if data.action == EntityInteractionAction::Attack {
        check.damage(&entity, false)
    } else {
        check.use_entity(&entity, data.sneaking)
    }
});

guard!(PlayerLeashEntityEvent, |server, data| {
    animal(&server, data.player, data.entity_id, &["ride", "interact"])
});
guard!(PlayerUnleashEntityEvent, |server, data| {
    animal(&server, data.player, data.entity_id, &[])
});
guard!(PlayerShearEntityEvent, |server, data| {
    animal(&server, data.player, data.entity_id, &[])
});

fn animal(server: &Server, player: Player, entity: i32, flags: &[&str]) -> bool {
    let world = player.get_world();
    entity_in(server, &world, entity)
        .is_none_or(|entity| Check::player(player, &world).handle_animal(&entity, flags))
}

guard!(EntityMountEvent, |server, data| {
    let Some(player) = player_by_entity(&server, data.entity_id) else { return true };
    let world = player.get_world();
    let Some(vehicle) = world.get_entity_by_id(data.mounted_id) else { return true };
    Check::player(player, &world).ride(block_of(vehicle.get_position()))
});

guard!(VehicleDamageEvent, |server, data| {
    let Some((vehicle, world)) = entity_anywhere(&server, data.vehicle_id) else { return true };
    Check::new(cause_of_id(&server, &world, data.attacker_id), &world).damage(&vehicle, false)
});

guard!(VehicleDestroyEvent, |server, data| {
    let Some((vehicle, world)) = entity_anywhere(&server, data.vehicle_id) else { return true };
    let check = Check::new(cause_of_id(&server, &world, data.attacker_id), &world);
    check.build(block_of(vehicle.get_position()), &["vehicle-destroy"], "break vehicles")
});

guard!(EntityDamageByEntityEvent, |server, data| {
    let world = data.target_world;
    let Some(victim) = entity_in(&server, &world, data.entity_id) else { return true };
    let damager = entity_in(&server, &world, data.damager_id);
    let kind = damager.as_ref().map(Entity::get_type);
    if state().config.regions.explosion_flags_block_entity_damage {
        // Creepers are below, they need the cause.
        let flag = match kind {
            Some(EntityType::Fireball | EntityType::SmallFireball | EntityType::WitherSkull) => {
                Some("ghast-fireball")
            }
            Some(EntityType::EndCrystal) => Some("other-explosion"),
            _ => None,
        };
        let pos = block_of(victim.get_position());
        if let Some(flag) = flag
            && !Check::new(Cause::Unknown, &world).ask(pos, |query, _| query.test_state(flag))
        {
            return false;
        }
    }
    let shooter = data.shooter_uuid.map(|shooter| {
        let player = server.get_player_by_uuid(shooter);
        player.map(|player| Cause::Player { player, indirect: false }).or_else(|| {
            world.get_entity_by_uuid(shooter).map(|shooter| cause_of(&server, &shooter))
        })
    });
    let cause = match (shooter, damager) {
        (Some(cause), _) => cause.unwrap_or(Cause::Unknown),
        (None, Some(damager)) => cause_of(&server, &damager),
        (None, None) => Cause::Unknown,
    };
    Check::new(cause, &world).damage(&victim, kind == Some(EntityType::Creeper))
});

guard!(EntityChangeBlockEvent, |server, data| {
    let pos = from_host(data.block_pos);
    let Some((entity, world)) = entity_anywhere(&server, data.entity_id) else {
        // A block starts to fall, its entity comes next. It belongs to where it came from.
        let mut state = state();
        if state.falling.len() > 1000 {
            state.falling.retain(|_, (since, _)| since.elapsed() < Duration::from_secs(60));
        }
        state.falling.insert(data.entity_id, (Instant::now(), pos));
        return true;
    };
    let origin = state().falling.remove(&data.entity_id).map(|(_, origin)| origin);
    let is_air = |block: &str| plain(block).ends_with("air");
    let breaks = !is_air(&world.get_block_state(data.block_pos).block_name);
    let places = !is_air(&data.new_block);
    let cause = match origin {
        Some(origin) if entity.get_type() == EntityType::FallingBlock => Cause::At(origin),
        _ => cause_of(&server, &entity),
    };
    let check = Check::new(cause, &world);
    let enderman = entity.get_type() == EntityType::Enderman;
    (!enderman || check.ask(pos, |query, _| query.test_state("enderman-grief")))
        && (!breaks || check.build(pos, &["block-break"], "break that block"))
        && (!places || check.build(pos, &["block-place"], "place that block"))
});

guard!(BlockPistonExtendEvent, |server, data| {
    let Some(direction) = named_offset(&data.direction) else { return true };
    piston(&data.target_world, from_host(data.block_pos), direction, &data.blocks)
});

guard!(BlockPistonRetractEvent, |server, data| {
    // The direction is where the piston faces. What it pulls comes the other way.
    let Some((x, y, z)) = named_offset(&data.direction) else { return true };
    piston(&data.target_world, from_host(data.block_pos), (-x, -y, -z), &data.blocks)
});

fn piston(world: &World, piston: Pos, direction: (i32, i32, i32), blocks: &[BlockPos]) -> bool {
    let check = Check::new(Cause::At(piston), world);
    let may = |pos: Pos, flag: &str| {
        check.ask(pos, |query, subject| {
            query.test_state("pistons") && query.test_build(subject, &[flag])
        })
    };
    blocks.iter().all(|block| {
        let pos = from_host(*block);
        let moves = matches!(
            world.get_block_state(*block).piston_behavior,
            PistonBehavior::Normal | PistonBehavior::PushOnly
        );
        may(pos, "block-break") && (!moves || may(pos.plus(direction), "block-place"))
    })
}

guard!(BlockSpreadEvent, |server, data| {
    // Only fire is reported. Its source may have been put out already.
    let check = Check::new(Cause::At(from_host(data.source_pos)), &data.target_world);
    let flags = ["block-place", "lighter", "fire-spread"];
    check.build(from_host(data.target_pos), &flags, "place fire")
});

guard!(BlockBurnEvent, |server, data| {
    let world = data.target_world;
    let pos = from_host(data.block_pos);
    let fires: Vec<Pos> = SIDES
        .iter()
        .map(|side| pos.plus(*side))
        .filter(|pos| materials::is_fire(&world.get_block_state(to_host(*pos)).block_name))
        .collect();
    let spreads = Check::new(Cause::Unknown, &world)
        .ask(pos, |query, _| query.test_state("fire-spread"));
    let (allowed, denied): (Vec<Pos>, Vec<Pos>) = fires.into_iter().partition(|fire| {
        spreads && Check::new(Cause::At(*fire), &world).build(pos, &["block-break"], "")
    });
    // Fire that was put out may still burn something once. Then nobody knows where it was.
    let burns = spreads
        && (!allowed.is_empty()
            || denied.is_empty()
                && Check::new(Cause::Unknown, &world).build(pos, &["block-break"], ""));
    if !denied.is_empty() {
        // Fire that may not burn anything goes out.
        schedule_delayed_task(1, move |server| async move {
            _ = &server;
            for fire in denied {
                if materials::is_fire(&world.get_block_state(to_host(fire)).block_name) {
                    world.set_block_state(to_host(fire), 0, BlockFlags::NOTIFY_NEIGHBORS | BlockFlags::NOTIFY_LISTENERS).await;
                }
            }
        });
    }
    burns
});

guard!(InventoryMoveItemEvent, |server, data| {
    if state().config.event_handling.ignore_hopper_item_move_events {
        return true;
    }
    let (source, target) = (from_host(data.source_pos), from_host(data.target_pos));
    let world = data.target_world;
    let uses = |hopper: Pos, container: Pos| {
        let block = world.get_block_state(to_host(container)).block_name;
        Check::new(Cause::At(hopper), &world).use_connected(&world, container, &block)
    };
    // Which of two hoppers moves the item isn't said. One pushes to where it points, the other
    // pulls from above. If either may, the item gets there.
    let is_hopper = |state: &pumpkin_plugin_api::BlockState| plain(&state.block_name) == "hopper";
    let state = world.get_block_state(data.source_pos);
    let facing = state.properties.iter().find(|(name, _)| name == "facing");
    let points = facing.and_then(|(_, facing)| named_offset(facing)).map(|side| source.plus(side));
    let pushes = is_hopper(&state) && points == Some(target);
    let pulls =
        source == target.plus((0, 1, 0)) && is_hopper(&world.get_block_state(data.target_pos));
    let allowed = pushes && uses(source, target) || pulls && uses(target, source);
    if allowed || !pushes && !pulls {
        return true;
    }
    if crate::state().config.event_handling.break_hoppers_on_denied_move {
        let hopper = if pushes { data.source_pos } else { data.target_pos };
        schedule_delayed_task(1, move |server| async move {
            _ = &server;
            if is_hopper_at(&world, hopper) {
                let flags = BlockFlags::NOTIFY_NEIGHBORS | BlockFlags::NOTIFY_LISTENERS;
                world.break_block(hopper, true, flags).await;
            }
        });
    }
    false
});

fn is_hopper_at(world: &World, pos: BlockPos) -> bool {
    plain(&world.get_block_state(pos).block_name) == "hopper"
}

impl EventHandler<EntityExplodeEvent> for Guard {
    async fn handle(&self, server: Server, event: EventRef<'_, EntityExplodeEvent>) {
        use EntityType as E;
        let Ok(data) = event.get() else { return };
        let world = data.target_world;
        let entity = world.get_entity_by_id(data.entity_id);
        // TNT and end crystals are gone by now. A crystal always has a power of 6, which only
        // happens to a minecart with TNT by a rare chance.
        let crystal = (data.yield_rate * 6.0 - 1.0).abs() < 1e-4;
        let gone = if crystal { E::EndCrystal } else { E::Tnt };
        let kind = entity.as_ref().map_or(gone, Entity::get_type);
        let cause = match &entity {
            Some(entity) => cause_of(&server, entity),
            None if crystal => Cause::At(block_of(data.position)),
            None => Cause::Unknown,
        };
        let check = Check::new(cause, &world);
        // These flags are for everyone. Some take all blocks away if one is denied.
        let (flag, all, breaks): (_, _, &[&str]) = match kind {
            E::Tnt | E::TntMinecart | E::SulfurCube => (None, false, &["block-break", "tnt"]),
            E::Creeper => (Some("creeper-explosion"), false, &["block-break"]),
            E::EnderDragon => (Some("enderdragon-block-damage"), false, &["block-break"]),
            E::EndCrystal => (Some("other-explosion"), false, &["block-break"]),
            E::Fireball | E::SmallFireball | E::DragonFireball | E::WitherSkull => {
                (Some("ghast-fireball"), true, &["block-break"])
            }
            E::Wither => (Some("wither-damage"), true, &["block-break"]),
            // They only blow things away.
            E::WindCharge | E::BreezeWindCharge => return,
            _ => (Some("other-explosion"), true, &["block-break"]),
        };
        let mut blocks: Vec<Pos> = data.affected_blocks.iter().copied().map(from_host).collect();
        let count = blocks.len();
        if let Some(flag) = flag {
            blocks.retain(|pos| check.ask(*pos, |query, _| query.test_state(flag)));
        }
        let harmless = state().config.regions.explosion_flags_block_entity_damage;
        let denied = blocks.len() < count;
        let cancel = denied && (harmless || kind == E::Wither);
        if denied && (all || cancel) {
            blocks.clear();
        }
        blocks.retain(|pos| check.build(*pos, breaks, ""));
        if blocks.len() < count || cancel {
            _ = event.update(|event| {
                event.affected_blocks = blocks.into_iter().map(to_host).collect();
                event.cancelled |= cancel;
            });
        }
    }
}

impl EventHandler<BlockExplodeEvent> for Guard {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockExplodeEvent>) {
        let Ok(data) = event.get() else { return };
        let check = Check::new(Cause::At(from_host(data.block_pos)), &data.target_world);
        let flags = ["block-break", "other-explosion"];
        let blocks: Vec<BlockPos> = data
            .affected_blocks
            .iter()
            .copied()
            .filter(|pos| check.build(from_host(*pos), &flags, ""))
            .collect();
        if blocks.len() < data.affected_blocks.len() {
            _ = event.update(|event| event.affected_blocks = blocks);
        }
    }
}

impl EventHandler<PlayerLeaveEvent> for Guard {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        let Ok(data) = event.get() else { return };
        let id = actor::id(&data.player);
        let mut state = state();
        state.selections.remove(&id);
        state.viewers.remove(&id);
        state.bypass_disabled.remove(&id);
    }
}

/// Clicks on blocks by Bedrock players, for which the server has no event.
impl EventHandler<PacketReceivedEvent> for Guard {
    async fn handle(&self, server: Server, event: EventRef<'_, PacketReceivedEvent>) {
        let Ok(data) = event.get() else { return };
        let (pos, face, left) = match &data.packet {
            _ if data.cancelled => return,
            ServerboundPacket::Bedrock(Bedrock::SInventoryTransaction(packet)) => {
                match &packet.transaction_data {
                    TransactionData::UseItem(used) if used.action_type == 0 => {
                        (used.block_position, i32::from(used.block_face), false)
                    }
                    _ => return,
                }
            }
            ServerboundPacket::Bedrock(Bedrock::SPlayerAuthInput(packet)) => {
                let started = packet.block_actions.iter().flatten().find(|action| {
                    action.action == PlayerActionType::StartDestroyBlock
                });
                let Some(action) = started else { return };
                (action.block_pos, action.face, true)
            }
            ServerboundPacket::Bedrock(Bedrock::SPlayerAction(packet))
                if packet.action == PlayerActionType::StartDestroyBlock =>
            {
                (packet.block_position, packet.face, true)
            }
            _ => return,
        };
        let pos = Pos::new(pos.0, pos.1, pos.2);
        let face = match face {
            0 => BlockDirection::Down,
            2 => BlockDirection::North,
            3 => BlockDirection::South,
            4 => BlockDirection::West,
            5 => BlockDirection::East,
            _ => BlockDirection::Up,
        };
        let id = data.player.get_id();
        if click(data.player, pos, Some(face), Hand::Right, left).await {
            return;
        }
        _ = event.update(|event| event.cancelled = true);
        // The client has already shown what it expected.
        if let Some(player) = server.get_player_by_uuid(id) {
            for pos in [pos, pos.plus((0, 1, 0)), pos.plus((0, -1, 0)), pos.plus(offset(face))] {
                player.reset_block_change(to_host(pos));
            }
        }
    }
}

static CONTEXT: Mutex<Option<Context>> = Mutex::new(None);

/// Runs once with the context. Handlers can't be taken off again, so the ones that cost the
/// most only start when they are needed.
fn once(done: &AtomicBool, register: impl FnOnce(&Context)) {
    let context = CONTEXT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(context) = context.as_ref()
        && !done.swap(true, Ordering::Relaxed)
    {
        register(context);
    }
}

/// Needed for wands and regions of Bedrock players. It runs for every packet of everyone.
pub fn watch_packets() {
    static DONE: AtomicBool = AtomicBool::new(false);
    once(&DONE, |context| {
        context.register_event_handler::<PacketReceivedEvent, _>(Guard, EventPriority::Normal, true);
    });
}

/// Starts what only matters once there are regions.
pub fn watch_regions() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if !state().regions.protect_anything() {
        return;
    }
    watch_packets();
    once(&DONE, |context| {
        context
            .register_event_handler::<InventoryMoveItemEvent, _>(Guard, EventPriority::Normal, true);
    });
}

macro_rules! register {
    ($context:ident, $($event:ident)*) => {
        $($context.register_event_handler::<$event, _>(Guard, EventPriority::Normal, true);)*
    };
}

pub fn start(context: Context) {
    register!(context,
        PlayerInteractEvent BlockBreakEvent BlockPlaceEvent SignChangeEvent
        PlayerTakeLecternBookEvent InventoryOpenEvent PlayerBucketEmptyEvent PlayerBucketFillEvent
        PlayerInteractEntityEvent PlayerLeashEntityEvent PlayerUnleashEntityEvent
        PlayerShearEntityEvent EntityMountEvent VehicleDamageEvent VehicleDestroyEvent
        EntityDamageByEntityEvent EntityChangeBlockEvent BlockPistonExtendEvent
        BlockPistonRetractEvent BlockSpreadEvent BlockBurnEvent EntityExplodeEvent
        BlockExplodeEvent PlayerLeaveEvent PlayerCustomPayloadEvent
    );
    *CONTEXT.lock().unwrap_or_else(PoisonError::into_inner) = Some(context);
    watch_regions();
}
