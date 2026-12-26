//! `/region`, a port of WorldGuard's `RegionCommands` and `MemberCommands`.

use pumpkin_plugin_api::{
    Context, Server,
    command::{
        Arg, ArgumentType, Command, CommandError, CommandNode, CommandSender, ConsumedArgs,
        StringType,
    },
    commands::CommandHandler,
    common::GameMode,
    uuid,
};

use crate::{
    actor::{Actor, NAMESPACE, block_pos, match_world, resolve},
    args::Args,
    commit, cui,
    flags::{self, Group},
    printout::{self, Printout},
    region::{Domain, GLOBAL, Region, World, is_valid_id},
    select, state,
    text::{Color, Text, error, of, pages, plain, subtle},
};

struct Sub {
    names: &'static [&'static str],
    flags: &'static str,
    usage: &'static str,
    min: usize,
    max: usize,
}

const fn sub(
    names: &'static [&'static str],
    flags: &'static str,
    usage: &'static str,
    min: usize,
    max: usize,
) -> Sub {
    Sub { names, flags, usage, min, max }
}

const ANY: usize = usize::MAX;
const COMMANDS: [Sub; 21] = [
    sub(&["define", "def", "d", "create"], "ngw:", "[-w <world>] <id> [<owner1> [<owner2> [<owners...>]]]", 1, ANY),
    sub(&["redefine", "update", "move"], "gw:", "[-w <world>] <id>", 1, 1),
    sub(&["claim"], "", "<id>", 1, 1),
    sub(&["select", "sel", "s"], "w:", "[-w <world>] [id]", 0, 1),
    // Not in WorldGuard, which can only show one region at a time, by selecting it.
    sub(&["show"], "", "[on|off]", 0, 1),
    sub(&["info", "i"], "usw:", "[id]", 0, 1),
    sub(&["list"], "np:w:i:s", "[-w world] [-p owner [-n]] [-s] [-i filter] [page]", 0, 1),
    sub(&["flag", "f"], "g:w:eh:", "<id> <flag> [-w world] [-g group] [value]", 2, ANY),
    sub(&["flags"], "p:w:", "[-p <page>] [id]", 0, 2),
    sub(&["setpriority", "priority", "pri"], "w:", "<id> <priority>", 2, 2),
    sub(&["setparent", "parent", "par"], "w:", "<id> [parent-id]", 1, 2),
    sub(&["remove", "delete", "del", "rem"], "fuw:", "<id>", 1, 1),
    sub(&["load", "reload"], "w:", "[world]", 0, ANY),
    sub(&["save", "write"], "w:", "[world]", 0, ANY),
    sub(&["teleport", "tp"], "csw:", "[-w world] [-c|s] <id>", 1, 1),
    sub(&["toggle-bypass", "bypass"], "", "[on|off]", 0, ANY),
    sub(&["addmember", "addmem", "am"], "nw:", "<id> <members...>", 2, ANY),
    sub(&["addowner", "ao"], "nw:", "<id> <owners...>", 2, ANY),
    sub(&["removemember", "remmember", "removemem", "remmem", "rm"], "naw:", "<id> <owners...>", 1, ANY),
    sub(&["removeowner", "remowner", "ro"], "naw:", "<id> <owners...>", 1, ANY),
    sub(&["help"], "", "", 0, ANY),
];

/// Why a command didn't work.
struct Failure(Text);

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self(error(&message))
    }
}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self(error(message))
    }
}

type Done = Result<(), Failure>;

const NO_PERMISSION: &str = "You don't have permission.";

fn allow(allowed: bool) -> Done {
    if allowed { Ok(()) } else { Err(NO_PERMISSION.into()) }
}

fn number(text: &str) -> Result<i32, Failure> {
    text.parse().map_err(|_| format!("Number expected; string \"{text}\" given.").into())
}

struct RegionCommand;
impl CommandHandler for RegionCommand {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let input = match args.get_value("arguments") {
            Arg::Simple(text) | Arg::Msg(text) => text,
            _ => String::new(),
        };
        let run = Run { actor: Actor::new(sender), server };
        let done = run.dispatch(input.trim_start()).await;
        if let Some(player) = &run.actor.player {
            cui::update(player, false).await;
        }
        cui::update_regions(&run.server).await;
        match done {
            Ok(()) => Ok(1),
            // `CommandFailed` would say that the command could not be parsed.
            Err(Failure(text)) => {
                run.actor.send(text);
                Ok(0)
            }
        }
    }
}

pub async fn register(context: &Context) {
    let arguments = CommandNode::argument("arguments", &ArgumentType::String(StringType::Greedy));
    let names = ["region", "regions", "rg"].map(str::to_owned);
    let command = Command::new(&names, "Region management commands")
        .execute(RegionCommand)
        .then(arguments.execute(RegionCommand));
    context.register_command(command, format!("{NAMESPACE}region")).await;
}

