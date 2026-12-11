//! Typed presentation stream. Native reads stay in the existing collector; this module only
//! validates and forwards presentation messages from the macOS UI bridge.
use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "macos", test))]
use std::io::{self, BufRead};
use std::sync::{Arc, Mutex, PoisonError};
use tauri::ipc::Channel;

#[cfg(any(target_os = "macos", test))]
const MAX_MESSAGE: usize = 256 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub phase: String,
    pub detail: Option<String>,
    pub revision: u64,
    pub observed_at: Option<f64>,
    pub game_seconds: Option<f64>,
    pub round: Option<u64>,
    pub group_state: Option<String>,
    pub total: Option<f64>,
    pub average_dps: Option<f64>,
    #[serde(default)]
    pub recent_dps: Option<f64>,
    pub total_healing: Option<f64>,
    pub average_hps: Option<f64>,
    pub recent_hps: Option<f64>,
    pub rows: Vec<Row>,
    pub board: Option<Board>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Board {
    level: String,
    width: u32,
    height: u32,
    units: Vec<Unit>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Unit {
    key: String,
    col: u32,
    row: u32,
    height: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub name: String,
    pub total: f64,
    pub average_dps: Option<f64>,
    pub recent_dps: Option<f64>,
    pub healing: Option<f64>,
    pub average_hps: Option<f64>,
    pub recent_hps: Option<f64>,
    pub physical: f64,
    pub arts: f64,
    pub true_damage: f64,
    pub elemental: f64,
    pub share: f64,
}

#[cfg(any(target_os = "macos", test))]
impl Snapshot {
    fn valid(&self) -> bool {
        let number = |v: f64| v.is_finite() && v >= 0.0;
        matches!(
            self.phase.as_str(),
            "starting"
                | "waitingGame"
                | "waitingBattle"
                | "waitingDamage"
                | "syncing"
                | "live"
                | "paused"
                | "stalled"
                | "delayed"
                | "ended"
                | "stopped"
                | "error"
        ) && self.group_state.as_deref().is_none_or(|state| {
            matches!(
                state,
                "active" | "lastObserved" | "ended" | "carriedForward"
            )
        }) && self.rows.len() <= 128
            && self.board.as_ref().is_none_or(|board| {
                !board.level.is_empty()
                    && board.level.len() <= 256
                    && (1..=256).contains(&board.width)
                    && (1..=256).contains(&board.height)
                    && board.units.len() <= 128
                    && board.units.iter().all(|unit| {
                        unit.key.starts_with("char_")
                            && unit.key.len() <= 110
                            && unit.col < board.width
                            && unit.row < board.height
                            && unit.height <= 1
                    })
            })
            && [
                self.observed_at,
                self.game_seconds,
                self.total,
                self.average_dps,
                self.recent_dps,
                self.total_healing,
                self.average_hps,
                self.recent_hps,
            ]
            .into_iter()
            .flatten()
            .all(number)
            && self.rows.iter().all(|row| {
                row.id.starts_with("char_")
                    && row.id.len() <= 256
                    && row.name.len() <= 1024
                    && [
                        row.total,
                        row.physical,
                        row.arts,
                        row.true_damage,
                        row.elemental,
                        row.share,
                    ]
                    .into_iter()
                    .all(number)
                    && [
                        row.average_dps,
                        row.recent_dps,
                        row.healing,
                        row.average_hps,
                        row.recent_hps,
                    ]
                    .into_iter()
                    .flatten()
                    .all(number)
                    && row.share <= 1.000001
            })
    }
}

/// Reads a complete bounded message; a trailing partial message is an error, never a zero frame.
#[cfg(any(target_os = "macos", test))]
pub enum Message {
    Snapshot(Box<Snapshot>),
    Layout(crate::settings::LayoutReport),
}

#[cfg(any(target_os = "macos", test))]
pub fn read<R: BufRead>(reader: &mut R) -> io::Result<Option<Message>> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Truncated live message",
                ))
            };
        }
        let newline = available.iter().position(|&byte| byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        if bytes.len() + count > MAX_MESSAGE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Live message exceeds bound",
            ));
        }
        bytes.extend_from_slice(&available[..count]);
        reader.consume(count);
        if newline.is_some() {
            break;
        }
    }
    if let Some(json) = bytes.strip_prefix(b"layout ") {
        let layout = serde_json::from_slice(json).map_err(io::Error::other)?;
        return Ok(Some(Message::Layout(layout)));
    }
    let value: Snapshot = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if !value.valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid live presentation",
        ));
    }
    Ok(Some(Message::Snapshot(Box::new(value))))
}

