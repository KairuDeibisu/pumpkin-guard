//! The parts of WorldEdit that WorldGuard needs to select an area: `//wand`, `//pos1`, `//pos2`,
//! `//hpos1`, `//hpos2`, `//expand` and `//sel` for clearing it.

use pumpkin_plugin_api::{
    Context, ItemStack, ItemStackExt, Player, Server, World as ServerWorld,
    command::{
        Arg, ArgumentType, Command, CommandError, CommandNode, CommandSender, ConsumedArgs,
        StringType,
    },
    commands::CommandHandler,
};

use crate::{
    actor::{self, Actor, block_pos, has_permission},
    cui, materials, protect,
    region::{Pos, Region, volume},
    state,
    text::{Color, error, of},
};

const WAND: &str = "wooden_axe";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub world: String,
    pub first: Option<Pos>,
    pub second: Option<Pos>,
}

impl Selection {
    pub fn region(&self) -> Option<Region> {
        Some(Region::cuboid(self.first?, self.second?))
    }

    /// Moves the side that the change points to.
    fn expand(&mut self, (dx, dy, dz): (i32, i32, i32), (bottom, top): (i32, i32)) {
        let (Some(a), Some(b)) = (self.first, self.second) else { return };
        let axis = |a: i32, b: i32, change: i32| {
            let moves_first = if change > 0 { a >= b } else { a <= b };
            if moves_first { (a.saturating_add(change), b) } else { (a, b.saturating_add(change)) }
        };
        let ((ax, bx), (ay, by), (az, bz)) =
            (axis(a.x, b.x, dx), axis(a.y, b.y, dy), axis(a.z, b.z, dz));
        self.first = Some(Pos::new(ax, ay.clamp(bottom, top), az));
        self.second = Some(Pos::new(bx, by.clamp(bottom, top), bz));
    }
}

/// The selection of a player, which starts new in another world.
fn change<T>(player: &str, world: &str, change: impl FnOnce(&mut Selection) -> T) -> T {
    let mut state = state();
    let selection = state.selections.entry(player.into()).or_default();
    if selection.world != world {
        *selection = Selection { world: world.into(), ..Selection::default() };
    }
    change(selection)
}

pub fn select(player: &str, world: &str, min: Pos, max: Pos) {
    change(player, world, |s| (s.first, s.second) = (Some(min), Some(max)));
}

/// Sets a corner and returns what to say. `None` if it was there already.
fn set(player: &str, world: &str, first: bool, pos: Pos) -> Option<String> {
    change(player, world, |selection| {
        let corner = if first { &mut selection.first } else { &mut selection.second };
        if corner.replace(pos) == Some(pos) {
            return None;
        }
        let name = if first { "First" } else { "Second" };
        Some(match (selection.first, selection.second) {
            (Some(a), Some(b)) => format!("{name} position set to {pos} ({}).", volume(a, b)),
            _ => format!("{name} position set to {pos}."),
        })
    })
}

/// Whether the item is a wand for this player. Then clicks only select.
pub fn is_wand(player: &Player, item: &str) -> bool {
    materials::plain(item) == WAND && has_permission(player, "selection.pos")
}

pub async fn wand_click(player: &Player, world: &str, first: bool, pos: Pos) {
    if let Some(message) = set(&actor::id(player), world, first, pos) {
        actor::send_overlayless(player, of(&message, Color::LightPurple));
        cui::update(player, false).await;
    }
}

fn bounds(world: &ServerWorld) -> (i32, i32) {
    (world.get_min_y(), world.get_max_y() - 1)
}

#[derive(Clone, Copy)]
enum Kind {
    Wand,
    Pos { first: bool },
    Hpos { first: bool },
    Expand,
    Clear,
}

impl Kind {
    const fn permission(self) -> &'static str {
        match self {
            Self::Wand => "wand",
            Self::Pos { .. } => "selection.pos",
            Self::Hpos { .. } => "selection.hpos",
            Self::Expand => "selection.expand",
            // WorldEdit asks for none.
            Self::Clear => "region",
        }
    }
}

impl CommandHandler for Kind {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let actor = Actor::new(sender);
        let input = match args.get_value("arguments") {
            Arg::Simple(text) | Arg::Msg(text) => text,
            _ => String::new(),
        };
        match self.run(&actor, input.trim()).await {
            Ok(()) => Ok(1),
            Err(message) => {
                actor.send(error(&message));
                Ok(0)
            }
        }
    }
}