struct Run {
    actor: Actor,
    server: Server,
}

/// A copy of the regions of a world, for looking at them.
fn world(name: &str) -> World {
    state().regions.worlds.get(name).cloned().unwrap_or_default()
}

/// Changes a region and saves.
fn edit(world: &str, id: &str, change: impl FnOnce(&mut Region)) -> Done {
    commit(|regions| {
        // The global region may not exist yet.
        change(regions.worlds.entry(world.into()).or_default().regions.entry(id.into()).or_default());
    })
    .map_err(Failure::from)
}

impl Run {
    async fn dispatch(&self, input: &str) -> Done {
        let (name, rest) = input.split_once(' ').unwrap_or((input, ""));
        let sub = COMMANDS
            .iter()
            .find(|sub| sub.names.iter().any(|known| known.eq_ignore_ascii_case(name)))
            .filter(|sub| sub.names[0] != "help");
        let Some(sub) = sub else {
            let names: Vec<_> =
                COMMANDS.iter().map(|sub| sub.names[0]).filter(|name| *name != "help").collect();
            return Err(format!("/region <{}>", names.join("|")).into());
        };
        let args = Args::parse(rest, sub.flags)?;
        let usage = |problem: &str| {
            let letters: String = {
                let mut flags = sub.flags.chars().peekable();
                let mut letters = String::new();
                while let Some(flag) = flags.next() {
                    if flags.next_if_eq(&':').is_none() {
                        letters.push(flag);
                    }
                }
                letters
            };
            let letters =
                if letters.is_empty() { String::new() } else { format!("[-{letters}] ") };
            Err(format!("{problem}\n/region {name} {letters}{}", sub.usage).into())
        };
        if args.len() < sub.min {
            return usage("Too few arguments.");
        }
        if args.len() > sub.max {
            return usage("Too many arguments.");
        }
        if let Some(flag) = args.unknown_flag(sub.flags) {
            return usage(&format!("Unknown flag: {flag}"));
        }
        match sub.names[0] {
            "define" => self.define(&args),
            "redefine" => self.redefine(&args),
            "claim" => self.claim(&args),
            "select" => self.select(&args),
            "show" => self.show(&args),
            "info" => self.info(&args),
            "list" => self.list(&args),
            "flag" => self.flag(&args),
            "flags" => self.flags(&args),
            "setpriority" => self.set_priority(&args),
            "setparent" => self.set_parent(&args),
            "remove" => self.remove(&args),
            "load" => self.load(&args),
            "save" => self.save(&args),
            "teleport" => self.teleport(&args).await,
            "toggle-bypass" => self.toggle_bypass(&args),
            "addmember" => self.add_people(&args, false),
            "addowner" => self.add_people(&args, true),
            "removemember" => self.remove_people(&args, false),
            _ => self.remove_people(&args, true),
        }
    }

    fn world_name(&self, args: &Args) -> Result<String, Failure> {
        if let Some(name) = args.value('w') {
            return match_world(&self.server, name)
                .map(|world| world.get_dimension())
                .ok_or_else(|| "No world by that exact name found.".into());
        }
        self.actor
            .player
            .as_ref()
            .map(|player| player.get_world().get_dimension())
            .ok_or_else(|| "Please specify the world with -w world_name.".into())
    }

    fn check_id(id: &str, allow_global: bool) -> Done {
        if !is_valid_id(id) {
            return Err(format!(
                "The region name of '{id}' contains characters that are not allowed."
            )
            .into());
        }
        if !allow_global && id.eq_ignore_ascii_case(GLOBAL) {
            return Err("Sorry, you can't use __global__ here.".into());
        }
        Ok(())
    }

    /// The id as it was made. The global region always exists.
    fn existing(world: &World, id: &str, allow_global: bool) -> Result<String, Failure> {
        Self::check_id(id, allow_global)?;
        if let Some(id) = world.find(id) {
            return Ok(id.into());
        }
        if id.eq_ignore_ascii_case(GLOBAL) {
            return Ok(GLOBAL.into());
        }
        Err(format!("No region could be found with the name of '{id}'.").into())
    }

