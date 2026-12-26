//! Regions, saved as JSON with the names of WorldGuard's `regions.yml`, and what their flags
//! mean at a place. The logic is that of WorldGuard's `FlagValueCalculator`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
};

use serde::{Deserialize, Serialize};

use crate::flags::{self, Association, Group};

pub const GLOBAL: &str = "__global__";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Pos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Pos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
    pub fn min(self, other: Self) -> Self {
        Self::new(self.x.min(other.x), self.y.min(other.y), self.z.min(other.z))
    }
    pub fn max(self, other: Self) -> Self {
        Self::new(self.x.max(other.x), self.y.max(other.y), self.z.max(other.z))
    }
    pub const fn plus(self, (x, y, z): (i32, i32, i32)) -> Self {
        Self::new(self.x + x, self.y + y, self.z + z)
    }
}

impl std::fmt::Display for Pos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({}, {}, {})", self.x, self.y, self.z)
    }
}

/// Owners or members: UUIDs, and names for those added with `-n`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Domain {
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub unique_ids: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub players: BTreeSet<String>,
}

impl Domain {
    pub fn len(&self) -> usize {
        self.unique_ids.len() + self.players.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn contains(&self, id: &str, name: &str) -> bool {
        self.unique_ids.contains(id)
            || !self.players.is_empty() && self.players.contains(&name.to_lowercase())
    }
    pub fn add_all(&mut self, other: Self) {
        self.unique_ids.extend(other.unique_ids);
        self.players.extend(other.players);
    }
    pub fn remove_all(&mut self, other: &Self) {
        self.unique_ids.retain(|id| !other.unique_ids.contains(id));
        self.players.retain(|name| !other.players.contains(name));
    }
}

/// Without `min` and `max` it has no area. That is the type "global".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Region {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<Pos>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<Pos>,
    #[serde(skip_serializing_if = "is_zero")]
    pub priority: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Also has `<flag>-group` for flags that aren't for everyone.
    pub flags: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Domain::is_empty")]
    pub owners: Domain,
    #[serde(skip_serializing_if = "Domain::is_empty")]
    pub members: Domain,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde wants it")]
const fn is_zero(n: &i32) -> bool {
    *n == 0
}

impl Region {
    pub fn cuboid(a: Pos, b: Pos) -> Self {
        Self { min: Some(a.min(b)), max: Some(a.max(b)), ..Self::default() }
    }
    pub const fn area(&self) -> Option<(Pos, Pos)> {
        match (self.min, self.max) {
            (Some(min), Some(max)) => Some((min, max)),
            _ => None,
        }
    }
    pub const fn type_name(&self) -> &'static str {
        if self.area().is_some() { "cuboid" } else { "global" }
    }
    pub fn volume(&self) -> i64 {
        self.area().map_or(0, |(min, max)| volume(min, max))
    }
    pub fn contains(&self, pos: Pos) -> bool {
        self.area().is_some_and(|(min, max)| min == min.min(pos) && max == max.max(pos))
    }
    pub fn intersects(&self, other: &Self) -> bool {
        let (Some((min, max)), Some((min2, max2))) = (self.area(), other.area()) else {
            return false;
        };
        let (from, to) = (min.max(min2), max.min(max2));
        from == from.min(to)
    }
    pub fn group(&self, flag: &str) -> Option<Group> {
        self.flags.get(&format!("{flag}-group")).and_then(|name| Group::parse(name).ok())
    }
}

pub fn volume(a: Pos, b: Pos) -> i64 {
    let side = |a: i32, b: i32| i64::from(a.abs_diff(b)) + 1;
    side(a.x, b.x) * side(a.y, b.y) * side(a.z, b.z)
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || "_,'-+/".contains(c))
}

/// Who or what does something.
#[derive(Clone, Debug)]
pub enum Subject {
    /// Flags for anything but non-members don't count.
    Nobody,
    Player { id: String, name: String },
    /// A block or an entity, with the regions that it is in.
    Area(Vec<String>),
    /// Something of which the origin isn't known.
    Unknown,
}

/// The regions of a world.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct World {
    pub regions: BTreeMap<String, Region>,
}

enum Membership {
    NoRegions,
    Fail,
    Success,
}

impl World {
    /// The id as it was made. Ids are the same in upper and lower case.
    pub fn find(&self, id: &str) -> Option<&str> {
        if let Some((id, _)) = self.regions.get_key_value(id) {
            return Some(id);
        }
        self.regions.keys().find(|key| key.eq_ignore_ascii_case(id)).map(String::as_str)
    }

