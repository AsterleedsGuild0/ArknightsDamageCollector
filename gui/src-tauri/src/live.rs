//! Typed presentation stream. Native reads stay in the platform collector; this module only
//! validates and forwards presentation messages from the overlay or macOS UI bridge.
use crate::settings::OverlayConfig;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::process::{Child, ChildStdin};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tauri::ipc::Channel;

const MAX_MESSAGE: usize = 256 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    // Assigned by the GUI. A producer's first round may repeat a prior round ID.
    #[serde(skip_deserializing)]
    session_id: u64,
    // The process reporting status may differ from the owner of the retained totals.
    #[serde(skip_deserializing)]
    overlay_id: u64,
    // Only the launcher replays a cached board on start, stop or exit.
    #[serde(skip_deserializing)]
    launcher_transition: bool,
    #[serde(default)]
    pub archive_only: bool,
    pub phase: String,
    pub detail: Option<String>,
    pub diagnostic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collector_kind: Option<String>,
    pub revision: u64,
    pub observed_at: Option<f64>,
    pub game_seconds: Option<f64>,
    pub round: Option<u64>,
    pub group_state: Option<String>,
    // Legacy and macOS feeds cannot establish the ownership of the observed counters.
    pub estimated: Option<bool>,
    pub rate_segment: Option<u64>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    card_uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    player_index: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_uid: Option<u32>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub healing_share: Option<f64>,
}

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
                | "battlePaused"
                | "spectating"
                | "uncertain"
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
        }) && self.diagnostic.as_ref().is_none_or(|key| {
            !key.is_empty() && key.len() <= 64 && key.bytes().all(|b| b.is_ascii_alphabetic())
        }) && self.collector_kind.as_deref().is_none_or(|kind| {
            matches!(kind, "nativeHook" | "wineHook" | "hook" | "readonly" | "custom")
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
                            && unit.card_uid.is_none_or(|uid| uid > 0)
                            && unit.player_index.is_none_or(|seat| seat > 0)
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
                    && row.card_uid.is_none_or(|uid| uid > 0)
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
                        row.healing_share,
                    ]
                    .into_iter()
                    .flatten()
                    .all(number)
                    && row.share <= 1.000001
                    && row.healing_share.is_none_or(|v| v <= 1.000001)
            })
    }
}

/// Reads a complete bounded message; a trailing partial message is an error, never a zero frame.
pub enum Message {
    Snapshot(Box<Snapshot>),
    Layout(crate::settings::LayoutReport),
    Control(u8),
}

#[derive(Debug)]
struct StreamError {
    key: &'static str,
    detail: Option<String>,
}

impl StreamError {
    fn protocol(key: &'static str) -> Self {
        Self { key, detail: None }
    }
}

fn read<R: BufRead>(reader: &mut R) -> Result<Option<Message>, StreamError> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf().map_err(|error| StreamError {
            key: "streamRead",
            detail: Some(error.to_string()),
        })?;
        if available.is_empty() {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(StreamError::protocol("streamTruncated"))
            };
        }
        let newline = available.iter().position(|&byte| byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        if bytes.len() + count > MAX_MESSAGE {
            return Err(StreamError::protocol("streamOversized"));
        }
        bytes.extend_from_slice(&available[..count]);
        reader.consume(count);
        if newline.is_some() {
            break;
        }
    }
    if let Some(json) = bytes.strip_prefix(b"layout ") {
        let layout =
            serde_json::from_slice(json).map_err(|_| StreamError::protocol("streamInvalid"))?;
        return Ok(Some(Message::Layout(layout)));
    }
    if let Some(rest) = bytes.strip_prefix(b"control ") {
        let byte = std::str::from_utf8(rest)
            .ok()
            .and_then(|s| s.trim().parse::<u8>().ok())
            .ok_or_else(|| StreamError::protocol("streamInvalid"))?;
        return Ok(Some(Message::Control(byte)));
    }
    let payload = bytes.strip_prefix(b"live ").unwrap_or(&bytes);
    let value: Snapshot =
        serde_json::from_slice(payload).map_err(|_| StreamError::protocol("streamInvalid"))?;
    if !value.valid() {
        return Err(StreamError::protocol("streamInvalid"));
    }
    Ok(Some(Message::Snapshot(Box::new(value))))
}