    /// `command` has `%id%` for picking one of several.
    fn standing_in(
        &self,
        world: &World,
        allow_global: bool,
        command: &str,
        permission: &str,
    ) -> Result<String, Failure> {
        let found = self
            .actor
            .player
            .as_ref()
            .map(|player| world.applicable(block_pos(player)))
            .unwrap_or_default();
        match found[..] {
            [] if allow_global => {
                self.actor.print_debug(
                    "You're not standing in any regions. Using the global region for this world instead.",
                );
                Ok(GLOBAL.into())
            }
            [] => Err("You're not standing in a region. Specify an ID if you want to select a specific region.".into()),
            [region] => Ok(region.into()),
            _ => {
                let shown: Vec<&str> = found
                    .iter()
                    .copied()
                    .filter(|region| self.actor.may_with(permission, world, region))
                    .collect();
                let hidden = found.len() - shown.len();
                let list = plain("").add(of("Current regions: ", Color::Gold));
                for (i, region) in shown.iter().enumerate() {
                    if i > 0 {
                        list.push(plain(", "));
                    }
                    list.push(
                        of(region, Color::Aqua)
                            .hover(plain("Click to pick this region"))
                            .run(&command.replace("%id%", region)),
                    );
                }
                if shown.is_empty() {
                    list.push(subtle(&format!("{hidden} hidden regions")));
                } else if hidden > 0 {
                    list.push(subtle(&format!(", and {hidden} hidden regions")));
                }
                self.actor.send(list);
                Err("You're standing in several regions (please pick one).".into())
            }
        }
    }

    fn selection(&self) -> Result<Region, Failure> {
        state().selections.get(&self.actor.id).and_then(select::Selection::region).ok_or_else(|| {
            "Please select an area first. Use WorldEdit to make a selection! (see: https://worldedit.enginehub.org/en/latest/usage/regions/selections/).".into()
        })
    }

    /// What WorldGuard says after a region got its area.
    fn explain_new(&self, world_name: &str, id: &str) {
        let world = world(world_name);
        if let Some((min, max)) = world.regions[id].area() {
            let height = max.y - min.y;
            if height <= 2 {
                self.actor.print_debug(&format!(
                    "(Warning: The height of the region was {} block(s).)",
                    height + 1
                ));
            }
        }
        if world.regions.len() <= 2 {
            self.actor.send(
                subtle("(This region is NOW PROTECTED from modification from others. Don't want that? Use ")
                    .add(of(&format!("/rg flag {id} passthrough allow"), Color::Aqua))
                    .add(subtle(")")),
            );
        }
    }

    fn define(&self, args: &Args) -> Done {
        allow(self.actor.may("define"))?;
        let id = args.get(0).unwrap_or_default();
        Self::check_id(id, false)?;
        let world_name = self.world_name(args)?;
        if world(&world_name).find(id).is_some() {
            return Err(format!("A region with that name already exists. Please choose another name. To change the shape, use /region redefine {id}.").into());
        }
        let mut region = if args.has('g') { Region::default() } else { self.selection()? };
        region.owners = self
            .people(args.from(1), args.has('n'), false)
            .map_err(|e| format!("Failed to add the region '{id}': {e}"))?;
        edit(&world_name, id, |new| *new = region)?;
        self.actor.print(&format!("A new region has been made named '{id}'."));
        self.explain_new(&world_name, id);
        Ok(())
    }

    fn redefine(&self, args: &Args) -> Done {
        let id = args.get(0).unwrap_or_default();
        Self::check_id(id, false)?;
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = Self::existing(&world, id, false)?;
        allow(self.actor.may_with("redefine", &world, &id))?;
        let area = if args.has('g') { Region::default() } else { self.selection()? };
        edit(&world_name, &id, |region| (region.min, region.max) = (area.min, area.max))?;
        self.actor.print(&format!("Region '{id}' has been updated with a new area."));
        self.explain_new(&world_name, &id);
        Ok(())
    }

    fn claim(&self, args: &Args) -> Done {
        let Some(player) = &self.actor.player else { return Err(NOT_A_PLAYER.into()) };
        allow(self.actor.may("claim"))?;
        let id = args.get(0).unwrap_or_default();
        Self::check_id(id, false)?;
        let world_name = player.get_world().get_dimension();
        let world = world(&world_name);
        if world.find(id).is_some() {
            return Err("A region with that name already exists. Please choose another name.".into());
        }
        let mut region = self.selection()?;
        let config = state().config.regions.clone();
        let unlimited = self.actor.may("unlimited");
        if !unlimited && self.owns_too_many(&world, config.max_region_count_per_player.default) {
            return Err("You own too many regions, delete one first to claim a new one.".into());
        }
        let below = world.intersecting(&region);
        if below.iter().any(|id| !world.is_owner(id, &self.actor.id, &self.actor.name)) {
            return Err("This region overlaps with someone else's region.".into());
        }
        if below.is_empty() && config.claim_only_inside_existing_regions {
            return Err("You may only claim regions inside existing regions that you or your group own.".into());
        }
        if !unlimited && region.volume() > config.max_claim_volume {
            return Err(format!(
                "This region is too large to claim.\nMax. volume: {}, your volume: {}",
                config.max_claim_volume,
                region.volume()
            )
            .into());
        }
        if !config.set_parent_on_claim.is_empty() {
            region.parent = world.find(&config.set_parent_on_claim).map(str::to_owned);
        }
        region.owners.unique_ids.insert(self.actor.id.clone());
        let (own_id, own_name) = (self.actor.id.clone(), self.actor.name.clone());
        crate::remember([(own_id, own_name)]);
        edit(&world_name, id, |new| *new = region)?;
        self.actor.print(&format!("A new region has been claimed named '{id}'."));
        Ok(())
    }

