//! Splits a command like WorldEdit's old `CommandContext`: quotes, flags anywhere, `--` ends them.

use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
pub struct Args {
    words: Vec<String>,
    /// Where each of them starts in the input.
    starts: Vec<usize>,
    input: Vec<String>,
    flags: HashSet<char>,
    values: HashMap<char, String>,
}

impl Args {
    /// `flags` are letters, with a `:` behind those that take a value.
    pub fn parse(input: &str, flags: &str) -> Result<Self, String> {
        let input: Vec<String> = input.split(' ').map(str::to_owned).collect();
        let takes_value = |c: char| flags.contains(&format!("{c}:"));
        let mut found: Vec<(usize, String)> = Vec::new();
        let mut i = 0;
        while i < input.len() {
            let start = i;
            let word = &input[i];
            i += 1;
            let Some(first) = word.chars().next() else { continue };
            let mut text = word.clone();
            if first == '"' || first == '\'' {
                let end = (start..input.len())
                    .find(|&end| input[end].len() > 1 && input[end].ends_with(first));
                if let Some(end) = end {
                    let quoted = input[start..=end].join(" ");
                    text = quoted[1..quoted.len() - 1].to_owned();
                    i = end + 1;
                    if text.is_empty() {
                        continue;
                    }
                }
            }
            found.push((start, text));
        }
        let mut args = Self::default();
        let mut words = found.into_iter();
        while let Some((start, word)) = words.next() {
            let letters = word.strip_prefix('-').filter(|letters| {
                !letters.is_empty() && letters.chars().all(|c| c.is_ascii_alphabetic() || c == '?')
            });
            if word == "--" {
                for (start, word) in words.by_ref() {
                    args.starts.push(start);
                    args.words.push(word);
                }
                break;
            }
            let Some(letters) = letters else {
                args.starts.push(start);
                args.words.push(word);
                continue;
            };
            for flag in letters.chars() {
                if !takes_value(flag) {
                    args.flags.insert(flag);
                    continue;
                }
                if args.values.contains_key(&flag) {
                    return Err(format!("Value flag '{flag}' already given"));
                }
                let Some((_, value)) = words.next() else {
                    return Err(format!("No value specified for the '-{flag}' flag."));
                };
                args.values.insert(flag, value);
            }
        }
        args.input = input;
        Ok(args)
    }

    pub fn unknown_flag(&self, flags: &str) -> Option<char> {
        self.flags.iter().copied().find(|flag| !flags.contains(*flag))
    }
    pub fn len(&self) -> usize {
        self.words.len()
    }
    pub fn get(&self, index: usize) -> Option<&str> {
        self.words.get(index).map(String::as_str)
    }
    pub fn from(&self, index: usize) -> &[String] {
        self.words.get(index..).unwrap_or_default()
    }
    /// Everything from there on as it was typed.
    pub fn joined(&self, index: usize) -> Option<String> {
        self.starts.get(index).map(|start| self.input[*start..].join(" "))
    }
    pub fn has(&self, flag: char) -> bool {
        self.flags.contains(&flag) || self.values.contains_key(&flag)
    }
    pub fn value(&self, flag: char) -> Option<&str> {
        self.values.get(&flag).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_quotes_and_the_rest() {
        let args = Args::parse(r#"-w "minecraft:the end" shop  -g owners pvp deny"#, "g:w:eh:").unwrap();
        assert_eq!(args.value('w'), Some("minecraft:the end"));
        assert_eq!((args.get(0), args.get(1), args.get(2)), (Some("shop"), Some("pvp"), Some("deny")));
        assert_eq!(args.value('g'), Some("owners"));
        let args = Args::parse("shop deny-message &cGo away, it's  mine", "g:w:eh:").unwrap();
        assert_eq!(args.joined(2).as_deref(), Some("&cGo away, it's  mine"));
        let args = Args::parse("shop -5", "w:").unwrap();
        assert_eq!((args.get(1), args.unknown_flag("w:")), (Some("-5"), None));
        assert_eq!(Args::parse("x -z", "w:").unwrap().unknown_flag("w:"), Some('z'));
        assert!(Args::parse("x -w", "w:").unwrap_err().contains("No value"));
        assert_eq!(Args::parse("a -- -f", "f").unwrap().from(0), ["a", "-f"]);
        assert_eq!(Args::parse("", "f").unwrap().len(), 0);
    }
}