struct InputPipe {
    writer: Mutex<Option<BufWriter<ChildStdin>>>,
    ready: (Mutex<bool>, Condvar),
}

impl InputPipe {
    fn send_line(&self, line: &str) -> io::Result<()> {
        let mut guard = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(writer) = guard.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "overlay input pipe closed",
            ));
        };
        writeln!(writer, "{line}")?;
        writer.flush()
    }

    fn mark_ready(&self) {
        let (lock, cvar) = &self.ready;
        let mut ready = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if !*ready {
            *ready = true;
            cvar.notify_all();
        }
    }

    fn close(&self) {
        let _ = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.mark_ready();
    }
}

/// Cloneable sender sharing the overlay's stdin pipe with a Linux native collector bridge.
/// Waits until the GUI has written the first `update` (`--initial-update`) before forwarding
/// `feed-*` lines so line 1 is guaranteed to be the initial config update.
#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Clone)]
pub struct InputBridge(Arc<InputPipe>);

#[cfg(all(unix, not(target_os = "macos")))]
impl InputBridge {
    pub fn wait_ready(&self) {
        let (lock, cvar) = &self.0.ready;
        let mut ready = lock.lock().unwrap_or_else(PoisonError::into_inner);
        while !*ready {
            ready = cvar.wait(ready).unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub fn send_line(&self, line: &str) -> io::Result<()> {
        self.0.send_line(line)
    }
}

/// Shared by the native overlay and the macOS bridge. The lifecycle lock
/// owns the command pipe separately so a blocked write never holds the status lock.
pub struct Input(Arc<InputPipe>);

impl Drop for Input {
    fn drop(&mut self) {
        // Close the underlying ChildStdin immediately on drop even if a background bridge thread
        // still holds an `InputBridge`, preserving EOF-driven overlay shutdown semantics.
        self.0.close();
    }
}

impl Input {
    pub fn take(child: &mut Child) -> Self {
        Self(Arc::new(InputPipe {
            writer: Mutex::new(Some(BufWriter::new(
                child.stdin.take().expect("stdin is piped"),
            ))),
            ready: (Mutex::new(false), Condvar::new()),
        }))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn bridge(&self) -> InputBridge {
        InputBridge(Arc::clone(&self.0))
    }

    pub fn send(&mut self, command: &str) -> io::Result<()> {
        self.0.send_line(command)
    }

    pub fn language(&mut self, code: &str) -> io::Result<()> {
        self.send(&format!("lang {code}"))
    }

    pub fn update(&mut self, revision: u64, config: &OverlayConfig) -> io::Result<()> {
        #[derive(serde::Serialize)]
        struct Update<'a> {
            revision: u64,
            config: &'a OverlayConfig,
        }
        let mut guard = self
            .0
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(writer) = guard.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "overlay input pipe closed",
            ));
        };
        writer.write_all(b"update ")?;
        serde_json::to_writer(&mut *writer, &Update { revision, config })?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        drop(guard);
        self.0.mark_ready();
        Ok(())
    }

    pub fn edit(&mut self, on: bool) -> io::Result<()> {
        self.send(if on { "edit on" } else { "edit off" })
    }
}

/// One pair of pipe readers per child. Status polling never waits for pipe I/O or a
/// worker thread, including when a descendant keeps a descriptor open.
pub struct Readers {
    output: JoinHandle<()>,
    diagnostics: Option<JoinHandle<bool>>,
    last_line: Arc<Mutex<Option<String>>>,
    read_progress: Arc<AtomicUsize>,
    exited_at: Option<(Instant, usize)>,
}

struct OutputPipe {
    pipe: std::process::ChildStdout,
    progress: Arc<AtomicUsize>,
}

impl Read for OutputPipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // Odd only during a raw pipe read, never while processing buffered
        // messages or saving a layout. A new read changes the ticket.
        self.progress.fetch_add(1, Ordering::Release);
        let result = self.pipe.read(buf);
        self.progress.fetch_add(1, Ordering::Release);
        result
    }
}