impl Kind {
    async fn run(self, actor: &Actor, input: &str) -> Result<(), String> {
        let Some(player) = &actor.player else {
            return Err("You must provide coordinates as console.".into());
        };
        if !matches!(self, Self::Clear) && !has_permission(player, self.permission()) {
            return Err("You are not permitted to do that. Are you in the right mode?".into());
        }
        let world = player.get_world();
        let dimension = world.get_dimension();
        match self {
            Self::Wand => {
                protect::watch_packets();
                let wand = ItemStack::of(WAND, 1);
                player.get_inventory().give_item(wand, true).await;
                actor.print("Left click: select pos #1; Right click: select pos #2");
            }
            Self::Pos { first } | Self::Hpos { first } => {
                let pos = if matches!(self, Self::Hpos { .. }) {
                    let target = player.get_target_block_exact(300.0, false);
                    let target = target.ok_or("No block in sight!")?;
                    Pos::new(target.pos.x, target.pos.y, target.pos.z)
                } else if input.is_empty() {
                    block_pos(player)
                } else {
                    parse_pos(input, block_pos(player))?
                };
                let message = set(&actor.id, &dimension, first, pos)
                    .ok_or("Position already set.")?;
                actor.print(&message);
            }
            Self::Expand => {
                let look = player.get_pitch();
                let facing = facing(player.get_yaw(), look);
                let bounds = bounds(&world);
                let message = change(&actor.id, &dimension, |selection| {
                    let old = selection.region().ok_or("Make a region selection first.")?.volume();
                    let message = expand(selection, input, facing, bounds)?;
                    let new = selection.region().map_or(0, |region| region.volume());
                    Ok::<_, String>(message.replace("{0}", &(new - old).to_string()))
                });
                actor.print(&message?);
            }
            Self::Clear => {
                if !input.is_empty() {
                    return Err("Only cuboid selections exist. //sel alone clears yours.".into());
                }
                state().selections.remove(&actor.id);
                actor.print("Selection cleared.");
            }
        }
        cui::update(player, false).await;
        Ok(())
    }
}

/// `x,y,z`, each may be relative with `~`.
fn parse_pos(input: &str, own: Pos) -> Result<Pos, String> {
    let invalid = || format!("Invalid value for <coordinates> (acceptable values are block vector: x,y,z): {input}");
    let parts: Vec<&str> = input.split(',').map(str::trim).collect();
    let [x, y, z] = parts[..] else { return Err(invalid()) };
    let number = |text: &str, own: i32| match text.strip_prefix('~') {
        Some("") => Ok(own),
        Some(offset) => offset.parse::<i32>().map(|offset| own.saturating_add(offset)),
        None => text.parse(),
    };
    match (number(x, own.x), number(y, own.y), number(z, own.z)) {
        (Ok(x), Ok(y), Ok(z)) => Ok(Pos::new(x, y, z)),
        _ => Err(invalid()),
    }
}

type Direction = (i32, i32, i32);

fn facing(yaw: f32, pitch: f32) -> Direction {
    if pitch > 67.5 {
        return (0, -1, 0);
    }
    if pitch < -67.5 {
        return (0, 1, 0);
    }
    match (yaw.rem_euclid(360.0) + 45.0) as i32 / 90 % 4 {
        0 => (0, 0, 1),
        1 => (-1, 0, 0),
        2 => (0, 0, -1),
        _ => (1, 0, 0),
    }
}

/// The direction by its name or first letter, or relative to where the player looks.
fn direction(name: &str, facing: Direction) -> Option<Direction> {
    let (x, _, z) = if facing.1 == 0 { facing } else { (0, 0, 1) };
    Some(match name.to_ascii_lowercase().as_str() {
        "me" | "m" | "f" | "forward" => facing,
        "b" | "back" => (-facing.0, -facing.1, -facing.2),
        "l" | "left" => (z, 0, -x),
        "r" | "right" => (-z, 0, x),
        "n" | "north" => (0, 0, -1),
        "s" | "south" => (0, 0, 1),
        "w" | "west" => (-1, 0, 0),
        "e" | "east" => (1, 0, 0),
        "u" | "up" => (0, 1, 0),
        "d" | "down" => (0, -1, 0),
        _ => return None,
    })
}