    fn owns_too_many(&self, world: &World, limit: i64) -> bool {
        let owned = world
            .regions
            .values()
            .filter(|region| region.owners.contains(&self.actor.id, &self.actor.name))
            .count();
        limit >= 0 && owned as i64 >= limit
    }

    fn select(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = if let Some(id) = args.get(0) {
            Self::existing(&world, id, false)?
        } else {
            let Some(player) = &self.actor.player else { return Err(NOT_A_PLAYER.into()) };
            if player.get_world().get_dimension() != world_name {
                return Err("Please specify a region name.".into());
            }
            let command = format!("/rg select -w \"{world_name}\" %id%");
            self.standing_in(&world, false, &command, "select")?
        };
        allow(self.actor.may_with("select", &world, &id))?;
        self.set_selection(&world, &world_name, &id)
    }

    fn set_selection(&self, world: &World, world_name: &str, id: &str) -> Done {
        if self.actor.player.is_none() {
            return Err(NOT_A_PLAYER.into());
        }
        let Some((min, max)) = world.regions.get(id).and_then(Region::area) else {
            return Err("Can't select that region! The region type 'global' can't be selected.".into());
        };
        select::select(&self.actor.id, world_name, min, max);
        self.actor.print("Region selected as cuboid");
        Ok(())
    }

    /// Sent with the other changes after the command.
    fn show(&self, args: &Args) -> Done {
        if self.actor.player.is_none() {
            return Err(NOT_A_PLAYER.into());
        }
        let on = match args.get(0) {
            Some(word) if word.eq_ignore_ascii_case("on") => Some(true),
            Some(word) if word.eq_ignore_ascii_case("off") => Some(false),
            Some(_) => return Err("Allowed optional arguments are: on, off".into()),
            None => None,
        };
        let shown = cui::show_regions(&self.actor.id, on)
            .ok_or("Your game needs the mod WorldEdit CUI to show regions.")?;
        self.actor.print(if shown { "Regions are now shown." } else { "Regions are no longer shown." });
        Ok(())
    }

    fn info(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = if let Some(id) = args.get(0) {
            Self::existing(&world, id, true)?
        } else if self.actor.player.is_some() {
            let flags = [('u', " -u"), ('s', " -s")];
            let flags: String =
                flags.iter().filter(|(flag, _)| args.has(*flag)).map(|(_, text)| *text).collect();
            let command = format!("/rg info -w \"{world_name}\" %id%{flags}");
            self.standing_in(&world, true, &command, "info")?
        } else {
            return Err("Please specify the region with /region info -w world_name region_name.".into());
        };
        allow(self.actor.may_with("info", &world, &id))?;
        if args.has('s') {
            allow(self.actor.may_with("select", &world, &id))?;
            self.set_selection(&world, &world_name, &id)?;
        }
        let names = !args.has('u');
        let printout = Printout::new(&self.actor, &self.server, &world_name, &world, &id);
        self.actor.send(printout.info(names));
        Ok(())
    }