    /// The region itself, its parent, and so on.
    pub fn lineage<'a>(&'a self, id: &'a str) -> impl Iterator<Item = (&'a str, &'a Region)> {
        // A damaged file could have a circle.
        std::iter::successors(self.regions.get_key_value(id), |(_, region)| {
            self.regions.get_key_value(region.parent.as_ref()?)
        })
        .take(self.regions.len())
        .map(|(id, region)| (id.as_str(), region))
    }

    pub fn is_owner(&self, region: &str, id: &str, name: &str) -> bool {
        self.lineage(region).any(|(_, region)| region.owners.contains(id, name))
    }

    /// Owners are members too.
    pub fn is_member(&self, region: &str, id: &str, name: &str) -> bool {
        self.lineage(region).any(|(_, region)| {
            region.owners.contains(id, name) || region.members.contains(id, name)
        })
    }

    /// Highest priority first, children before their parents, without the global region.
    pub fn applicable(&self, pos: Pos) -> Vec<&str> {
        self.sorted(|region| region.contains(pos))
    }

    pub fn intersecting(&self, area: &Region) -> Vec<&str> {
        self.sorted(|region| region.intersects(area))
    }

    fn sorted(&self, filter: impl Fn(&Region) -> bool) -> Vec<&str> {
        let mut found: Vec<(&str, i32, usize)> = self
            .regions
            .iter()
            .filter(|(id, region)| *id != GLOBAL && filter(region))
            .map(|(id, region)| (id.as_str(), region.priority, self.lineage(id).count()))
            .collect();
        found.sort_by_key(|(_, priority, depth)| std::cmp::Reverse((*priority, *depth)));
        found.into_iter().map(|(id, ..)| id).collect()
    }

    pub fn children<'a>(&'a self, parent: &'a str) -> impl Iterator<Item = &'a str> {
        self.regions
            .iter()
            .filter(move |(_, region)| region.parent.as_deref() == Some(parent))
            .map(|(id, _)| id.as_str())
    }

    /// Something at a place, which belongs to the regions there.
    pub fn area_subject(&self, pos: Pos) -> Subject {
        Subject::Area(self.applicable(pos).into_iter().map(str::to_owned).collect())
    }

    pub fn at(&self, pos: Pos) -> Query<'_> {
        let mut regions = self.applicable(pos);
        if let Some((global, _)) = self.regions.get_key_value(GLOBAL) {
            regions.push(global);
        }
        Query { world: self, regions }
    }
}

/// The regions at a place, for asking about flags.
pub struct Query<'a> {
    world: &'a World,
    regions: Vec<&'a str>,
}

impl<'a> Query<'a> {
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    fn association(&self, subject: &Subject, regions: &[&str]) -> Association {
        let any = |test: &dyn Fn(&str) -> bool| regions.iter().any(|region| test(region));
        match subject {
            Subject::Player { id, name } => {
                if any(&|region| self.world.is_owner(region, id, name)) {
                    Association::Owner
                } else if any(&|region| self.world.is_member(region, id, name)) {
                    Association::Member
                } else {
                    Association::NonMember
                }
            }
            Subject::Area(source) => {
                let inside = any(&|region| {
                    self.world.lineage(region).any(|(id, _)| {
                        id == GLOBAL && source.is_empty() || source.iter().any(|s| s == id)
                    })
                });
                if inside { Association::Owner } else { Association::NonMember }
            }
            Subject::Nobody | Subject::Unknown => Association::NonMember,
        }
    }

