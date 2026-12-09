//! Parsing of WoW `.toc` files (the metadata file every addon folder has).
//!
//! Only `## Key: Value` metadata lines are read. The file list below them is ignored.

/// One `## Key: Value` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    pub key: String,
    pub value: String,
    /// Load conditions written at the end of the line, for example
    /// `AllowLoadGameType classic` or `ExcludeLoadGameType camelot`.
    pub conditions: Vec<String>,
}

/// A field looked up from a .toc file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub value: String,
    /// True when every line with this key carries a load condition, so the value shown
    /// is the first conditional one. We do not know which game the folder is meant for,
    /// so we say so instead of guessing.
    pub conditional: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Toc {
    pub entries: Vec<TocEntry>,
}

impl Toc {
    /// Parse the text of a .toc file. Handles a UTF-8 BOM and CRLF or LF line endings.
    pub fn parse(text: &str) -> Toc {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut entries = Vec::new();

        for raw in text.lines() {
            let line = raw.trim();
            let Some(rest) = line.strip_prefix("##") else {
                continue;
            };
            let Some((key, value)) = rest.split_once(':') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let (value, conditions) = split_conditions(value.trim());
            entries.push(TocEntry {
                key: key.to_string(),
                value,
                conditions,
            });
        }

        Toc { entries }
    }

    /// Look up a key (case-insensitive, exact key only: `Title` does not match `Title-zhCN`).
    ///
    /// Picks the first line without a load condition. If every line for the key has a
    /// condition, the first one is returned and `conditional` is set. Empty values count
    /// as missing.
    pub fn get(&self, key: &str) -> Option<Field> {
        let mut first_conditional: Option<&TocEntry> = None;

        for entry in self.entries.iter().filter(|e| e.key.eq_ignore_ascii_case(key)) {
            if entry.value.is_empty() {
                continue;
            }
            if entry.conditions.is_empty() {
                return Some(Field {
                    value: entry.value.clone(),
                    conditional: false,
                });
            }
            if first_conditional.is_none() {
                first_conditional = Some(entry);
            }
        }

        first_conditional.map(|e| Field {
            value: e.value.clone(),
            conditional: true,
        })
    }
}

/// Split trailing `[AllowLoad...]` / `[ExcludeLoad...]` blocks off a value.
///
/// Only blocks starting with "Allow" or "Exclude" are treated as load conditions, so a
/// title like `My Addon [Classic]` keeps its brackets.
fn split_conditions(value: &str) -> (String, Vec<String>) {
    let mut rest = value.trim_end();
    let mut conditions = Vec::new();

    while rest.ends_with(']') {
        let Some(open) = rest.rfind('[') else { break };
        let inner = rest[open + 1..rest.len() - 1].trim();
        if inner.starts_with("Allow") || inner.starts_with("Exclude") {
            conditions.push(inner.to_string());
            rest = rest[..open].trim_end();
        } else {
            break;
        }
    }

    conditions.reverse();
    (rest.to_string(), conditions)
}