    fn list(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let page = args.get(0).map_or(Ok(1), number)?.max(1) as usize;
        let mut owner = args.value('p').map(str::to_owned);
        let may_list = |owner: Option<&str>| {
            let own = owner.is_some_and(|owner| owner.eq_ignore_ascii_case(&self.actor.name));
            self.actor.may(if own { "list.own" } else { "list" })
        };
        if !may_list(owner.as_deref()) {
            owner = Some(self.actor.name.clone());
            allow(may_list(owner.as_deref()))?;
        }
        let world = world(&world_name);
        let area = if args.has('s') { Some(self.selection()?) } else { None };
        let filter = args.value('i');
        let names_only = args.has('n');
        // UUID and name of the owner.
        let person = match &owner {
            Some(name) if names_only => Some((String::new(), name.clone())),
            Some(name) => {
                let known = resolve(&self.server, name).map(|(id, _)| id);
                let known = known.or_else(|| {
                    let by_name = |region: &Region| {
                        region.owners.contains("", name) || region.members.contains("", name)
                    };
                    world.regions.values().any(by_name).then(String::new)
                });
                let id = known.ok_or_else(|| {
                    format!("Failed to fetch region list: A user by the name of '{name}' does not seem to exist.")
                })?;
                Some((id, name.clone()))
            }
            None => None,
        };
        // 0 for owners, 1 for members, 2 for all if nobody was asked for.
        let mut entries: Vec<(u8, &str)> = world
            .regions
            .iter()
            .filter(|(id, region)| {
                filter.is_none_or(|filter| id.contains(filter))
                    && (*id == GLOBAL || area.as_ref().is_none_or(|area| region.intersects(area)))
            })
            .filter_map(|(id, region)| {
                let rank = match &person {
                    None => 2,
                    Some((uuid, name)) if region.owners.contains(uuid, name) => 0,
                    Some((uuid, name)) if region.members.contains(uuid, name) => 1,
                    Some(_) => return None,
                };
                Some((rank, id.as_str()))
            })
            .collect();
        entries.sort_unstable_by_key(|(rank, id)| (*rank, person.is_none() && *id != GLOBAL, *id));
        let title = owner.as_ref().map_or("Regions".into(), |name| format!("Regions for {name}"));
        let mut command = format!("/rg list -w \"{world_name}\"");
        if let Some(name) = &owner {
            command += &format!(" -p {name}");
        }
        for (shown, text) in [(names_only, " -n"), (area.is_some(), " -s")] {
            command += if shown { text } else { "" };
        }
        if let Some(filter) = filter {
            command += &format!(" -i {filter}");
        }
        command += " %page%";
        let is_player = self.actor.player.is_some();
        let list = pages(&title, Some(&command), 8, page, entries.len(), |number| {
            let (rank, id) = entries[number];
            let line = plain("").add(of(&format!("{}.", number + 1), Color::LightPurple));
            let mark = match rank {
                0 => Some(("+", Color::DarkAqua, "Region Owner")),
                1 => Some(("-", Color::Aqua, "Region Member")),
                _ => None,
            };
            if let Some((sign, color, hover)) = mark {
                line.push(plain(" "));
                line.push(of(sign, color).hover(of(hover, Color::Gold)));
            }
            line.push(plain(" "));
            line.push(of(id, Color::Gold));
            if is_player && self.actor.may_with("info", &world, id) {
                line.push(plain(" "));
                line.push(
                    subtle("[Info]")
                        .hover(plain("Click for info"))
                        .run(&format!("/rg info -w \"{world_name}\" {id}")),
                );
            }
            let physical = world.regions[id].area().is_some();
            if is_player && physical && self.actor.may_with("teleportcenter", &world, id) {
                line.push(plain(" "));
                line.push(
                    subtle("[TP-Center]")
                        .hover(plain("Click to teleport to the center"))
                        .run(&format!("/rg tp -c -w \"{world_name}\" {id}")),
                );
            }
            line
        });
        self.actor.send(list.map_err(|e| format!("Failed to fetch region list: {e}"))?);
        Ok(())
    }

    fn flag(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let mut value = args.joined(2);
        if args.has('e') {
            if value.is_some() {
                return Err("You cannot use -e(mpty) with a flag value.".into());
            }
            value = Some(String::new());
        }
        let world = world(&world_name);
        let id = Self::existing(&world, args.get(0).unwrap_or_default(), true)?;
        allow(self.actor.may_with("flag.regions", &world, &id))?;
        let name = args.get(1).unwrap_or_default();
        let Some(flag) = flags::fuzzy_match(name) else {
            return Err(Failure(self.unknown_flag(&world, &world_name, &id, name)));
        };
        if value.is_some() {
            self.warn_about(flag);
        }
        allow(self.actor.may_set_flag_to(&world, &id, flag, value.as_deref()))?;
        let group = args.value('g').map(Group::parse).transpose()?;
        let quiet = args.has('h');
        let page = args.value('h').map(number).transpose()?;
        let parsed = value.as_deref().map(|value| flags::parse(flag, value)).transpose()?;
        let removed = parsed.as_ref().is_none_or(Option::is_none) && group.is_none();
        edit(&world_name, &id, |region| {
            let group_flag = format!("{flag}-group");
            match parsed.clone() {
                Some(Some(value)) => _ = region.flags.insert(flag.into(), value),
                Some(None) => _ = region.flags.remove(flag),
                None => {}
            }
            if removed {
                region.flags.remove(flag);
                region.flags.remove(&group_flag);
            }
            match group {
                Some(Group::All) => _ = region.flags.remove(&group_flag),
                Some(group) => _ = region.flags.insert(group_flag, group.name().into()),
                None => {}
            }
        })?;
        if let Some(Some(value)) = &parsed {
            if !quiet {
                let value = printout::flag_value(flag, value);
                self.actor.print(&format!("Region flag {flag} set on '{id}' to '{value}'."));
            }
        } else if removed && !quiet {
            self.actor.print(&format!(
                "Region flag {flag} removed from '{id}'. (Any -g(roups) were also removed.)"
            ));
        }
        match group {
            Some(Group::All) => {
                self.actor.print(&format!("Region group flag for '{flag}' reset to default."));
            }
            Some(_) => self.actor.print(&format!("Region group flag for '{flag}' set.")),
            None => {}
        }
        if let Some(page) = page {
            return self.send_flags(&world_name, &id, page);
        }
        let world = self::world(&world_name);
        let printout = Printout::new(&self.actor, &self.server, &world_name, &world, &id);
        self.actor.send(
            subtle("(Current flags: ").add(printout.flags(false)).add(subtle(")")),
        );
        Ok(())
    }