    /// The value of the region or the nearest parent that has one for this subject.
    fn effective_flag(&self, region: &'a str, flag: &str, subject: &Subject) -> Option<&'a str> {
        if region == GLOBAL {
            let global = self.world.regions.get(region)?;
            let value = global.flags.get(flag).map(String::as_str);
            if flag == "passthrough" {
                let has_people = !global.owners.is_empty() || !global.members.is_empty();
                let closed = value == Some("deny") || value != Some("allow") && has_people;
                return (!closed).then_some("allow");
            }
            if flag == "build" {
                return value.filter(|value| *value != "allow");
            }
        }
        let mut seen = Vec::new();
        for (id, region) in self.world.lineage(region) {
            seen.push(id);
            if let Some(value) = region.flags.get(flag) {
                let group = region.group(flag).unwrap_or(Group::All);
                if group == Group::All || group.contains(self.association(subject, &seen)) {
                    return Some(value);
                }
            }
        }
        None
    }

    fn passes_through(&self, region: &'a str, subject: &Subject) -> bool {
        self.effective_flag(region, "passthrough", subject) == Some("allow")
    }

    /// The global region is below every other.
    fn priority(&self, region: &str) -> i32 {
        if region == GLOBAL { i32::MIN } else { self.world.regions[region].priority }
    }

    fn membership(&self, subject: &Subject) -> Membership {
        let mut minimum = i32::MIN;
        let mut result = Membership::NoRegions;
        let mut ignored = BTreeSet::new();
        for region in &self.regions {
            let priority = self.priority(region);
            if priority < minimum {
                break;
            }
            if self.passes_through(region, subject) || ignored.contains(region) {
                continue;
            }
            minimum = priority;
            if self.association(subject, &[region]) == Association::NonMember {
                return Membership::Fail;
            }
            result = Membership::Success;
            ignored.extend(self.world.lineage(region).skip(1).map(|(id, _)| id));
        }
        result
    }

    /// The values of the regions with the highest priority that have one.
    fn values(&self, subject: &Subject, flag: &str) -> Vec<&'a str> {
        let build = flag == "build";
        let mut minimum = i32::MIN;
        let mut values = Vec::new();
        let mut ignored = BTreeSet::new();
        for region in &self.regions {
            let priority = self.priority(region);
            if priority < minimum {
                break;
            }
            if ignored.contains(region) {
                continue;
            }
            if let Some(value) = self.effective_flag(region, flag, subject) {
                minimum = priority;
                values.push(value);
            }
            ignored.extend(self.world.lineage(region).skip(1).map(|(id, _)| id));
            if priority != minimum && build && !self.passes_through(region, subject) {
                minimum = priority;
            }
        }
        values
    }

    /// `None` means not allowed, but it doesn't overrule another flag that allows it.
    pub fn state(&self, subject: &Subject, flag: &str) -> Option<bool> {
        let values = self.values(subject, flag);
        if values.is_empty() {
            if flag == "build" {
                match self.membership(subject) {
                    Membership::Fail => return None,
                    Membership::Success => return Some(true),
                    Membership::NoRegions => {}
                }
            }
            return flags::default(flag);
        }
        combine(values.into_iter().map(|value| match value {
            "allow" => Some(true),
            "deny" => Some(false),
            _ => None,
        }))
    }

    pub fn text(&self, subject: &Subject, flag: &str) -> Option<&'a str> {
        self.values(subject, flag).first().copied()
    }

    pub fn states(&self, subject: &Subject, flags: &[&str]) -> Option<bool> {
        combine(flags.iter().map(|flag| self.state(subject, flag)))
    }

    /// Whether everyone may, no matter who.
    pub fn test_state(&self, flag: &str) -> bool {
        self.state(&Subject::Nobody, flag) == Some(true)
    }

    /// Whether the subject may build here, or one of the flags allows it anyway, and none
    /// denies it.
    pub fn test_build(&self, subject: &Subject, flags: &[&str]) -> bool {
        let build = self.state(subject, "build");
        if flags.is_empty() {
            return build == Some(true);
        }
        let build = build.filter(|allowed| *allowed);
        combine([build, self.states(subject, flags)]) == Some(true)
    }
}

fn combine(states: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut result = None;
    for state in states {
        match state {
            Some(false) => return state,
            Some(true) => result = state,
            None => {}
        }
    }
    result
}

/// All worlds by the name of their dimension.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Regions {
    pub worlds: BTreeMap<String, World>,
}

