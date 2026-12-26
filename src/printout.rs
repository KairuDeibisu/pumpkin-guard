//! What `/region info` and the like show. WorldGuard's `RegionPrintoutBuilder` and
//! `FlagHelperBox`.

use pumpkin_plugin_api::{Server, uuid};

use crate::{
    actor::Actor,
    flags::{self, DEFAULT_DENY_MESSAGE, DENY_MESSAGE},
    region::{Domain, GLOBAL, World},
    state,
    text::{Color, Text, error, legacy, message_box, of, pages, plain, subtle},
};

pub struct Printout<'a> {
    actor: &'a Actor,
    server: &'a Server,
    world_name: &'a str,
    world: &'a World,
    id: &'a str,
}

/// States are shown in upper case.
pub fn flag_value(flag: &str, value: &str) -> String {
    if flag == DENY_MESSAGE { value.into() } else { value.to_uppercase() }
}

fn is_dangerous(region: &str, flag: &str) -> bool {
    flags::is_dangerous(flag) && !(region == GLOBAL && flag == "passthrough")
}

impl<'a> Printout<'a> {
    pub const fn new(
        actor: &'a Actor,
        server: &'a Server,
        world_name: &'a str,
        world: &'a World,
        id: &'a str,
    ) -> Self {
        Self { actor, server, world_name, world, id }
    }

    fn may(&self, node: &str) -> bool {
        self.actor.may_with(node, self.world, self.id)
    }

    /// `/rg <command> -w "<world>" <region>`
    fn command(&self, command: &str, id: &str) -> String {
        format!("/rg {command} -w \"{}\" {id}", self.world_name)
    }

    fn priority(&self, id: &str) -> Text {
        let priority = self.world.regions.get(id).map_or(0, |region| region.priority).to_string();
        if self.actor.may_with("setpriority", self.world, id) {
            of(&priority, Color::Gold)
                .hover(plain("Click to change"))
                .suggest(&format!("{} ", self.command("setpriority", id)))
        } else {
            of(&priority, Color::White)
        }
    }

    pub fn info(&self, with_names: bool) -> Text {
        // The global region is shown even if nothing about it was ever saved.
        let region = self.world.regions.get(self.id).cloned().unwrap_or_default();
        let out = plain("");
        out.push(of("Region: ", Color::Blue));
        out.push(of(self.id, Color::Yellow).run(&self.command("info", self.id)));
        out.push(subtle(" (type="));
        out.push(plain(region.type_name()));
        out.push(subtle(", priority="));
        out.push(self.priority(self.id));
        out.push(subtle(")"));
        out.line();
        out.push(of("Flags: ", Color::Blue));
        out.push(self.flags(true));
        out.line();
        if region.parent.is_some() {
            out.push(self.parents());
        }
        for (title, domain, add, remove) in [
            ("Owners: ", &region.owners, "addowner", "removeowner"),
            ("Members: ", &region.members, "addmember", "removemember"),
        ] {
            out.push(of(title, Color::Blue));
            self.domain(&out, domain, with_names, add, remove);
            out.line();
        }
        out.push(of("Bounds:", Color::Blue));
        let bounds = region.area().map_or_else(
            || " (0, 0, 0) -> (0, 0, 0)".into(),
            |(min, max)| format!(" {min} -> {max}"),
        );
        let mut bounds = of(&bounds, Color::Yellow);
        if self.may("select") {
            bounds = bounds.hover(plain("Click to select")).run(&format!("/rg select {}", self.id));
        }
        out.push(bounds);
        if region.area().is_some() && self.may("teleportcenter") {
            out.push(plain(" "));
            out.push(
                subtle("[Center Teleport]")
                    .hover(plain("Click to teleport to the center of the region"))
                    .run(&self.command("tp -c", self.id)),
            );
        }
        message_box("Region Info", out)
    }

    pub fn flags(&self, colors: bool) -> Text {
        let pick = |color| if colors { color } else { Color::White };
        let out = plain("");
        let region = self.world.regions.get(self.id);
        let mut any = false;
        for flag in flags::names() {
            let Some(value) = region.and_then(|region| region.flags.get(flag)) else { continue };
            if any {
                out.push(plain(", "));
            }
            any = true;
            let name = region.and_then(|region| region.group(flag)).map_or_else(
                || format!("{flag}: "),
                |group| format!("{flag} -g {}: ", group.name()),
            );
            let color = if is_dangerous(self.id, flag) { Color::DarkRed } else { Color::Gold };
            let mut text = of(&name, pick(color))
                .add(of(&flag_value(flag, value), pick(Color::Yellow)));
            if self.actor.may_set_flag(self.world, self.id, flag) {
                text = text
                    .hover(plain("Click to set flag"))
                    .suggest(&format!("{} {flag} ", self.command("flag", self.id)));
            }
            out.push(text);
        }
        if !any {
            out.push(of("(none)", pick(Color::Red)));
        }
        if self.may("flag.regions") {
            out.push(plain(" "));
            out.push(
                of("[Flags]", if colors { Color::Green } else { Color::Gray })
                    .hover(plain("Click to set a flag"))
                    .run(&self.command("flags", self.id)),
            );
        }
        out
    }