    fn unknown_flag(&self, world: &World, world_name: &str, id: &str, name: &str) -> Text {
        let mut names: Vec<&str> =
            flags::names().filter(|flag| self.actor.may_set_flag(world, id, flag)).collect();
        names.sort_unstable();
        let list = plain("").add(of("Available flags: ", Color::White));
        for (i, flag) in names.iter().enumerate() {
            let color = if i % 2 == 0 { Color::Gray } else { Color::White };
            list.push(
                of(flag, color)
                    .hover(plain("Click to set"))
                    .suggest(&format!("/rg flag -w \"{world_name}\" {id} {flag} ")),
            );
            list.push(of(", ", Color::White));
        }
        let text = error(&format!("Unknown flag specified: {name}\n")).add(list);
        if self.actor.player.is_none() {
            return text;
        }
        text.add(
            of("Or use the command ", Color::LightPurple).add(
                of(&format!("/rg flags {id}"), Color::Aqua)
                    .run(&format!("/rg flags -w \"{world_name}\" {id}")),
            ),
        )
    }

    /// The warnings about flags that people often misunderstand.
    fn warn_about(&self, flag: &str) {
        const DOCS: &str = "https://worldguard.enginehub.org/en/latest/regions/flags/";
        let warning = |first: &str, second: &str, third: &str, anchor: &str| {
            let url = format!("{DOCS}{anchor}");
            let text = plain("")
                .add(of("WARNING:", Color::Red).bold())
                .add(error(first))
                .add(plain(second))
                .add(plain(third))
                .add(of("[this documentation page]", Color::Aqua).url(&url))
                .add(plain(" for more info."));
            self.actor.send(text);
            if self.actor.player.is_none() {
                self.actor.send(plain(&url));
            }
        };
        match flag {
            "build" | "block-break" | "block-place" => warning(
                " Setting this flag is not required for protection.",
                "\nSetting this flag will completely override default protection, and apply to members, non-members, pistons, sand physics, and everything else that can modify blocks.",
                "\nOnly set this flag if you are sure you know what you are doing. See ",
                "#protection-related",
            ),
            "passthrough" => warning(
                " This flag is unrelated to moving through regions.",
                "\nIt overrides build checks. If you're unsure what this means, see ",
                "",
                "#overrides",
            ),
            _ => {}
        }
    }

    fn flags(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = if let Some(id) = args.get(0) {
            Self::existing(&world, id, true)?
        } else if self.actor.player.is_some() {
            let command = format!("/rg flags -w \"{world_name}\" %id%");
            self.standing_in(&world, true, &command, "info")?
        } else {
            return Err("Please specify the region with /region flags -w world_name region_name.".into());
        };
        allow(self.actor.may_with("info", &world, &id))?;
        let page = args.value('p').map_or(Ok(1), number)?;
        self.send_flags(&world_name, &id, page)
    }

    fn send_flags(&self, world_name: &str, id: &str, page: i32) -> Done {
        let world = world(world_name);
        let printout = Printout::new(&self.actor, &self.server, world_name, &world, id);
        let page = usize::try_from(page).unwrap_or(0);
        let flags = printout.flag_helper(page);
        self.actor.send(flags.map_err(|e| format!("Failed to get region flags: {e}"))?);
        Ok(())
    }

    fn set_priority(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let priority = number(args.get(1).unwrap_or_default())?;
        let world = world(&world_name);
        let id = Self::existing(&world, args.get(0).unwrap_or_default(), false)?;
        allow(self.actor.may_with("setpriority", &world, &id))?;
        edit(&world_name, &id, |region| region.priority = priority)?;
        self.actor
            .print(&format!("Priority of '{id}' set to {priority} (higher numbers override)."));
        Ok(())
    }