impl Regions {
    /// A missing file means no regions yet. A damaged one is an error, so it is never overwritten.
    pub fn load(path: &str) -> io::Result<Self> {
        match fs::read(path) {
            Ok(raw) => Ok(serde_json::from_slice(&raw)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, path: &str) -> io::Result<()> {
        let temporary = format!("{path}.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        fs::rename(temporary, path)
    }

    /// Whether there is anything besides `creeper-explosion` of the global regions.
    pub fn protect_anything(&self) -> bool {
        self.worlds.values().flat_map(|world| &world.regions).any(|(id, region)| {
            let plain = Region { flags: BTreeMap::new(), ..region.clone() } == Region::default();
            id != GLOBAL || !plain || region.flags.keys().any(|flag| flag != "creeper-explosion")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(name: &str) -> Subject {
        Subject::Player { id: format!("id-{name}"), name: name.into() }
    }

    fn cube(from: i32, to: i32) -> Region {
        Region::cuboid(Pos::new(from, from, from), Pos::new(to, to, to))
    }

    fn world(regions: impl IntoIterator<Item = (&'static str, Region)>) -> World {
        World { regions: regions.into_iter().map(|(id, region)| (id.into(), region)).collect() }
    }

    fn flags<const N: usize>(mut region: Region, flags: [(&str, &str); N]) -> Region {
        region.flags = flags.map(|(flag, value)| (flag.into(), value.into())).into();
        region
    }

    fn owned(mut region: Region, owner: &str, member: &str) -> Region {
        region.owners.unique_ids.insert(format!("id-{owner}"));
        region.members.unique_ids.insert(format!("id-{member}"));
        region
    }

    const INSIDE: Pos = Pos::new(5, 5, 5);
    const OUTSIDE: Pos = Pos::new(50, 5, 5);

    #[test]
    fn only_members_and_owners_build_in_a_region() {
        let world = world([("home", owned(cube(0, 10), "Ann", "Ben"))]);
        for (name, allowed) in [("Ann", true), ("Ben", true), ("Eve", false)] {
            assert_eq!(world.at(INSIDE).test_build(&player(name), &["block-break"]), allowed);
            assert!(world.at(OUTSIDE).test_build(&player(name), &["block-break"]));
        }
        assert!(!world.at(INSIDE).test_build(&Subject::Unknown, &["tnt"]));
        // The corners belong to it, the next block doesn't.
        assert!(!world.at(Pos::new(10, 0, 10)).test_build(&player("Eve"), &[]));
        assert!(world.at(Pos::new(11, 0, 10)).test_build(&player("Eve"), &[]));
    }

    #[test]
    fn names_count_only_when_added_as_names() {
        let mut home = cube(0, 10);
        home.members.players.insert("eve".into());
        assert!(world([("home", home)]).at(INSIDE).test_build(&player("Eve"), &[]));
    }

    #[test]
    fn flags_allow_or_deny_one_thing() {
        let home = owned(cube(0, 10), "Ann", "Ben");
        let world = world([("home", flags(home, [("use", "allow"), ("pvp", "deny")]))]);
        let at = world.at(INSIDE);
        assert!(at.test_build(&player("Eve"), &["interact", "use"]));
        assert!(!at.test_build(&player("Eve"), &["interact"]));
        assert!(!at.test_build(&player("Ann"), &["pvp"]));
        // Default "allow" of fire-spread wins from not being a member, as in WorldGuard.
        assert!(at.test_build(&Subject::Unknown, &["block-place", "fire-spread"]));
    }

    #[test]
    fn groups_limit_who_a_flag_is_for() {
        let home = owned(cube(0, 10), "Ann", "Ben");
        let world = world([(
            "home",
            flags(home, [("chest-access", "deny"), ("chest-access-group", "NON_OWNERS")]),
        )]);
        let at = world.at(INSIDE);
        assert!(at.test_build(&player("Ann"), &["chest-access"]));
        assert!(!at.test_build(&player("Ben"), &["chest-access"]));
        assert!(!at.test_build(&player("Eve"), &["chest-access"]));
    }

    #[test]
    fn higher_priority_overrides() {
        let mut shop = owned(cube(4, 6), "Eve", "Eve");
        let home = owned(cube(0, 10), "Ann", "Ben");
        let regions = |shop: &Region| world([("home", home.clone()), ("shop", shop.clone())]);
        // Same priority: one has to be a member of both.
        assert!(!regions(&shop).at(INSIDE).test_build(&player("Eve"), &[]));
        assert!(!regions(&shop).at(INSIDE).test_build(&player("Ann"), &[]));
        shop.priority = 1;
        assert!(regions(&shop).at(INSIDE).test_build(&player("Eve"), &[]));
        assert!(!regions(&shop).at(INSIDE).test_build(&player("Ann"), &[]));
        // With passthrough the region doesn't protect, so the one below counts.
        shop.flags.insert("passthrough".into(), "allow".into());
        assert!(!regions(&shop).at(INSIDE).test_build(&player("Eve"), &[]));
        assert!(regions(&shop).at(INSIDE).test_build(&player("Ann"), &[]));
    }

    #[test]
    fn children_inherit_people_and_flags() {
        let mut child = owned(cube(4, 6), "Eve", "Eve");
        child.parent = Some("town".into());
        let town = owned(cube(0, 10), "Ann", "Ben");
        let world = world([("town", flags(town, [("pvp", "deny")])), ("house", child)]);
        assert_eq!(world.applicable(INSIDE), ["house", "town"]);
        assert!(world.at(INSIDE).test_build(&player("Ann"), &[]));
        assert!(world.at(INSIDE).test_build(&player("Eve"), &[]));
        assert!(!world.at(Pos::new(1, 1, 1)).test_build(&player("Eve"), &[]));
        assert!(!world.at(INSIDE).test_build(&player("Eve"), &["pvp"]));
    }

    #[test]
    fn blocks_act_only_in_their_own_regions() {
        let world = world([("home", cube(0, 10))]);
        let (inside, outside) = (world.area_subject(INSIDE), world.area_subject(OUTSIDE));
        assert!(world.at(INSIDE).test_build(&inside, &["block-place"]));
        assert!(!world.at(INSIDE).test_build(&outside, &["block-place"]));
        assert!(world.at(OUTSIDE).test_build(&inside, &["block-place"]));
    }

    #[test]
    fn the_global_region_protects_only_when_told_to() {
        let global = |region| world([(GLOBAL, region)]);
        let eve = player("Eve");
        assert!(global(Region::default()).at(OUTSIDE).test_build(&eve, &[]));
        let closed = global(flags(Region::default(), [("passthrough", "deny")]));
        assert!(!closed.at(OUTSIDE).test_build(&eve, &[]));
        assert!(closed.at(OUTSIDE).test_build(&closed.area_subject(OUTSIDE), &[]));
        let people = global(owned(Region::default(), "Ann", "Ben"));
        assert!(!people.at(OUTSIDE).test_build(&eve, &[]));
        assert!(people.at(OUTSIDE).test_build(&player("Ben"), &[]));
        let pvp = global(flags(Region::default(), [("pvp", "deny")]));
        assert!(!pvp.at(OUTSIDE).test_build(&eve, &["pvp"]));
        assert!(pvp.at(OUTSIDE).test_build(&eve, &["block-break"]));
        // A region overrides it.
        let mut both = pvp;
        both.regions.insert("arena".into(), flags(cube(0, 10), [("pvp", "allow")]));
        assert!(both.at(INSIDE).test_build(&eve, &["pvp"]));
    }

    #[test]
    fn explosion_flags_are_allowed_by_default() {
        let creepers = flags(cube(0, 10), [("creeper-explosion", "deny")]);
        let world = world([("home", creepers)]);
        assert!(!world.at(INSIDE).test_state("creeper-explosion"));
        assert!(world.at(OUTSIDE).test_state("creeper-explosion"));
        assert!(world.at(INSIDE).test_state("wither-damage"));
    }

    #[test]
    fn the_file_of_the_first_version_still_loads() {
        let old = r#"{"minecraft:overworld":{"__global__":{"flags":{"creeper-explosion":"deny"}}}}"#;
        let mut regions: Regions = serde_json::from_str(old).unwrap();
        assert!(!regions.protect_anything());
        assert!(!regions.worlds["minecraft:overworld"].at(OUTSIDE).test_state("creeper-explosion"));
        assert_eq!(serde_json::to_string(&regions).unwrap(), old);
        let world = regions.worlds.get_mut("minecraft:overworld").unwrap();
        world.regions.insert("home".into(), owned(cube(0, 10), "Ann", "Ben"));
        assert!(regions.protect_anything());
        let json = serde_json::to_string(&regions).unwrap();
        assert_eq!(serde_json::from_str::<Regions>(&json).unwrap(), regions);
    }

    #[test]
    fn areas_ids_and_circles() {
        assert_eq!(cube(0, 9).volume(), 1000);
        assert!(cube(0, 9).intersects(&cube(9, 12)));
        assert!(!cube(0, 9).intersects(&cube(10, 12)));
        assert!(is_valid_id("Kyle's-shop_1") && !is_valid_id("a b") && !is_valid_id(""));
        let mut circle = world([("a", cube(0, 1)), ("b", cube(0, 1))]);
        circle.regions.get_mut("a").unwrap().parent = Some("b".into());
        circle.regions.get_mut("b").unwrap().parent = Some("a".into());
        assert_eq!(circle.lineage("a").count(), 2);
        assert_eq!(circle.find("A"), Some("a"));
    }
}
