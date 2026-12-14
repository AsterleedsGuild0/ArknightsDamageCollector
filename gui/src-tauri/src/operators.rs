//! The operator name table the overlay shows: a copy of MAA's `battle_data.json`
//! (MaaAssistantArknights/MaaResource). The frontend downloads it; a download replaces the saved
//! copy in the app data directory only if it is such a table, and the overlay gets that copy
//! through `--operators`. Without one, the overlay reads the copy a release ships next to the
//! programs, under the same file name.
use crate::{error::Error, settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub const FILE_NAME: &str = "operators.json";
/// The largest table accepted, several times the size of MAA's file (about 0.7 MiB). The
/// overlay's `names.rs` has the same limits.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
/// The longest name shown, in characters. An entry with a longer one counts as unnamed.
const MAX_NAME: usize = 64;

#[derive(Deserialize)]
struct BattleData {
    /// Read entry by entry, as the overlay's `names.rs` reads them, so that every table saved here
    /// loads there.
    chars: HashMap<String, Value>,
}

/// The table the overlay uses.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub origin: Origin,
    /// Operators it names.
    pub count: usize,
    /// When its content last changed, in milliseconds since the Unix epoch.
    pub modified: u64,
    /// Where it is, for `--operators`.
    #[serde(skip)]
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// Saved by this GUI in its app data directory.
    Downloaded,
    /// Shipped next to the programs.
    Bundled,
}

#[derive(Debug, Serialize)]
pub struct Saved {
    /// Whether the download differed from the saved table.
    pub changed: bool,
    pub table: Table,
}

/// The table the overlay gets, and the ones passed over on the way to it.
#[derive(Debug, Serialize)]
pub struct Current {
    /// The first usable table, `None` if there is none and operators show their codenames.
    pub table: Option<Table>,
    /// Tables that exist but cannot be read or are not name tables.
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Serialize)]
pub struct Skipped {
    pub path: String,
    pub error: Error,
}

/// The table shipped next to this program, which is also next to the overlay.
pub fn bundled() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        crate::launcher::overlay_path()
            .ok()
            .and_then(|bridge| bridge.parent().map(|dir| dir.join(FILE_NAME)))
    }
    #[cfg(not(target_os = "macos"))]
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(FILE_NAME))
}

/// Operators in `bytes`: `chars` entries with a `char_` key and a name. A table naming none, one
/// over `MAX_BYTES`, or anything else (an error page, a truncated download), is refused.
pub fn count(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::OperatorsTooLarge);
    }
    let data: BattleData =
        serde_json::from_slice(bytes).map_err(|error| Error::InvalidOperators {
            detail: error.to_string(),
        })?;
    let count = data
        .chars
        .iter()
        .filter(|(key, entry)| {
            key.starts_with("char_")
                && entry
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| !name.is_empty() && name.chars().count() <= MAX_NAME)
        })
        .count();
    if count == 0 {
        return Err(Error::NoOperators);
    }
    Ok(count)
}

/// The table the overlay will use: `downloaded`, else `bundled`, whichever is first usable. One
/// that is damaged, such as a truncated file, is passed over and reported, never used: the names
/// are optional, so they must not keep the overlay from capturing.
pub fn current(downloaded: &Path, bundled: Option<&Path>) -> Current {
    let candidates = [
        (Some(downloaded), Origin::Downloaded),
        (bundled, Origin::Bundled),
    ];
    let mut skipped = Vec::new();
    for (path, origin) in candidates {
        let Some(path) = path else { continue };
        match table(path, origin) {
            Ok(Some(table)) => {
                return Current {
                    table: Some(table),
                    skipped,
                };
            }
            Ok(None) => {}
            Err(error) => skipped.push(Skipped {
                path: path.display().to_string(),
                error,
            }),
        }
    }
    Current {
        table: None,
        skipped,
    }
}

/// The table at `path`; `None` if there is no file.
fn table(path: &Path, origin: Origin) -> Result<Option<Table>, Error> {
    let bytes = match read(path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Err(Error::OperatorsTooLarge),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::read_operators(path, error)),
    };
    Ok(Some(Table {
        origin,
        count: count(&bytes)?,
        modified: modified(path).map_err(|error| Error::read_operators(path, error))?,
        path: path.to_owned(),
    }))
}

/// Saves `bytes` as the downloaded table if they are a table, writing only when they differ from
/// it, so its modification time is when the names last changed.
pub fn save(path: &Path, bytes: &[u8]) -> Result<Saved, Error> {
    let count = count(bytes)?;
    // `bytes` passed `count`, so a saved table over the limit differs without being read whole.
    let changed = match read(path) {
        Ok(saved) => saved.is_none_or(|saved| saved != bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => return Err(Error::read_operators(path, error)),
    };
    if changed {
        settings::write(path, bytes).map_err(|error| Error::write_operators(path, error))?;
    }
    Ok(Saved {
        changed,
        table: Table {
            origin: Origin::Downloaded,
            count,
            modified: modified(path).map_err(|error| Error::read_operators(path, error))?,
            path: path.to_owned(),
        },
    })
}

/// The file's content, `None` if it is over `MAX_BYTES`, without reading that much.
fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() <= MAX_BYTES).then_some(bytes))
}