    fn set_parent(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let child = Self::existing(&world, args.get(0).unwrap_or_default(), false)?;
        let parent = args.get(1).map(|id| Self::existing(&world, id, false)).transpose()?;
        let may = |id: &str| self.actor.may_with("setparent", &world, id);
        allow(may(&child) && parent.as_deref().is_none_or(may))?;
        if let Some(parent) = &parent
            && world.lineage(parent).any(|(id, _)| id == child)
        {
            let printout = Printout::new(&self.actor, &self.server, &world_name, &world, parent);
            self.actor.send(
                error(&format!("Uh oh! Setting '{parent}' to be the parent of '{child}' would cause circular inheritance."))
                    .add(subtle(&format!("\n(Current inheritance on '{parent}':\n")))
                    .add(printout.parents())
                    .add(subtle(")")),
            );
            return Ok(());
        }
        edit(&world_name, &child, |region| region.parent.clone_from(&parent))?;
        let text = plain("")
            .add(of(&format!("Inheritance set for region '{child}'."), Color::LightPurple));
        if parent.is_some() {
            let world = self::world(&world_name);
            let printout = Printout::new(&self.actor, &self.server, &world_name, &world, &child);
            text.push(subtle("\n(Current inheritance:\n"));
            text.push(printout.parents());
            text.push(subtle(")"));
        } else {
            text.push(of(" Region is now orphaned.", Color::Yellow));
        }
        self.actor.send(text);
        Ok(())
    }

    fn remove(&self, args: &Args) -> Done {
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = Self::existing(&world, args.get(0).unwrap_or_default(), true)?;
        allow(self.actor.may_with("remove", &world, &id))?;
        let (children_too, unset_parent) = (args.has('f'), args.has('u'));
        if children_too && unset_parent {
            return Err("You cannot use both -u (unset parent) and -f (remove children) together.".into());
        }
        if !children_too && !unset_parent && world.children(&id).next().is_some() {
            return Err(format!("Failed to remove region: The region '{id}' has child regions. Use -f to force removal of children or -u to unset the parent value of these children.").into());
        }
        let mut removed = vec![id];
        if children_too {
            let mut next = 0;
            while let Some(parent) = removed.get(next).cloned() {
                for child in world.children(&parent) {
                    if !removed.iter().any(|id| id == child) {
                        removed.push(child.to_owned());
                    }
                }
                next += 1;
            }
        }
        commit(|regions| {
            let world = regions.worlds.entry(world_name.clone()).or_default();
            world.regions.retain(|id, _| !removed.contains(id));
            for region in world.regions.values_mut() {
                region.parent.take_if(|parent| removed.contains(parent));
            }
        })?;
        self.actor.print(&format!("Successfully removed {}.", removed.join(", ")));
        Ok(())
    }

    fn load(&self, args: &Args) -> Done {
        let world_name = self.optional_world(args)?;
        allow(self.actor.may("load"))?;
        let loaded = crate::reload(world_name.as_deref());
        self.report(loaded, world_name, "Loaded region data for", "load region data", "load", "load the")
    }

    fn save(&self, args: &Args) -> Done {
        let world_name = self.optional_world(args)?;
        allow(self.actor.may("save"))?;
        let saved = commit(|_| {});
        self.report(saved, world_name, "Saving region data for", "save region data", "save", "saved the")
    }

    /// Without a world the console means all.
    fn optional_world(&self, args: &Args) -> Result<Option<String>, Failure> {
        if args.has('w') || self.actor.player.is_some() {
            self.world_name(args).map(Some)
        } else {
            Ok(None)
        }
    }

    fn report(
        &self,
        result: Result<(), String>,
        world: Option<String>,
        one: &str,
        failed_one: &str,
        failed_all: &str,
        all: &str,
    ) -> Done {
        match (result, world) {
            (Ok(()), Some(world)) => self.actor.print(&format!("{one} '{world}'")),
            (Ok(()), None) => {
                self.actor.print(&format!("Successfully {all} region data for all worlds."));
            }
            (Err(e), Some(world)) => {
                return Err(format!("Failed to {failed_one} for '{world}': {e}").into());
            }
            (Err(e), None) => {
                return Err(format!("Failed to {failed_all} regions for all worlds: {e}").into());
            }
        }
        Ok(())
    }

    async fn teleport(&self, args: &Args) -> Done {
        let Some(player) = &self.actor.player else { return Err(NOT_A_PLAYER.into()) };
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = Self::existing(&world, args.get(0).unwrap_or_default(), true)?;
        allow(self.actor.may_with("teleport", &world, &id))?;
        if args.has('s') {
            return Err("The region has no spawn point associated.".into());
        }
        if !args.has('c') {
            return Err("The region has no teleport point associated.".into());
        }
        allow(self.actor.may_with("teleportcenter", &world, &id))?;
        let Some((min, max)) = world.regions.get(&id).and_then(Region::area) else {
            return Err("The region has no center point.".into());
        };
        if player.get_gamemode() != GameMode::Spectator {
            return Err("Center teleport is only available in Spectator gamemode.".into());
        }
        let Some(target) = match_world(&self.server, &world_name) else {
            return Err(format!("Unable to teleport to region '{id}'.").into());
        };
        let center = |a: i32, b: i32| (f64::from(a) + f64::from(b)) / 2.0;
        let center = (center(min.x, max.x), center(min.y, max.y), center(min.z, max.z));
        player.teleport(center, Some(0.0), Some(0.0), target).await;
        self.actor.print(&format!("Teleported you to the region '{id}'."));
        Ok(())
    }