// Retain the start of one logical line and discard its entire tail before
// publishing it. A child's stderr must never contain a stdout parser error.
fn read_diagnostic(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    const LIMIT: usize = 4096;
    let mut bytes = Vec::new();
    if reader
        .by_ref()
        .take((LIMIT + 1) as u64)
        .read_until(b'\n', &mut bytes)?
        == 0
    {
        return Ok(None);
    }
    let truncated = bytes.len() > LIMIT && !bytes.ends_with(b"\n");
    if truncated {
        reader.skip_until(b'\n')?;
        bytes.truncate(LIMIT);
        if let Err(error) = std::str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
    }
    let mut text = String::from_utf8_lossy(&bytes).trim().to_owned();
    if truncated {
        text.push('…');
    }
    Ok(Some(text))
}

impl Readers {
    pub fn start(
        child: &mut Child,
        feed: Feed,
        generation: u64,
        on_layout: impl Fn(crate::settings::LayoutReport) + Send + 'static,
    ) -> Self {
        Self::start_with_control(child, feed, generation, on_layout, |_| {})
    }

    pub fn start_with_control(
        child: &mut Child,
        feed: Feed,
        generation: u64,
        on_layout: impl Fn(crate::settings::LayoutReport) + Send + 'static,
        on_control: impl Fn(u8) + Send + 'static,
    ) -> Self {
        let read_progress = Arc::new(AtomicUsize::new(0));
        let stdout = OutputPipe {
            pipe: child.stdout.take().expect("stdout is piped"),
            progress: Arc::clone(&read_progress),
        };
        let stderr = child.stderr.take().expect("stderr is piped");
        let last_line = Arc::new(Mutex::new(None));
        let line = Arc::clone(&last_line);
        let diagnostics = thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            loop {
                match read_diagnostic(&mut reader) {
                    Ok(None) => return true,
                    Err(_) => return false,
                    Ok(Some(text)) if !text.is_empty() => {
                        *line.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
                    }
                    Ok(_) => {}
                }
            }
        });
        let output = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read(&mut reader) {
                    Ok(Some(Message::Snapshot(snapshot))) => feed.publish(generation, *snapshot),
                    Ok(Some(Message::Layout(layout))) => on_layout(layout),
                    Ok(Some(Message::Control(byte))) => on_control(byte),
                    Ok(None) => break,
                    Err(error) => {
                        feed.fail(generation, error.key, error.detail);
                        break;
                    }
                }
            }
            // If the overlay exits abruptly without emitting `control 255`, notify any attached
            // native collector to stop and uninstall its detours immediately.
            on_control(adc_core::protocol::STOP);
        });
        Self {
            output,
            diagnostics: Some(diagnostics),
            last_line,
            read_progress,
            exited_at: None,
        }
    }

    pub fn last_message(&self) -> Option<String> {
        self.last_line
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn ready_to_report(&mut self) -> bool {
        let finished = self.output.is_finished();
        if finished
            && self
                .diagnostics
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
        {
            return true;
        }
        // A descendant can keep a descriptor open indefinitely. Only time out
        // a stationary pipe read, not a callback with a settlement behind it.
        let ticket = self.read_progress.load(Ordering::Acquire);
        let (since, previous) = self
            .exited_at
            .get_or_insert_with(|| (Instant::now(), ticket));
        if ticket != *previous {
            *previous = ticket;
            *since = Instant::now();
        }
        (finished || ticket & 1 != 0) && since.elapsed() >= Duration::from_millis(200)
    }

    /// Only Stop waits, with the GUI's overlay mutex released. On macOS the
    /// reader inherits stderr and releases its instance lock before EOF.
    pub fn drain(&mut self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        #[cfg(not(target_os = "macos"))]
        self.ready_to_report();
        while !self.output.is_finished()
            || self.diagnostics.as_ref().is_some_and(|t| !t.is_finished())
        {
            if Instant::now() >= deadline {
                // macOS must also wait for the owned reader's inherited stderr.
                #[cfg(not(target_os = "macos"))]
                return self.ready_to_report();
                #[cfg(target_os = "macos")]
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
        self.diagnostics
            .take()
            .is_none_or(|handle| handle.join().unwrap_or(false))
    }
}

struct State {
    generation: u64,
    snapshot: Snapshot,
    paused_observation: Option<Snapshot>,
    channel: Option<Channel<Snapshot>>,
}

impl State {
    fn notify(&mut self) {
        self.snapshot.revision += 1;
        if let Some(channel) = &self.channel
            && channel.send(self.snapshot.clone()).is_err()
        {
            self.channel = None;
        }
    }

    // An archive amendment must never become the current board for a new
    // subscriber, a restart or an exit transition.
    fn archive(&mut self, mut snapshot: Snapshot) {
        self.snapshot.revision += 1;
        snapshot.revision = self.snapshot.revision;
        if let Some(channel) = &self.channel
            && channel.send(snapshot).is_err()
        {
            self.channel = None;
        }
    }

    /// Keep the last measured totals (and their session ID) until a new frame arrives.
    fn transition(&mut self, phase: &str, diagnostic: Option<&str>, detail: Option<String>) {
        if let Some(observation) = self.paused_observation.take() {
            self.archive(observation);
        }
        self.snapshot.launcher_transition = true;
        self.snapshot.phase = phase.into();
        self.snapshot.diagnostic = diagnostic.map(str::to_owned);
        if self.snapshot.group_state.as_deref() == Some("active") {
            self.snapshot.group_state = Some("lastObserved".into());
        }
        self.snapshot.detail = detail;
        self.snapshot.collector_kind = None;
        self.snapshot.recent_dps = None;
        self.snapshot.recent_hps = None;
        self.snapshot.board = None;
        for row in &mut self.snapshot.rows {
            row.recent_dps = None;
            row.recent_hps = None;
        }
        self.notify();
    }
}

#[derive(Clone)]
pub struct Feed(Arc<Mutex<State>>);

impl Default for Feed {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            generation: 0,
            snapshot: Snapshot {
                phase: "stopped".into(),
                ..Snapshot::default()
            },
            paused_observation: None,
            channel: None,
        })))
    }
}