    /// The topmost parent first. Every region ends its line.
    pub fn parents(&self) -> Text {
        let out = plain("");
        let mut lineage: Vec<&str> = self.world.lineage(self.id).map(|(id, _)| id).collect();
        lineage.reverse();
        if lineage.len() < 2 {
            return out;
        }
        for (indent, id) in lineage.iter().enumerate() {
            if indent > 0 {
                out.push(of(&format!("{}\u{2937}", " ".repeat(indent)), Color::Green));
            }
            let mut name = of(id, Color::Green);
            if self.actor.may_with("info", self.world, id) {
                name = name.hover(plain("Click for info")).run(&self.command("info", id));
            }
            out.push(name);
            if *id == self.id {
                if self.may("setparent")
                    && self.actor.may_with("setparent", self.world, lineage[indent - 1])
                {
                    out.push(plain(" "));
                    out.push(
                        error("[X]")
                            .hover(plain("Click to unlink parent"))
                            .suggest(&self.command("setparent", id)),
                    );
                }
            } else {
                out.push(subtle(" (parent, priority="));
                out.push(self.priority(id));
                out.push(subtle(")"));
            }
            out.line();
        }
        out
    }

    fn domain(&self, out: &Text, domain: &Domain, with_names: bool, add: &str, remove: &str) {
        if domain.is_empty() {
            out.push(error("(none)"));
        }
        // Names first, then the UUIDs that have none.
        let mut named: Vec<(String, Option<&str>)> =
            domain.players.iter().map(|name| (name.clone(), None)).collect();
        let mut unnamed = Vec::new();
        for id in &domain.unique_ids {
            match if with_names { self.name_of(id) } else { None } {
                Some(name) => named.push((name, Some(id))),
                None => unnamed.push(id),
            }
        }
        named.sort();
        let people = named.iter().map(|(name, id)| {
            let click = "\nClick to copy";
            match id {
                Some(id) => of(name, Color::Yellow)
                    .hover(subtle("Last known name of uuid: ").add(of(id, Color::White)).add(plain(click)))
                    .copy(id),
                None => of(name, Color::Yellow)
                    .hover(subtle("Name only").add(plain(click)))
                    .copy(name),
            }
        });
        let unknown = (!unnamed.is_empty()).then(|| {
            let ids: Vec<&str> = unnamed.iter().map(|id| id.as_str()).collect();
            let plural = if ids.len() == 1 { "" } else { "s" };
            subtle(&format!("{} unknown uuid{plural}", ids.len()))
                .hover(
                    subtle("Unable to resolve the name for:\n")
                        .add(of(&ids.join("\n"), Color::White))
                        .add(plain("\nClick to copy")),
                )
                .copy(&ids.join(","))
        });
        for (i, person) in people.chain(unknown).enumerate() {
            if i > 0 {
                out.push(plain(", "));
            }
            out.push(person);
        }
        if self.may(add) {
            out.push(plain(" "));
            out.push(
                of("[Add]", Color::Green)
                    .hover(plain("Click to add a player or group"))
                    .suggest(&format!("{} ", self.command(add, self.id))),
            );
        }
        if !domain.is_empty() && self.may(remove) {
            out.push(plain(" "));
            out.push(
                error("[Rem]")
                    .hover(plain("Click to remove a player or group"))
                    .suggest(&format!("{} ", self.command(remove, self.id))),
            );
            out.push(plain(" "));
            out.push(
                error("[Clr]")
                    .hover(plain("Click to clear"))
                    .suggest(&self.command(remove, &format!("-a {}", self.id))),
            );
        }
    }

    fn name_of(&self, id: &str) -> Option<String> {
        let parsed = uuid::parse(id)?;
        if let Some(player) = self.server.get_player_by_uuid(parsed) {
            return Some(player.get_name());
        }
        if let Some(name) = state().names.get(id) {
            return Some(name.clone());
        }
        let entries = self.server.get_whitelist_manager().list_entries();
        entries.into_iter().find(|entry| uuid::to_string(entry.uuid) == id).map(|entry| entry.name)
    }