fn modified(path: &Path) -> io::Result<u64> {
    let since = fs::metadata(path)?
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Ok(u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = r#"{"chars":{"char_002_amiya":{"name":"阿米娅","name_en":"Amiya"},"char_143_ghost":{"name":"幽灵鲨"},"token_1":{"name":"无人机"}},"ranges":{}}"#;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("adc-gui-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn counts_operators_and_refuses_anything_else() {
        assert_eq!(count(TABLE.as_bytes()).unwrap(), 2);
        assert!(matches!(
            count(b"<!DOCTYPE html><html>"),
            Err(Error::InvalidOperators { .. })
        ));
        assert!(matches!(
            count(&TABLE.as_bytes()[..40]),
            Err(Error::InvalidOperators { .. })
        ));
        assert!(matches!(
            count(br#"{"chars":{"token_1":{"name":"x"},"char_1":{"name":""}}}"#),
            Err(Error::NoOperators)
        ));
        // Entries of an unexpected shape are skipped, as the overlay skips them.
        let odd =
            r#"{"chars":{"char_1":{"name":"甲","name_en":7},"char_2":null,"char_3":{"name":5}}}"#;
        assert_eq!(count(odd.as_bytes()).unwrap(), 1);
        // As are names too long to show.
        let long = format!(
            r#"{{"chars":{{"char_1":{{"name":"{}"}}}}}}"#,
            "x".repeat(MAX_NAME + 1)
        );
        assert!(matches!(count(long.as_bytes()), Err(Error::NoOperators)));
    }

    #[test]
    fn refuses_an_oversized_table_as_a_download_and_as_a_file() {
        let padded = format!(
            r#"{{"chars":{{"char_1":{{"name":"甲"}}}}{}}}"#,
            " ".repeat(MAX_BYTES)
        );
        assert!(matches!(
            count(padded.as_bytes()),
            Err(Error::OperatorsTooLarge)
        ));
        let dir = scratch("oversized");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        fs::write(&path, padded).unwrap();
        let found = current(&path, None);
        assert!(found.table.is_none());
        assert!(matches!(found.skipped[0].error, Error::OperatorsTooLarge));
        // A download replaces it.
        assert!(save(&path, TABLE.as_bytes()).unwrap().changed);
        assert_eq!(fs::read(&path).unwrap(), TABLE.as_bytes());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saves_a_table_only_when_it_changed_and_keeps_it_on_a_bad_download() {
        let dir = scratch("operators");
        let path = dir.join("nested").join(FILE_NAME);
        let first = save(&path, TABLE.as_bytes()).unwrap();
        assert!(first.changed);
        assert_eq!(first.table.origin, Origin::Downloaded);
        assert_eq!(first.table.count, 2);
        assert!(!save(&path, TABLE.as_bytes()).unwrap().changed);

        assert!(save(&path, b"Service Unavailable").is_err());
        assert_eq!(fs::read(&path).unwrap(), TABLE.as_bytes());
        assert!(!path.with_extension("json.tmp").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prefers_the_downloaded_table_and_passes_over_damaged_ones() {
        let dir = scratch("current");
        let downloaded = dir.join("data").join(FILE_NAME);
        let bundled = dir.join(FILE_NAME);
        let origin = |current: &Current| current.table.as_ref().map(|table| table.origin);
        let found = current(&downloaded, Some(&bundled));
        assert_eq!(origin(&found), None);
        assert!(found.skipped.is_empty());

        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &bundled,
            r#"{"chars":{"char_002_amiya":{"name":"阿米娅"}}}"#,
        )
        .unwrap();
        let found = current(&downloaded, Some(&bundled));
        assert_eq!(origin(&found), Some(Origin::Bundled));
        assert_eq!(found.table.unwrap().path, bundled);

        save(&downloaded, TABLE.as_bytes()).unwrap();
        let found = current(&downloaded, Some(&bundled));
        assert_eq!(origin(&found), Some(Origin::Downloaded));
        assert_eq!(found.table.unwrap().count, 2);

        // A truncated copy is reported and passed over for the next usable table.
        fs::write(&downloaded, &TABLE.as_bytes()[..40]).unwrap();
        let found = current(&downloaded, Some(&bundled));
        assert_eq!(origin(&found), Some(Origin::Bundled));
        assert_eq!(found.skipped.len(), 1);
        assert_eq!(found.skipped[0].path, downloaded.display().to_string());
        assert!(matches!(
            found.skipped[0].error,
            Error::InvalidOperators { .. }
        ));
        // With both damaged there is no table, and the overlay shows codenames.
        fs::write(&bundled, "{}").unwrap();
        let found = current(&downloaded, Some(&bundled));
        assert_eq!(origin(&found), None);
        assert_eq!(found.skipped.len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}