struct State {
    #[cfg(any(target_os = "macos", test))]
    generation: u64,
    snapshot: Snapshot,
    channel: Option<Channel<Snapshot>>,
}

#[derive(Clone)]
pub struct Feed(Arc<Mutex<State>>);

impl Default for Feed {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            #[cfg(any(target_os = "macos", test))]
            generation: 0,
            snapshot: Snapshot {
                phase: "stopped".into(),
                ..Snapshot::default()
            },
            channel: None,
        })))
    }
}

impl Feed {
    pub fn subscribe(&self, channel: Channel<Snapshot>) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = channel.send(state.snapshot.clone());
        state.channel = Some(channel);
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn begin(&self) -> u64 {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.generation += 1;
        state.snapshot.phase = "starting".into();
        state.snapshot.detail = None;
        state.snapshot.revision += 1;
        state.snapshot.recent_dps = None;
        state.snapshot.recent_hps = None;
        state.snapshot.board = None;
        for row in &mut state.snapshot.rows {
            row.recent_dps = None;
            row.recent_hps = None;
        }
        if let Some(channel) = &state.channel
            && channel.send(state.snapshot.clone()).is_err()
        {
            state.channel = None;
        }
        state.generation
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn publish(&self, generation: u64, mut snapshot: Snapshot) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if generation != state.generation {
            return;
        }
        // Revisions belong to the GUI session, so restarting the bridge cannot move them back.
        snapshot.revision = state.snapshot.revision + 1;
        state.snapshot = snapshot;
        if let Some(channel) = &state.channel
            && channel.send(state.snapshot.clone()).is_err()
        {
            state.channel = None;
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn stop(&self, generation: u64, failure: Option<String>) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if generation != state.generation {
            return;
        }
        state.generation += 1;
        state.snapshot.phase = if failure.is_some() {
            "error"
        } else {
            "stopped"
        }
        .into();
        state.snapshot.detail = failure;
        state.snapshot.revision += 1;
        state.snapshot.recent_dps = None;
        state.snapshot.recent_hps = None;
        state.snapshot.board = None;
        for row in &mut state.snapshot.rows {
            row.recent_dps = None;
            row.recent_hps = None;
        }
        if let Some(channel) = &state.channel
            && channel.send(state.snapshot.clone()).is_err()
        {
            state.channel = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn accepts_complete_messages_and_rejects_truncated_or_oversized_ones() {
        let value = Snapshot {
            phase: "live".into(),
            total: Some(250.0),
            game_seconds: Some(2.0),
            ..Snapshot::default()
        };
        let data = serde_json::to_vec(&value).unwrap();
        assert!(read(&mut BufReader::new(data.as_slice())).is_err());
        let mut complete = data;
        complete.push(b'\n');
        let Message::Snapshot(snapshot) = read(&mut BufReader::new(complete.as_slice()))
            .unwrap()
            .unwrap()
        else {
            panic!("expected a snapshot");
        };
        assert_eq!(snapshot.total, Some(250.0));
        let oversized = vec![b'x'; MAX_MESSAGE + 1];
        assert!(read(&mut BufReader::new(oversized.as_slice())).is_err());
        assert!(read(&mut BufReader::new(&b""[..])).unwrap().is_none());
    }

    #[test]
    fn layout_messages_are_separate_from_statistics_and_bounded() {
        let mut reader = BufReader::new(&b"layout {\"revision\":1,\"layout\":{\"meter\":{\"x\":0.2,\"scale\":1.5}}}\n{\"phase\":\"live\",\"revision\":1,\"rows\":[]}\n"[..]);
        let Some(Message::Layout(layout)) = read(&mut reader).unwrap() else {
            panic!("expected layout");
        };
        let mut order = crate::settings::LayoutOrder::default();
        order.start();
        assert_eq!(order.accept(layout)["meter"]["x"], 0.2);
        assert!(matches!(
            read(&mut reader).unwrap(),
            Some(Message::Snapshot(_))
        ));
        assert!(read(&mut BufReader::new(&b"layout []\n"[..])).is_err());
        assert!(read(&mut BufReader::new(&b"layout {}"[..])).is_err());
    }

    #[test]
    fn stale_bridge_cannot_overwrite_a_restarted_session() {
        let feed = Feed::default();
        let old = feed.begin();
        let new = feed.begin();
        feed.publish(
            new,
            Snapshot {
                phase: "live".into(),
                total: Some(30.0),
                ..Snapshot::default()
            },
        );
        feed.publish(
            old,
            Snapshot {
                phase: "live".into(),
                total: Some(999.0),
                ..Snapshot::default()
            },
        );
        feed.stop(old, Some("old exit".into()));
        assert_eq!(feed.0.lock().unwrap().snapshot.total, Some(30.0));
        assert_eq!(feed.0.lock().unwrap().snapshot.phase, "live");
        feed.stop(new, None);
        assert_eq!(feed.0.lock().unwrap().snapshot.phase, "stopped");
        assert_eq!(feed.0.lock().unwrap().snapshot.total, Some(30.0));
    }

    #[test]
    fn healing_is_validated_and_legacy_messages_keep_unknown_values() {
        let mut value = serde_json::json!({
            "phase": "live", "revision": 1, "recentDps": 120, "totalHealing": 300, "averageHps": 150,
            "recentHps": 200, "rows": [{
                "id": "char_medic", "name": "Medic", "total": 0, "physical": 0,
                "arts": 0, "trueDamage": 0, "elemental": 0, "share": 0,
                "healing": 300, "averageHps": 150, "recentHps": 200
            }]
        });
        let decoded: Snapshot = serde_json::from_value(value.clone()).unwrap();
        assert!(decoded.valid());
        assert_eq!(decoded.recent_dps, Some(120.0));
        assert_eq!(decoded.rows[0].healing, Some(300.0));
        value["rows"][0]["healing"] = (-1).into();
        let mut invalid = serde_json::to_vec(&value).unwrap();
        invalid.push(b'\n');
        assert!(read(&mut BufReader::new(invalid.as_slice())).is_err());
        for key in ["healing", "averageHps", "recentHps"] {
            value["rows"][0].as_object_mut().unwrap().remove(key);
        }
        for key in ["recentDps", "totalHealing", "averageHps", "recentHps"] {
            value.as_object_mut().unwrap().remove(key);
        }
        let legacy: Snapshot = serde_json::from_value(value).unwrap();
        assert!(legacy.valid());
        assert_eq!(legacy.recent_dps, None);
        assert_eq!(legacy.total_healing, None);
        assert_eq!(legacy.rows[0].healing, None);

        let feed = Feed::default();
        let generation = feed.begin();
        feed.publish(generation, decoded.clone());
        let restarted = feed.begin();
        {
            let state = feed.0.lock().unwrap();
            assert_eq!(state.snapshot.total_healing, Some(300.0));
            assert_eq!(state.snapshot.recent_dps, None);
            assert_eq!(state.snapshot.recent_hps, None);
            assert_eq!(state.snapshot.rows[0].recent_hps, None);
        }
        feed.publish(restarted, decoded);
        feed.stop(restarted, None);
        let state = feed.0.lock().unwrap();
        assert_eq!(state.snapshot.total_healing, Some(300.0));
        assert_eq!(state.snapshot.rows[0].healing, Some(300.0));
        assert_eq!(state.snapshot.recent_dps, None);
        assert_eq!(state.snapshot.recent_hps, None);
        assert_eq!(state.snapshot.rows[0].recent_hps, None);
    }

    #[test]
    fn rejects_unknown_group_state_and_advances_revision_on_begin() {
        let bad = Snapshot {
            phase: "live".into(),
            group_state: Some("unexpected".into()),
            ..Snapshot::default()
        };
        let mut raw = serde_json::to_vec(&bad).unwrap();
        raw.push(b'\n');
        assert!(read(&mut BufReader::new(raw.as_slice())).is_err());

        let feed = Feed::default();
        assert_eq!(feed.0.lock().unwrap().snapshot.revision, 0);
        let generation = feed.begin();
        assert_eq!(feed.0.lock().unwrap().snapshot.revision, 1);
        assert_eq!(feed.0.lock().unwrap().snapshot.phase, "starting");
        feed.stop(generation, Some("failed".into()));
        assert_eq!(feed.0.lock().unwrap().snapshot.revision, 2);
        let _restarted = feed.begin();
        let state = feed.0.lock().unwrap();
        assert_eq!(state.snapshot.revision, 3);
        assert_eq!(state.snapshot.phase, "starting");
        assert_eq!(state.snapshot.detail, None);
    }
}