/// Remove WoW text formatting from a display string: colour codes (`|cffRRGGBB` ... `|r`),
/// inline textures (`|Tpath:size|t`), and turn `||` into a single `|`.
pub fn strip_formatting(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '|' && i + 1 < chars.len() {
            let next = chars[i + 1];

            // |cAARRGGBB
            if (next == 'c' || next == 'C') && i + 10 <= chars.len() {
                if chars[i + 2..i + 10].iter().all(|c| c.is_ascii_hexdigit()) {
                    i += 10;
                    continue;
                }
            }
            // |r
            if next == 'r' || next == 'R' {
                i += 2;
                continue;
            }
            // |T ... |t
            if next == 'T' {
                let mut j = i + 2;
                let mut closed = None;
                while j + 1 < chars.len() {
                    if chars[j] == '|' && chars[j + 1] == 't' {
                        closed = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                if let Some(end) = closed {
                    i = end;
                    continue;
                }
            }
            // ||
            if next == '|' {
                out.push('|');
                i += 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHATS_TRAINING: &str = include_str!("../tests/fixtures/WhatsTraining.toc");

    #[test]
    fn reads_the_real_whats_training_toc() {
        let toc = Toc::parse(WHATS_TRAINING);

        assert_eq!(toc.get("Title").unwrap().value, "What's Training?");
        assert_eq!(toc.get("Version").unwrap().value, "11.4.7");
        assert_eq!(toc.get("Author").unwrap().value, "Sveng");
        assert_eq!(toc.get("Interface").unwrap().value, "20506, 16001, 11509");
        assert_eq!(toc.get("X-Curse-Project-ID").unwrap().value, "324944");
        assert_eq!(toc.get("X-WoWI-ID").unwrap().value, "25031");
        assert!(!toc.get("Title").unwrap().conditional);
    }

    #[test]
    fn localized_keys_do_not_replace_the_plain_key() {
        let toc = Toc::parse(WHATS_TRAINING);
        // Title-zhCN exists in the file but must not be returned for "Title".
        assert!(toc.entries.iter().any(|e| e.key == "Title-zhCN"));
        assert_eq!(toc.get("Title").unwrap().value, "What's Training?");
    }

    #[test]
    fn conditional_lines_are_split_off_and_flagged() {
        let toc = Toc::parse(WHATS_TRAINING);
        let sv: Vec<_> = toc
            .entries
            .iter()
            .filter(|e| e.key == "SavedVariables")
            .collect();
        assert_eq!(sv.len(), 2);
        assert_eq!(
            sv[0].conditions,
            vec!["AllowLoadGameType classic", "ExcludeLoadGameType camelot"]
        );
        assert!(!sv[0].value.contains('['));

        // Every OptionalDeps line is conditional, so the lookup says so.
        let deps = toc.get("OptionalDeps").unwrap();
        assert!(deps.conditional);
        assert_eq!(deps.value, "ClassTrainerPlus, TomTom");
    }

    #[test]
    fn unconditional_line_wins_over_an_earlier_conditional_one() {
        let toc = Toc::parse(
            "## Version: 2.0 [AllowLoadGameType classic]\n## Version: 1.0\n",
        );
        let v = toc.get("version").unwrap();
        assert_eq!(v.value, "1.0");
        assert!(!v.conditional);
    }

    #[test]
    fn brackets_in_a_title_are_kept() {
        let toc = Toc::parse("## Title: My Addon [Classic]\n");
        assert_eq!(toc.get("Title").unwrap().value, "My Addon [Classic]");
    }

    #[test]
    fn handles_bom_and_crlf() {
        let toc = Toc::parse("\u{feff}## Title: A\r\n## Version: 1.2\r\n\r\nfile.lua\r\n");
        assert_eq!(toc.get("Title").unwrap().value, "A");
        assert_eq!(toc.get("Version").unwrap().value, "1.2");
    }

    #[test]
    fn missing_and_empty_values_are_none() {
        let toc = Toc::parse("## Title: A\n## Version:\n## Author:   \n");
        assert!(toc.get("Version").is_none());
        assert!(toc.get("Author").is_none());
        assert!(toc.get("Notes").is_none());
    }

    #[test]
    fn ignores_the_file_list_and_comments() {
        let toc = Toc::parse("# plain comment\n## Title: A\nlibs\\LibStub.lua\n#@no-lib-strip@\n");
        assert_eq!(toc.entries.len(), 1);
    }

    #[test]
    fn strips_wow_formatting() {
        assert_eq!(strip_formatting("|cff00ff00Bag|rPack"), "BagPack");
        assert_eq!(strip_formatting("|TInterface\\Icons\\x:16|t Name"), "Name");
        assert_eq!(strip_formatting("A||B"), "A|B");
        assert_eq!(strip_formatting("Plain"), "Plain");
        // A lone pipe or an unfinished code is left alone rather than eaten.
        assert_eq!(strip_formatting("A|cxyz"), "A|cxyz");
    }
}