/// `vert`, or an amount, one for the other side, and directions.
fn expand(
    selection: &mut Selection,
    input: &str,
    facing: Direction,
    bounds: (i32, i32),
) -> Result<&'static str, String> {
    if input.eq_ignore_ascii_case("vert") {
        let height = bounds.1 - bounds.0 + 1;
        selection.expand((0, height, 0), bounds);
        selection.expand((0, -height, 0), bounds);
        return Ok("Region expanded {0} blocks (top-to-bottom).");
    }
    let mut words = input.split_whitespace().peekable();
    let usage = || "Usage: //expand <amount> [reverseAmount] [direction]".to_owned();
    let amount: i32 = words.next().and_then(|word| word.parse().ok()).ok_or_else(usage)?;
    let reverse: i32 = match words.peek().and_then(|word| word.parse().ok()) {
        Some(amount) => {
            words.next();
            amount
        }
        None => 0,
    };
    let names = words.next().unwrap_or("me");
    if words.next().is_some() {
        return Err(usage());
    }
    let mut directions = Vec::new();
    for name in names.split(',') {
        directions
            .push(direction(name, facing).ok_or_else(|| format!("Unknown direction: {name}"))?);
    }
    for (x, y, z) in directions {
        for amount in [amount, reverse.saturating_neg()] {
            if amount != 0 {
                let part = |n: i32| n.saturating_mul(amount);
                selection.expand((part(x), part(y), part(z)), bounds);
            }
        }
    }
    Ok("Region expanded {0} blocks")
}

pub async fn register(context: &Context) {
    let commands = [
        (&["/wand"][..], "Get the wand item", Kind::Wand),
        (&["/pos1"], "Set position 1", Kind::Pos { first: true }),
        (&["/pos2"], "Set position 2", Kind::Pos { first: false }),
        (&["/hpos1"], "Set position 1 to targeted block", Kind::Hpos { first: true }),
        (&["/hpos2"], "Set position 2 to targeted block", Kind::Hpos { first: false }),
        (&["/expand"], "Expand the selection area", Kind::Expand),
        (&["/sel", ";", "/desel", "/deselect"], "Clear the selection", Kind::Clear),
    ];
    for (names, description, kind) in commands {
        let arguments =
            CommandNode::argument("arguments", &ArgumentType::String(StringType::Greedy));
        let command = Command::new(&names.iter().map(|&name| name.into()).collect::<Vec<_>>(), description)
            .execute(kind)
            .then(arguments.execute(kind));
        let node = format!("{}{}", actor::NAMESPACE, kind.permission());
        context.register_command(command, node).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: (i32, i32) = (-64, 319);

    fn selection() -> Selection {
        let corner = |x, y, z| Some(Pos::new(x, y, z));
        Selection { world: String::new(), first: corner(0, 70, 5), second: corner(4, 64, 0) }
    }

    fn after(input: &str) -> (Pos, Pos) {
        let mut selection = selection();
        expand(&mut selection, input, (0, 0, 1), BOUNDS).unwrap();
        selection.region().unwrap().area().unwrap()
    }

    #[test]
    fn expands_the_right_side() {
        assert_eq!(after("vert"), (Pos::new(0, -64, 0), Pos::new(4, 319, 5)));
        assert_eq!(after("3"), (Pos::new(0, 64, 0), Pos::new(4, 70, 8)));
        assert_eq!(after("3 2 e"), (Pos::new(-2, 64, 0), Pos::new(7, 70, 5)));
        assert_eq!(after("1 u,down"), (Pos::new(0, 63, 0), Pos::new(4, 71, 5)));
        assert_eq!(after("1 left"), (Pos::new(0, 64, 0), Pos::new(5, 70, 5)));
        assert_eq!(after("999 up"), (Pos::new(0, 64, 0), Pos::new(4, 319, 5)));
        assert!(expand(&mut selection(), "x", (0, 0, 1), BOUNDS).is_err());
        assert!(expand(&mut selection(), "1 nowhere", (0, 0, 1), BOUNDS).is_err());
    }

    #[test]
    fn coordinates_and_looks() {
        let own = Pos::new(1, 2, 3);
        assert_eq!(parse_pos("5,-6,~2", own), Ok(Pos::new(5, -6, 5)));
        assert!(parse_pos("5 6 7", own).is_err());
        assert_eq!(facing(0.0, 0.0), (0, 0, 1));
        assert_eq!(facing(-90.0, 10.0), (1, 0, 0));
        assert_eq!(facing(179.0, 0.0), (0, 0, -1));
        assert_eq!(facing(90.0, 80.0), (0, -1, 0));
        // Facing south, east is on the left.
        assert_eq!(direction("l", (0, 0, 1)), Some((1, 0, 0)));
    }
}