impl Feed {
    #[cfg(all(target_os = "macos", test))]
    pub fn diagnostic(&self) -> Option<String> {
        self.0.lock().unwrap().snapshot.diagnostic.clone()
    }

    pub fn subscribe(&self, channel: Channel<Snapshot>) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = channel.send(state.snapshot.clone());
        state.channel = Some(channel);
    }

    pub fn begin(&self, overlay_id: u64) -> u64 {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.generation += 1;
        state.snapshot.overlay_id = overlay_id;
        state.transition("starting", None, None);
        state.generation
    }

    pub fn publish(&self, generation: u64, mut snapshot: Snapshot) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if generation != state.generation {
            return;
        }
        // Revisions belong to the GUI session, so restarting the bridge cannot move them back.
        snapshot.revision = state.snapshot.revision;
        snapshot.session_id = generation;
        snapshot.overlay_id = state.snapshot.overlay_id;
        snapshot.launcher_transition = false;
        if snapshot.archive_only {
            // The overlay still owns retirement and settlement. Only a launcher
            // transition during display pause needs the unfinished observation.
            if snapshot.phase == "paused" {
                snapshot.phase = "waitingBattle".into();
                state.paused_observation = Some(snapshot);
                return;
            }
            if state
                .paused_observation
                .as_ref()
                .is_some_and(|last| last.round == snapshot.round)
            {
                state.paused_observation = None;
            }
            state.archive(snapshot);
        } else {
            if snapshot.phase != "paused" {
                state.paused_observation = None;
            }
            state.snapshot = snapshot;
            state.notify();
        }
    }

    pub fn exited(&self, generation: u64, success: bool, message: Option<String>) {
        match (success, message) {
            (true, _) => self.stop(generation, None),
            (false, Some(detail)) => self.stop(generation, Some(detail)),
            (false, None) => self.fail(generation, "silentExit", None),
        }
    }

    pub fn stop(&self, generation: u64, failure: Option<String>) {
        self.finish(generation, None, failure);
    }

    pub fn fail(&self, generation: u64, diagnostic: &'static str, detail: Option<String>) {
        self.finish(generation, Some(diagnostic), detail);
    }

    fn finish(&self, generation: u64, diagnostic: Option<&str>, failure: Option<String>) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if generation != state.generation {
            return;
        }
        state.generation += 1;
        let phase = if diagnostic.is_some() || failure.is_some() {
            "error"
        } else {
            "stopped"
        };
        state.transition(phase, diagnostic, failure);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn retry_identifies_the_exiting_process_separately_from_retained_totals() {
        let feed = Feed::default();
        let first = feed.begin(11);
        feed.publish(
            first,
            Snapshot {
                phase: "live".into(),
                total: Some(600.),
                ..Default::default()
            },
        );
        feed.exited(first, false, Some("first error".into()));
        {
            let state = feed.0.lock().unwrap();
            assert_eq!(state.snapshot.overlay_id, 11);
            assert_eq!(state.snapshot.detail.as_deref(), Some("first error"));
        }
        let second = feed.begin(21);
        feed.exited(second, false, None);
        let state = feed.0.lock().unwrap();
        assert_eq!(state.snapshot.overlay_id, 21);
        assert_eq!(state.snapshot.session_id, first);
        assert_eq!(state.snapshot.total, Some(600.));
        assert_eq!(state.snapshot.diagnostic.as_deref(), Some("silentExit"));
        assert!(state.snapshot.detail.is_none());
    }

    #[test]
    fn archive_only_updates_never_become_the_current_snapshot() {
        let feed = Feed::default();
        let generation = feed.begin(1);
        feed.publish(
            generation,
            Snapshot {
                phase: "waitingBattle".into(),
                ..Default::default()
            },
        );
        let revision = feed.0.lock().unwrap().snapshot.revision;
        feed.publish(
            generation,
            Snapshot {
                archive_only: true,
                phase: "waitingBattle".into(),
                round: Some(1),
                total: Some(601.0),
                ..Default::default()
            },
        );
        let s = feed.0.lock().unwrap();
        assert_eq!(s.snapshot.revision, revision + 1);
        assert!(s.snapshot.round.is_none() && !s.snapshot.archive_only);
    }

    #[test]
    fn only_the_latest_unfinished_pause_observation_is_archived_on_stop() {
        for action in ["stop", "exit", "restart", "resume", "settle"] {
            let feed = Feed::default();
            let generation = feed.begin(11);
            let (send, recv) = std::sync::mpsc::channel();
            feed.subscribe(Channel::new(move |body| {
                let tauri::ipc::InvokeResponseBody::Json(data) = body else {
                    panic!("expected a live snapshot");
                };
                send.send(serde_json::from_str::<serde_json::Value>(&data).unwrap())
                    .unwrap();
                Ok(())
            }));
            let frame = |phase: &str, round, total, archive_only| Snapshot {
                phase: phase.into(),
                round: Some(round),
                total: Some(total),
                archive_only,
                group_state: Some(
                    if archive_only {
                        "lastObserved"
                    } else {
                        "active"
                    }
                    .into(),
                ),
                ..Default::default()
            };
            feed.publish(generation, frame("paused", 1, 100., false));
            feed.publish(generation, frame("paused", 1, 200., true));
            feed.publish(generation, frame("paused", 1, 300., true));
            let visible: Vec<_> = recv.try_iter().collect();
            assert_eq!(visible.len(), 2);
            assert_eq!(visible[1]["total"], 100.);
            match action {
                "stop" => feed.stop(generation, None),
                "exit" => feed.fail(generation, "silentExit", None),
                "restart" => (),
                "resume" => feed.publish(generation, frame("live", 1, 400., false)),
                _ => {
                    let mut settled = frame("waitingBattle", 1, 320., true);
                    settled.group_state = Some("ended".into());
                    feed.publish(generation, settled);
                    feed.publish(generation, frame("paused", 2, 90., true));
                    feed.stop(generation, None);
                }
            }
            feed.begin(12);
            let events: Vec<_> = recv.try_iter().collect();
            assert!(
                events.windows(2).all(|p| p[1]["revision"].as_u64().unwrap()
                    == p[0]["revision"].as_u64().unwrap() + 1)
            );
            let archived: Vec<_> = events.iter().filter(|e| e["archiveOnly"] == true).collect();
            if action == "resume" {
                assert!(archived.is_empty());
                assert_eq!(events.last().unwrap()["total"], 400.);
                continue;
            }
            assert_eq!(archived.len(), if action == "settle" { 2 } else { 1 });
            assert_eq!(
                archived[0]["total"],
                if action == "settle" { 320. } else { 300. }
            );
            let last = archived.last().unwrap();
            assert_eq!(last["phase"], "waitingBattle");
            assert_eq!(last["groupState"], "lastObserved");
            assert_eq!(last["sessionId"], generation);
            assert_eq!(last["overlayId"], 11);
            assert_eq!(last["total"], if action == "settle" { 90. } else { 300. });
            assert_eq!(events.last().unwrap()["total"], 100.);
        }
    }

    #[test]
    fn stderr_is_bounded_per_line_even_when_the_tail_spans_buffers() {
        let raw = format!(
            "Cannot start {}中{}\nsecond line\n{}",
            "x".repeat(4082),
            "tail".repeat(5000),
            "a".repeat(4096)
        );
        let mut reader = BufReader::with_capacity(17, raw.as_bytes());
        let line = read_diagnostic(&mut reader).unwrap().unwrap();
        assert_eq!(line, format!("Cannot start {}…", "x".repeat(4082)));
        assert_eq!(
            read_diagnostic(&mut reader).unwrap().as_deref(),
            Some("second line")
        );
        assert_eq!(
            read_diagnostic(&mut reader).unwrap(),
            Some("a".repeat(4096))
        );
        assert!(read_diagnostic(&mut reader).unwrap().is_none());
    }

    #[test]
    fn stop_archives_only_unsettled_groups() {
        for (from, to) in [
            ("active", "lastObserved"),
            ("ended", "ended"),
            ("carriedForward", "carriedForward"),
            ("lastObserved", "lastObserved"),
        ] {
            let feed = Feed::default();
            let id = feed.begin(1);
            feed.publish(
                id,
                Snapshot {
                    group_state: Some(from.into()),
                    ..Snapshot::default()
                },
            );
            feed.stop(id, None);
            assert_eq!(
                feed.0.lock().unwrap().snapshot.group_state.as_deref(),
                Some(to)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn exit_cannot_overtake_a_settlement_behind_a_pending_layout() {
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        let mut child = Command::new("/bin/sh")
            .args(["-c", r#"printf '%s\n' 'layout {"revision":1,"layout":{}}' 'live {"phase":"ended","revision":2,"total":321,"groupState":"ended","round":1,"rows":[]}'"#])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn().unwrap();
        let feed = Feed::default();
        let id = feed.begin(1);
        let (started, waiting) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let mut readers = Readers::start(&mut child, feed.clone(), id, move |_| {
            started.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        child.wait().unwrap();
        assert!(!readers.ready_to_report());
        readers.exited_at.as_mut().unwrap().0 -= Duration::from_secs(1);
        assert!(!readers.ready_to_report());
        resume.send(()).unwrap();
        assert!(readers.drain());
        assert!(readers.ready_to_report());
        feed.exited(id, true, None);
        let state = feed.0.lock().unwrap();
        assert_eq!(state.snapshot.group_state.as_deref(), Some("ended"));
        assert_eq!(state.snapshot.total, Some(321.));
    }

    #[cfg(unix)]
    #[test]
    fn protocol_failures_are_localizable_and_do_not_pollute_stderr() {
        use std::process::{Command, Stdio};
        for message in ["", "actual error"] {
            let mut child = Command::new("/bin/sh")
                .args([
                    "-c",
                    r#"printf '%s\n' "$1" >&2; printf 'live {'"#,
                    "script",
                    message,
                ])
                .stderr(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let feed = Feed::default();
            let id = feed.begin(1);
            let mut readers = Readers::start(&mut child, feed.clone(), id, |_| {});
            child.wait().unwrap();
            assert!(readers.drain());
            feed.stop(id, readers.last_message());
            let s = feed.0.lock().unwrap();
            assert_eq!(s.snapshot.diagnostic.as_deref(), Some("streamTruncated"));
            assert!(s.snapshot.detail.is_none());
            assert_eq!(
                readers.last_message().as_deref(),
                (!message.is_empty()).then_some(message)
            );
        }
    }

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
        let mut prefixed =
            BufReader::new(&b"live {\"phase\":\"live\",\"revision\":2,\"rows\":[]}\n"[..]);
        assert!(matches!(
            read(&mut prefixed).unwrap(),
            Some(Message::Snapshot(s)) if s.phase == "live" && s.revision == 2
        ));
        assert!(read(&mut BufReader::new(&b"layout []\n"[..])).is_err());
        assert!(read(&mut BufReader::new(&b"layout {}"[..])).is_err());
    }

    #[test]
    fn producer_diagnostics_are_distinct_from_launcher_replays() {
        let feed = Feed::default();
        let generation = feed.begin(1);
        for phase in ["starting", "error"] {
            let value = serde_json::json!({
                "phase": phase, "revision": 1, "rows": [], "launcherTransition": true
            });
            let snapshot = serde_json::from_value::<Snapshot>(value).unwrap();
            assert!(!snapshot.launcher_transition);
            feed.publish(generation, snapshot);
            let state = feed.0.lock().unwrap();
            let sent = serde_json::to_value(&state.snapshot).unwrap();
            assert_eq!(sent["phase"], phase);
            assert_eq!(sent["launcherTransition"], false);
        }
        feed.fail(generation, "silentExit", None);
        let state = feed.0.lock().unwrap();
        let sent = serde_json::to_value(&state.snapshot).unwrap();
        assert_eq!(sent["phase"], "error");
        assert_eq!(sent["launcherTransition"], true);
    }

    #[test]
    fn restart_separates_producers_even_when_the_new_round_number_matches() {
        let feed = Feed::default();
        let first = feed.begin(1);
        feed.publish(
            first,
            Snapshot {
                phase: "live".into(),
                round: Some(1),
                game_seconds: Some(2.0),
                total: Some(500.0),
                ..Snapshot::default()
            },
        );
        feed.stop(first, None);
        let stopped = feed.0.lock().unwrap().snapshot.clone();
        assert!(stopped.launcher_transition);
        assert_eq!(stopped.total, Some(500.0));
        let second = feed.begin(1);
        let starting = feed.0.lock().unwrap().snapshot.clone();
        assert!(starting.launcher_transition);
        assert_eq!(starting.phase, "starting");
        assert_eq!(starting.revision, stopped.revision + 1);
        assert_eq!(starting.session_id, first);
        assert_eq!(starting.total, stopped.total);
        feed.publish(
            second,
            Snapshot {
                phase: "live".into(),
                round: Some(1),
                game_seconds: Some(4.0),
                total: Some(100.0),
                ..Snapshot::default()
            },
        );
        let state = feed.0.lock().unwrap();
        assert_eq!(state.snapshot.total, Some(100.0));
        assert!(!state.snapshot.launcher_transition);
        assert_eq!(state.snapshot.session_id, second);
        assert_eq!(
            serde_json::to_value(&state.snapshot).unwrap()["sessionId"],
            second
        );
    }

    #[test]
    fn stale_bridge_cannot_overwrite_a_restarted_session() {
        let feed = Feed::default();
        let old = feed.begin(1);
        let new = feed.begin(1);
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
    fn accepts_v3_battle_phases_and_preserves_unknown_legacy_attribution() {
        for phase in ["battlePaused", "spectating", "uncertain", "live"] {
            let json = serde_json::json!({
                "phase": phase, "revision": 1, "estimated": true, "rateSegment": 7, "rows": []
            });
            let mut input = BufReader::new(std::io::Cursor::new(format!("live {json}\n")));
            let Some(Message::Snapshot(snapshot)) = read(&mut input).unwrap() else {
                panic!()
            };
            assert_eq!(snapshot.phase, phase);
            assert_eq!(
                (snapshot.estimated, snapshot.rate_segment),
                (Some(true), Some(7))
            );
        }
        let old: Snapshot =
            serde_json::from_str(r#"{"phase":"live","revision":1,"rows":[]}"#).unwrap();
        assert!(old.valid());
        assert_eq!((old.estimated, old.rate_segment), (None, None));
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
        assert_eq!(legacy.rows[0].healing_share, None);

        // Wire `healingShare` passes validation within [0, 1] and rejects out-of-range values.
        let mut with_hs = decoded.clone();
        with_hs.rows[0].healing_share = Some(102.0 / 202.0);
        assert!(with_hs.valid());
        let mut bad_hs = decoded.clone();
        bad_hs.rows[0].healing_share = Some(1.05);
        assert!(!bad_hs.valid());

        let feed = Feed::default();
        let generation = feed.begin(1);
        feed.publish(generation, decoded.clone());
        let restarted = feed.begin(1);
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
        let generation = feed.begin(1);
        assert_eq!(feed.0.lock().unwrap().snapshot.revision, 1);
        assert_eq!(feed.0.lock().unwrap().snapshot.phase, "starting");
        feed.stop(generation, Some("failed".into()));
        assert_eq!(feed.0.lock().unwrap().snapshot.revision, 2);
        let _restarted = feed.begin(1);
        let state = feed.0.lock().unwrap();
        assert_eq!(state.snapshot.revision, 3);
        assert_eq!(state.snapshot.phase, "starting");
        assert_eq!(state.snapshot.detail, None);
    }

    #[test]
    fn paused_collector_switch_delivers_retired_unsettled_round_to_subscriber_exactly_once() {
        let feed = Feed::default();
        let (tx, rx) = std::sync::mpsc::channel::<Snapshot>();
        feed.subscribe(tauri::ipc::Channel::new(move |body| {
            if let tauri::ipc::InvokeResponseBody::Json(json) = body {
                let snap: Snapshot = serde_json::from_str(&json).unwrap();
                let _ = tx.send(snap);
            }
            Ok(())
        }));
        let _initial = rx.recv().unwrap();
        let generation = feed.begin(1);
        let _starting = rx.recv().unwrap();

        let snap = |phase: &str, archive_only: bool, round: u64, total: f64, group_state: &str| {
            Snapshot {
                archive_only,
                phase: phase.into(),
                round: Some(round),
                group_state: Some(group_state.into()),
                total: Some(total),
                ..Snapshot::default()
            }
        };

        // Round 7 live 600 -> pause -> unsettled 700 arrives (stashed as paused/archiveOnly)
        // -> retire_for_switch emits waitingBattle/archiveOnly 700 -> frozen 600 stays on screen
        // -> replacement collector sends Round 8 total 9 -> resume & stop.
        feed.publish(generation, snap("live", false, 7, 600.0, "active"));
        feed.publish(generation, snap("paused", false, 7, 600.0, "active"));
        feed.publish(generation, snap("paused", true, 7, 700.0, "lastObserved"));
        feed.publish(generation, snap("waitingBattle", true, 7, 700.0, "lastObserved"));
        feed.publish(generation, snap("paused", false, 7, 600.0, "active"));
        feed.publish(generation, snap("live", false, 8, 9.0, "active"));
        feed.stop(generation, None);

        let delivered: Vec<Snapshot> = rx.try_iter().collect();
        let round7_700: Vec<&Snapshot> = delivered
            .iter()
            .filter(|s| s.round == Some(7) && s.total == Some(700.0))
            .collect();
        assert_eq!(round7_700.len(), 1, "delivered: {delivered:?}");
        assert!(round7_700[0].archive_only);
        assert!(delivered.iter().any(|s| s.round == Some(8) && s.total == Some(9.0)));
    }
}
