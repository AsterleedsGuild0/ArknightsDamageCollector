//! Operator names from a copy of MAA's `battle_data.json` (MaaAssistantArknights/MaaResource,
//! `resource/battle_data.json`), which the GUI keeps up to date. Only `chars` entries with a
//! `char_` key and a `name` are used: `name` (Simplified Chinese), `name_en` (English; MAA repeats
//! the Chinese name for operators not yet on the global server) and `profession`.
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// The name table's file name, both next to the programs and in the GUI's data directory.
pub const FILE_NAME: &str = "operators.json";

/// (Simplified Chinese, English) by operator key.
#[derive(Debug, Default)]
pub struct Names(HashMap<String, (String, String)>);

#[derive(Deserialize)]
struct BattleData {
    /// Read entry by entry, so an entry of an unexpected shape is skipped rather than failing the
    /// file. The GUI's check (`gui/src-tauri/src/operators.rs`) reads entries the same way, so
    /// every table it saves loads here.
    chars: HashMap<String, Value>,
}

/// A field of an entry, if it is a non-empty string.
fn text<'a>(entry: &'a Value, field: &str) -> Option<&'a str> {
    entry.get(field)?.as_str().filter(|text| !text.is_empty())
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
    pub fn parse(bytes: &[u8]) -> serde_json::Result<Self> {
        let data: BattleData = serde_json::from_slice(bytes)?;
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
    fn rejects_files_that_are_not_battle_data() {
        assert!(Names::parse(b"<!DOCTYPE html>").is_err());
        assert!(Names::parse(br#"{"operators":{}}"#).is_err());
    }
}