    /// All flags with their values to click.
    pub fn flag_helper(&self, page: usize) -> Result<Text, String> {
        let names: Vec<&str> = flags::names().collect();
        let command = format!("/rg flags -w \"{}\" -p %page% {}", self.world_name, self.id);
        let title = format!("Flags for {}", self.id);
        let player = self.actor.player.is_some();
        pages(&title, Some(&command), 18, page, names.len(), |number| {
            let flag = names[number];
            let line = plain("").add(of(flag, Color::Gold));
            let mut length = if player { width(flag) } else { flag.len() };
            let special = match flag {
                "build" => Some("This is a special flag which defaults to allow for members, and deny for non-members"),
                "passthrough" => Some("This is a special flag which overrides build checks. (Not movement related!)"),
                _ => None,
            };
            if let Some(special) = special {
                line.push(of("*", Color::Aqua).hover(plain(special)));
                length += if player { 3 } else { 1 };
            }
            line.push(plain(" "));
            let left = (if player { 180_usize } else { 60 }).saturating_sub(length + 4);
            line.push(of(&".".repeat(if player { left / 2 } else { left }), Color::DarkGray));
            self.helper_value(&line, flag, page);
            line
        })
    }

    fn helper_value(&self, line: &Text, flag: &str, page: usize) {
        let own = self.world.regions.get(self.id).and_then(|region| region.flags.get(flag));
        let inherited = own
            .is_none()
            .then(|| self.world.lineage(self.id).skip(1).find_map(|(_, r)| r.flags.get(flag)))
            .flatten();
        let current = own.or(inherited).map(String::as_str);
        let set = |value: &str| {
            format!(
                "/rg flag -w \"{}\" -h {page} {} {flag} {value}",
                self.world_name, self.id
            )
        };
        let hint = |is_default: bool| match (inherited.is_some(), is_default) {
            (true, true) => Some(plain("Inherited & ").add(plain("default").underlined()).add(plain(" value"))),
            (true, false) => Some(plain("Inherited value")),
            (false, true) => Some(plain("").add(plain("Default").underlined()).add(plain(" value"))),
            (false, false) => None,
        };
        let hover = |first: Option<Text>, hint: Option<Text>| match (first, hint) {
            (Some(first), Some(hint)) => Some(plain("").add(first).add(plain("\n")).add(hint)),
            (first, hint) => first.or(hint),
        };
        if flag == DENY_MESSAGE {
            let text = current.unwrap_or(DEFAULT_DENY_MESSAGE);
            let mut shown = without_codes(text).replace('\n', "\\n");
            if shown.chars().count() > 23 {
                shown = shown.chars().take(20).collect::<String>() + "...";
            }
            let color = match (own, inherited) {
                (Some(_), _) => Color::White,
                (_, Some(_)) => Color::Gray,
                _ => Color::DarkGray,
            };
            let may = self.actor.may_set_flag(self.world, self.id, flag);
            let click = if own.is_some() { "Click to change" } else { "Click to set" };
            let what = if current.is_some() { "Current value:\n" } else { "Default value:\n" };
            let mut value = of(&shown, color);
            let first = may.then(|| of(click, Color::Gold));
            if let Some(hover) = hover(first, hint(current.is_none())) {
                value = value.hover(hover.add(plain("\n")).add(plain(what)).add(legacy(text)));
            }
            line.push(if may { value.suggest(&set("")) } else { value });
            line.push(plain(" "));
            return;
        }
        let default = flags::default(flag).map(|allowed| if allowed { "allow" } else { "deny" });
        for (choice, label) in [("allow", "Allow"), ("deny", "Deny")] {
            let explicit = own.is_some_and(|value| value == choice);
            let may = self.actor.may_set_flag_to(
                self.world,
                self.id,
                flag,
                (!explicit).then_some(choice),
            );
            let color = if explicit {
                Color::White
            } else if inherited.is_some_and(|value| value == choice) {
                Color::Gray
            } else {
                Color::DarkGray
            };
            let mut value = of(label, color);
            if default == Some(choice) {
                value = value.underlined();
            }
            let dangerous = is_dangerous(self.id, flag);
            let first = may.then(|| {
                if explicit {
                    of("Click to unset", Color::Gold)
                } else if dangerous {
                    error("Setting this flag may have unintended consequences.").add(plain(
                        "\nPlease read the documentation and set this flag manually if you really intend to.\n(Hint: You do not need to set this to protect the region!)",
                    ))
                } else {
                    of("Click to set", Color::Gold)
                }
            });
            if let Some(hover) = hover(first, hint(default == Some(choice))) {
                value = value.hover(hover);
            }
            if may && (explicit || !flags::is_dangerous(flag)) {
                value = value.run(&set(if explicit { "" } else { choice }));
            }
            line.push(value);
            line.push(plain(" "));
        }
    }
}

fn without_codes(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            plain.push(c);
        }
    }
    plain
}

/// The width in pixels that Minecraft's font has.
fn width(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            'i' | ':' => 2,
            'l' => 3,
            '*' | 't' => 4,
            'f' | 'k' => 5,
            _ => 6,
        })
        .sum()
}
