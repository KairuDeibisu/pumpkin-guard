//! The flags of WorldGuard's `Flags.java` that this plugin can enforce, in the same order.

/// Name and default.
pub const STATE_FLAGS: [(&str, Option<bool>); 25] = [
    ("passthrough", None),
    ("build", ALLOW),
    ("block-break", None),
    ("block-place", None),
    ("use", None),
    ("interact", None),
    ("damage-animals", None),
    ("pvp", None),
    ("sleep", None),
    ("respawn-anchors", None),
    ("tnt", None),
    ("chest-access", None),
    ("vehicle-place", None),
    ("vehicle-destroy", None),
    ("lighter", None),
    ("ride", None),
    ("use-anvil", None),
    ("creeper-explosion", ALLOW),
    ("enderdragon-block-damage", ALLOW),
    ("ghast-fireball", ALLOW),
    ("other-explosion", ALLOW),
    ("wither-damage", ALLOW),
    ("enderman-grief", ALLOW),
    ("pistons", ALLOW),
    ("fire-spread", ALLOW),
];
const ALLOW: Option<bool> = Some(true);

/// The only flag with a text.
pub const DENY_MESSAGE: &str = "deny-message";
pub const DEFAULT_DENY_MESSAGE: &str = "§c§lHey!§r§7 Sorry, but you can't %what% here.";

pub fn names() -> impl Iterator<Item = &'static str> {
    STATE_FLAGS.iter().map(|(name, _)| *name).chain([DENY_MESSAGE])
}

pub fn default(flag: &str) -> Option<bool> {
    STATE_FLAGS.iter().find(|(name, _)| *name == flag).and_then(|(_, default)| *default)
}

pub fn fuzzy_match(name: &str) -> Option<&'static str> {
    let name = name.replace('-', "");
    names().find(|flag| flag.replace('-', "").eq_ignore_ascii_case(&name))
}

/// Flags that WorldGuard warns about.
pub fn is_dangerous(flag: &str) -> bool {
    ["build", "passthrough", "block-place", "block-break"].contains(&flag)
}

/// Turns what was typed into what is saved. `None` removes the flag.
pub fn parse(flag: &str, input: &str) -> Result<Option<String>, String> {
    if flag == DENY_MESSAGE {
        return Ok(Some(color_macros(&input.replace("\\n", "\n"))));
    }
    match input.to_ascii_lowercase().as_str() {
        value @ ("allow" | "deny") => Ok(Some(value.into())),
        "none" => Ok(None),
        _ => Err(format!("Expected none/allow/deny but got '{input}'")),
    }
}

fn color_macros(text: &str) -> String {
    const MACROS: [(&str, char); 24] = [
        ("`r", 'c'), ("`R", '4'), ("`y", 'e'), ("`Y", '6'), ("`g", 'a'), ("`G", '2'),
        ("`c", 'b'), ("`C", '3'), ("`b", '9'), ("`B", '1'), ("`p", 'd'), ("`P", '5'),
        ("`0", '0'), ("`1", '8'), ("`2", '7'), ("`w", 'f'), ("`k", 'k'), ("`l", 'l'),
        ("`m", 'm'), ("`n", 'n'), ("`o", 'o'), ("`x", 'r'), ("&F", 'f'), ("&R", 'r'),
    ];
    let mut text = text.to_owned();
    for (from, to) in MACROS {
        text = text.replace(from, &format!("§{to}"));
    }
    let mut colored = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let code = chars.peek().is_some_and(|c| "0123456789abcdefklmnor".contains(*c));
        colored.push(if c == '&' && code { '§' } else { c });
    }
    colored
}

/// Who a flag is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Members,
    Owners,
    NonMembers,
    NonOwners,
    All,
    None,
}

/// How someone or something is related to a region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Association {
    Owner,
    Member,
    NonMember,
}

impl Group {
    /// As it is saved and shown.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Members => "MEMBERS",
            Self::Owners => "OWNERS",
            Self::NonMembers => "NON_MEMBERS",
            Self::NonOwners => "NON_OWNERS",
            Self::All => "ALL",
            Self::None => "NONE",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        Ok(match input.to_ascii_lowercase().replace('_', "").as_str() {
            "members" | "member" => Self::Members,
            "owners" | "owner" => Self::Owners,
            "nonowners" | "nonowner" => Self::NonOwners,
            "nonmembers" | "nonmember" => Self::NonMembers,
            "everyone" | "anyone" | "all" => Self::All,
            "none" | "noone" | "deny" => Self::None,
            _ => {
                return Err(format!(
                    "Unknown value '{input}' in com.sk89q.worldguard.protection.flags.RegionGroup"
                ));
            }
        })
    }

    pub fn contains(self, association: Association) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::Owners => association == Association::Owner,
            Self::NonOwners => association != Association::Owner,
            Self::Members => association != Association::NonMember,
            Self::NonMembers => association == Association::NonMember,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_are_matched_and_parsed_like_worldguard() {
        assert_eq!(fuzzy_match("ChestAccess"), Some("chest-access"));
        assert_eq!(fuzzy_match("sell"), None);
        assert_eq!(parse("pvp", "DENY"), Ok(Some("deny".into())));
        assert_eq!(parse("pvp", "none"), Ok(None));
        assert_eq!(parse("pvp", "x"), Err("Expected none/allow/deny but got 'x'".into()));
        assert_eq!(parse(DENY_MESSAGE, "&cNo `gway & more"), Ok(Some("§cNo §away & more".into())));
        for group in ["MEMBERS", "OWNERS", "NON_MEMBERS", "NON_OWNERS", "ALL", "NONE"] {
            assert_eq!(Group::parse(group).unwrap().name(), group);
        }
    }
}
