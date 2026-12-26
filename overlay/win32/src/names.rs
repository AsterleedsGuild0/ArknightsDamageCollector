//! Operator names from a copy of MAA's `battle_data.json` (MaaAssistantArknights/MaaResource,
//! `resource/battle_data.json`), which the GUI keeps up to date. Only `chars` entries with a
//! `char_` key and a `name` are used: `name` (Simplified Chinese), `name_en` (English; MAA repeats
//! the Chinese name for operators not yet on the global server) and `profession`.
use crate::text;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    path::Path,
};

/// The name table's file name, both next to the programs and in the GUI's data directory.
pub const FILE_NAME: &str = "operators.json";
/// The largest table read, several times the size of MAA's file (about 0.7 MiB), and the longest
/// name shown, in characters. The GUI's check has the same limits.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NAME: usize = 64;

/// (Simplified Chinese, English) by operator key.
#[derive(Debug, Default)]
pub struct Names(HashMap<String, (String, String)>);

/// Why a file is not a usable name table.
#[derive(Debug)]
pub enum Invalid {
    /// Not JSON with a `chars` object.
    Json(serde_json::Error),
    /// No `char_` entry with a name: the GUI's check refuses such a table too.
    NoOperators,
}

#[derive(Deserialize)]
struct BattleData {
    /// Read entry by entry, so an entry of an unexpected shape is skipped rather than failing the
    /// file. The GUI's check (`gui/src-tauri/src/operators.rs`) reads entries the same way, so
    /// every table it saves loads here.
    chars: HashMap<String, Value>,
}

/// A field of an entry, if it is a non-empty string of at most `MAX_NAME` characters.
fn text<'a>(entry: &'a Value, field: &str) -> Option<&'a str> {
    entry
        .get(field)?
        .as_str()
        .filter(|text| !text.is_empty() && text.chars().count() <= MAX_NAME)
}

/// The file's content, `None` if it is over `MAX_BYTES`, without reading that much.
fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_BYTES).then_some(bytes))
}

/// A class's name (Simplified Chinese, English) by its `profession` code.
fn class(profession: &str) -> Option<(&'static str, &'static str)> {
    Some(match profession {
        "PIONEER" => ("先锋", "Vanguard"),
        "WARRIOR" => ("近卫", "Guard"),
        "TANK" => ("重装", "Defender"),
        "SNIPER" => ("狙击", "Sniper"),
        "CASTER" => ("术师", "Caster"),
        "MEDIC" => ("医疗", "Medic"),
        "SUPPORT" => ("辅助", "Supporter"),
        "SPECIAL" => ("特种", "Specialist"),
        _ => return None,
    })
}

impl Names {
    /// Operators that share a name across classes, such as Amiya's three forms, get their class
    /// appended (`阿米娅（近卫）`, `Amiya (Guard)`) so the panel tells them apart.
    pub fn parse(bytes: &[u8]) -> Result<Self, Invalid> {
        let data: BattleData = serde_json::from_slice(bytes).map_err(Invalid::Json)?;
        let operators: Vec<_> = data
            .chars
            .iter()
            .filter(|(key, _)| key.starts_with("char_"))
            .filter_map(|(key, entry)| {
                Some((
                    key.as_str(),
                    text(entry, "name")?,
                    text(entry, "name_en"),
                    text(entry, "profession"),
                ))
            })
            .collect();
        if operators.is_empty() {
            return Err(Invalid::NoOperators);
        }
        let mut classes: HashMap<&str, HashSet<Option<&str>>> = HashMap::new();
        for &(_, chinese, _, profession) in &operators {
            classes.entry(chinese).or_default().insert(profession);
        }
        let shared: HashSet<&str> = classes
            .into_iter()
            .filter(|(_, professions)| professions.len() > 1)
            .map(|(chinese, _)| chinese)
            .collect();
        Ok(Self(
            operators
                .into_iter()
                .map(|(key, chinese, english, profession)| {
                    let english = english.unwrap_or(chinese);
                    let names = match profession.and_then(class) {
                        Some((zh, en)) if shared.contains(chinese) => {
                            (format!("{chinese}（{zh}）"), format!("{english} ({en})"))
                        }
                        _ => (chinese.to_owned(), english.to_owned()),
                    };
                    (key.to_owned(), names)
                })
                .collect(),
        ))
    }

    /// (Simplified Chinese, English) for `key`.
    pub fn get(&self, key: &str) -> Option<(&str, &str)> {
        self.0
            .get(key)
            .map(|(chinese, english)| (chinese.as_str(), english.as_str()))
    }
}