    fn toggle_bypass(&self, args: &Args) -> Done {
        if self.actor.player.is_none() {
            return Err(NOT_A_PLAYER.into());
        }
        allow(self.actor.may("toggle-bypass"))?;
        let mut state = state();
        let on = match args.get(0) {
            Some(word) if word.eq_ignore_ascii_case("on") => true,
            Some(word) if word.eq_ignore_ascii_case("off") => false,
            Some(_) => return Err("Allowed optional arguments are: on, off".into()),
            None => state.bypass_disabled.contains(&self.actor.id),
        };
        if on {
            state.bypass_disabled.remove(&self.actor.id);
        } else {
            state.bypass_disabled.insert(self.actor.id.clone());
        }
        drop(state);
        self.actor.print(if on {
            "You are now bypassing region protection (as long as you have permission)."
        } else {
            "You are no longer bypassing region protection."
        });
        Ok(())
    }

    /// Turns names and UUIDs into people. With `names_only` names are saved as they are, with
    /// `also_names` both.
    fn people(&self, words: &[String], names_only: bool, also_names: bool) -> Result<Domain, String> {
        let mut domain = Domain::default();
        let mut known = Vec::new();
        let mut unresolved = Vec::new();
        for word in words {
            if let Some(id) = uuid::parse(word.strip_prefix("uuid:").unwrap_or(word)) {
                domain.unique_ids.insert(uuid::to_string(id));
                continue;
            }
            if names_only || also_names {
                domain.players.insert(word.to_lowercase());
            }
            if names_only {
                continue;
            }
            if let Some((id, name)) = resolve(&self.server, word) {
                domain.unique_ids.insert(id.clone());
                known.push((id, name));
            } else {
                unresolved.push(word.to_lowercase());
            }
        }
        if !unresolved.is_empty() {
            return Err(format!("Unable to resolve the names {}", unresolved.join(", ")));
        }
        crate::remember(known);
        Ok(domain)
    }

    fn add_people(&self, args: &Args, owners: bool) -> Done {
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = Self::existing(&world, args.get(0).unwrap_or_default(), true)?;
        let node = if owners { "addowner" } else { "addmember" };
        allow(self.actor.may_with(node, &world, &id))?;
        let failed = if owners { "Failed to add new owners" } else { "Failed to add new members" };
        let added = self
            .people(args.from(1), args.has('n'), false)
            .map_err(|e| format!("{failed}: {e}"))?;
        if owners && self.actor.player.is_some() {
            let limit = state().config.regions.max_region_count_per_player.default;
            if added.contains(&self.actor.id, &self.actor.name)
                && !self.actor.may("unlimited")
                && self.owns_too_many(&world, limit)
            {
                return Err(format!("{failed}: You already own the maximum allowed amount of regions.").into());
            }
            let unclaimed = world.lineage(&id).all(|(_, region)| region.owners.is_empty());
            if unclaimed && !self.actor.may(&format!("addowner.unclaimed.{}", id.to_lowercase())) {
                return Err(format!("{failed}: You are not permitted to do that. Are you in the right mode?").into());
            }
        }
        edit(&world_name, &id, |region| {
            let domain = if owners { &mut region.owners } else { &mut region.members };
            domain.add_all(added);
        })?;
        let what = if owners { "new owners" } else { "new members" };
        self.actor.print(&format!("Region '{id}' updated with {what}."));
        Ok(())
    }

    fn remove_people(&self, args: &Args, owners: bool) -> Done {
        let world_name = self.world_name(args)?;
        let world = world(&world_name);
        let id = Self::existing(&world, args.get(0).unwrap_or_default(), true)?;
        let node = if owners { "removeowner" } else { "removemember" };
        allow(self.actor.may_with(node, &world, &id))?;
        let removed = if args.has('a') {
            None
        } else if args.len() < 2 {
            return Err("List some names to remove, or use -a to remove all.".into());
        } else {
            let names_only = args.has('n');
            let failed = if owners { "Failed to remove owners" } else { "Failed to remove members" };
            let people = self.people(args.from(1), names_only, !names_only);
            Some(people.map_err(|e| format!("{failed}: {e}"))?)
        };
        edit(&world_name, &id, |region| {
            let domain = if owners { &mut region.owners } else { &mut region.members };
            match &removed {
                Some(removed) => domain.remove_all(removed),
                None => *domain = Domain::default(),
            }
        })?;
        let what = if owners { "owners removed" } else { "members removed" };
        self.actor.print(&format!("Region '{id}' updated with {what}."));
        Ok(())
    }
}

const NOT_A_PLAYER: &str = "A player is expected.";