/// The first usable table: `explicit` (`--operators`), else `bundled` (next to this program).
/// One that cannot be read or names no operator is passed over and `report`ed, so the names never
/// stop the overlay; only a missing bundled file is expected and goes unreported. Without a usable
/// table, operators show their codenames.
pub fn load(
    explicit: Option<&Path>,
    bundled: Option<&Path>,
    mut report: impl FnMut(String),
) -> Names {
    let bundled = bundled.filter(|bundled| Some(*bundled) != explicit);
    let candidates = explicit
        .map(|path| (path, true))
        .into_iter()
        .chain(bundled.map(|path| (path, false)));
    for (path, required) in candidates {
        let reason = match read(path) {
            Ok(Some(bytes)) => match Names::parse(&bytes) {
                Ok(names) => return names,
                Err(Invalid::Json(error)) => error.to_string(),
                Err(Invalid::NoOperators) => text::no_operators().to_owned(),
            },
            Ok(None) => text::operators_too_large().to_owned(),
            Err(error) if !required && error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => error.to_string(),
        };
        report(text::cannot_read(path, reason));
    }
    Names::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_operators_and_tells_forms_of_different_classes_apart() {
        let names = Names::parse(
            r#"{"chars":{
                "char_143_ghost":{"name":"幽灵鲨","name_en":"Specter","profession":"WARRIOR","rarity":5},
                "char_1043_leizi2":{"name":"司霆惊蛰","name_en":"司霆惊蛰","profession":"CASTER"},
                "char_002_amiya":{"name":"阿米娅","name_en":"Amiya","profession":"CASTER"},
                "char_1001_amiya2":{"name":"阿米娅","name_en":"Amiya","profession":"WARRIOR"},
                "char_508_aguard":{"name":"Sharp","name_en":"Sharp","profession":"WARRIOR"},
                "char_609_acguad":{"name":"Sharp","name_en":"Sharp","profession":"WARRIOR"},
                "char_9998_unnamed":{"name":"","name_en":"Nameless"},
                "token_10000_silent_healrb":{"name":"医疗无人机","name_en":"Medic Drone"}
            },"ranges":{}}"#
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(names.get("char_143_ghost"), Some(("幽灵鲨", "Specter")));
        // MAA repeats the Chinese name for operators not yet on the global server.
        assert_eq!(
            names.get("char_1043_leizi2"),
            Some(("司霆惊蛰", "司霆惊蛰"))
        );
        assert_eq!(
            names.get("char_002_amiya"),
            Some(("阿米娅（术师）", "Amiya (Caster)"))
        );
        assert_eq!(
            names.get("char_1001_amiya2"),
            Some(("阿米娅（近卫）", "Amiya (Guard)"))
        );
        // Same name and class: nothing tells them apart, so they keep the plain name.
        assert_eq!(names.get("char_609_acguad"), Some(("Sharp", "Sharp")));
        assert_eq!(names.get("char_9998_unnamed"), None);
        assert_eq!(names.get("token_10000_silent_healrb"), None);
    }

    #[test]
    fn skips_entries_of_an_unexpected_shape_instead_of_the_file() {
        let names = Names::parse(
            r#"{"chars":{
                "char_1_odd":{"name":"甲","name_en":7,"profession":null},
                "char_2_null":null,
                "char_3_list":{"name":["乙"]},
                "trap_1":{"name":{"zh":"丙"},"name_en":false}
            }}"#
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(names.get("char_1_odd"), Some(("甲", "甲")));
        assert_eq!(names.get("char_2_null"), None);
        assert_eq!(names.get("char_3_list"), None);
    }

    #[test]
    fn skips_names_too_long_to_show() {
        let long = "x".repeat(MAX_NAME + 1);
        let table = format!(
            r#"{{"chars":{{"char_1":{{"name":"{long}"}},"char_2":{{"name":"乙","name_en":"{long}"}}}}}}"#
        );
        let names = Names::parse(table.as_bytes()).unwrap();
        assert_eq!(names.get("char_1"), None);
        assert_eq!(names.get("char_2"), Some(("乙", "乙")));
    }

    #[test]
    fn rejects_files_that_are_not_battle_data_or_name_no_operator() {
        assert!(matches!(
            Names::parse(b"<!DOCTYPE html>"),
            Err(Invalid::Json(_))
        ));
        assert!(matches!(
            Names::parse(br#"{"operators":{}}"#),
            Err(Invalid::Json(_))
        ));
        assert!(matches!(
            Names::parse(br#"{"chars":{}}"#),
            Err(Invalid::NoOperators)
        ));
        assert!(matches!(
            Names::parse(br#"{"chars":{"token_1":{"name":"x"},"char_1":{"name":""}}}"#),
            Err(Invalid::NoOperators)
        ));
    }

    #[test]
    fn passes_over_unusable_tables_to_the_next_one() {
        let dir = std::env::temp_dir().join(format!("adc-overlay-{}-names", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let explicit = dir.join("empty.json");
        let bundled = dir.join(FILE_NAME);
        fs::write(&explicit, r#"{"chars":{}}"#).unwrap();
        fs::write(
            &bundled,
            r#"{"chars":{"char_143_ghost":{"name":"幽灵鲨","name_en":"Specter"}}}"#,
        )
        .unwrap();
        let mut reports = Vec::new();
        let names = load(Some(&explicit), Some(&bundled), |line| reports.push(line));
        assert_eq!(names.get("char_143_ghost"), Some(("幽灵鲨", "Specter")));
        assert_eq!(reports.len(), 1);
        assert!(reports[0].contains("empty.json"));

        // An oversized table is passed over as well, without being parsed.
        let padded = format!(
            r#"{{"chars":{{"char_143_ghost":{{"name":"甲"}}}}{}}}"#,
            " ".repeat(MAX_BYTES as usize)
        );
        fs::write(&explicit, padded).unwrap();
        let mut reports = Vec::new();
        let names = load(Some(&explicit), Some(&bundled), |line| reports.push(line));
        assert_eq!(names.get("char_143_ghost"), Some(("幽灵鲨", "Specter")));
        assert_eq!(reports.len(), 1);
        fs::write(&explicit, r#"{"chars":{}}"#).unwrap();

        // Without a usable table, codenames; a missing bundled file goes unreported.
        fs::remove_file(&bundled).unwrap();
        let mut reports = Vec::new();
        let names = load(Some(&explicit), Some(&bundled), |line| reports.push(line));
        assert_eq!(names.get("char_143_ghost"), None);
        assert_eq!(reports.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
