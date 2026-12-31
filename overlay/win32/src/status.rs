//! Nonblocking stderr framing, independent of Win32. Only complete wire records affect the
//! board. Human diagnostics share the pipe but never need to understand a battle phase.
use crate::{
    capture::Board,
    protocol::{EVENT_PREFIX, Event},
    text,
};
use std::{
    borrow::Cow,
    io::{self, Read},
    time::Instant,
};

// Pausing freezes observations, but process and connection diagnostics stay live.
pub fn phase(
    board: &Board,
    has_game: bool,
    paused: bool,
    raw: Option<&str>,
    read_failed: bool,
) -> &'static str {
    match raw {
        _ if paused => "paused",
        _ if read_failed => "delayed",
        Some("Client or data layout unsupported; waiting for a different process.") => "error",
        Some(
            "Waiting for the authorized read-only worker."
            | "Waiting for the authorized enhanced worker.",
        ) => "starting",
        Some("Waiting for the official Windows client." | crate::capture::MULTIPLE_GAMES) => {
            "waitingGame"
        }
        _ => board.live_phase(has_game),
    }
}

pub fn live_phase(
    board: &Board,
    has_game: bool,
    paused: bool,
    raw: Option<&str>,
    problem: Option<String>,
) -> (&'static str, Option<String>) {
    let phase = phase(board, has_game, paused, raw, problem.is_some());
    let detail = problem.or_else(|| {
        raw.filter(|line| *line != "Waiting for the official Windows client.")
            .map(|line| text::collector_line(line).to_owned())
    });
    (phase, detail)
}

/// Diagnostics stay current while their qualifier follows the visible totals.
pub fn display_notice(
    visible: &Board,
    paused: bool,
    problem: Option<&str>,
    notice: Option<&str>,
) -> Option<String> {
    let line = problem
        .or_else(|| paused.then(|| notice.map(text::collector_line).unwrap_or(text::paused())))?;
    Some(text::qualify(line, visible.estimated()).into_owned())
}

enum Line {
    State(Event),
    Other(String),
}

#[derive(Default)]
pub struct Output {
    pending: Vec<u8>,
    latest: Option<Line>,
    /// Last stream on stderr: its disconnect notice can trail a newer snapshot on stdout.
    stream: Option<u64>,
}

impl Output {
    /// Read at most the bytes reported available by the pipe; keep an unfinished line for later.
    pub fn read(
        &mut self,
        input: &mut impl Read,
        available: usize,
        board: &mut Board,
        now: Instant,
    ) -> io::Result<usize> {
        let start = self.pending.len();
        self.pending.resize(start + available, 0);
        let read = input.read(&mut self.pending[start..]);
        self.pending
            .truncate(start + read.as_ref().copied().unwrap_or(0));
        let read = read?;
        if let Some(end) = self.pending[start..]
            .iter()
            .rposition(|&byte| byte == b'\n')
        {
            let end = start + end;
            for raw in self.pending[..end].split(|&byte| byte == b'\n') {
                Self::line(raw, true, &mut self.latest, &mut self.stream, board, now);
            }
            self.pending.drain(..=end);
        }
        Ok(read)
    }

    /// Consumes one complete line pushed from an external host-managed collector (`--external-feed`).
    pub fn push_line(&mut self, raw: &str, board: &mut Board, now: Instant) {
        Self::line(
            raw.as_bytes(),
            true,
            &mut self.latest,
            &mut self.stream,
            board,
            now,
        );
    }

    fn line(
        raw: &[u8],
        complete: bool,
        latest: &mut Option<Line>,
        stream: &mut Option<u64>,
        board: &mut Board,
        now: Instant,
    ) {
        let decoded = String::from_utf8_lossy(raw);
        let line = decoded.trim();
        // The recorder announces its JSONL path just after the first lifecycle event. That
        // one-time progress line is not a new status; the capture phase need not repeat.
        if line.is_empty()
            || line
                .strip_prefix("Recording to ")
                .is_some_and(|path| path.ends_with(".jsonl"))
        {
            return;
        }
        // Even with malformed JSON or a broken delimiter the reserved marker is never UI text.
        if let Some(json) = line.strip_prefix(EVENT_PREFIX) {
            if complete
                && let Ok(event) = serde_json::from_str::<Event>(json)
                && event.sequence != 0
            {
                board.follow(event, now);
                *stream = Some(event.stream_id);
                *latest = Some(Line::State(event));
            }
        } else if !line.starts_with(EVENT_PREFIX.trim_end()) {
            if text::disconnected_notice(line).is_some()
                && let Some(id) = *stream
            {
                board.disconnect(id, now);
            }
            *latest = Some(Line::Other(line.to_owned()));
        }
    }

    pub fn finish(&mut self, board: &mut Board, now: Instant) {
        // A final human error need not have been newline-terminated.
        Self::line(
            &self.pending,
            false,
            &mut self.latest,
            &mut self.stream,
            board,
            now,
        );
        self.pending.clear();
        if let Some(id) = self.stream {
            board.disconnect(id, now);
        }
    }

    /// Whether the collector has emitted a structured `adc-state` lifecycle event.
    pub fn has_state(&self) -> bool {
        matches!(self.latest, Some(Line::State(_)))
    }

    // A snapshot from a newer worker supersedes the old worker's disconnect notice.
    pub fn notice(&self, board: &Board) -> Option<&str> {
        let Some(Line::Other(line)) = self.latest.as_ref() else {
            return None;
        };
        if text::disconnected_notice(line).is_some()
            && board
                .latest_event()
                .is_some_and(|e| self.stream.is_none_or(|old| e.stream_id > old))
        {
            return None;
        }
        Some(line)
    }

    /// Translate at draw time so changing language doesn't require another collector message.
    pub fn message(&self, board: &Board) -> Cow<'_, str> {
        if let Some(line) = self.notice(board) {
            return text::qualify(text::collector_line(line), board.estimated());
        }
        if board.live_phase(true) == "delayed" {
            return text::qualify(text::delayed(), board.estimated());
        }
        let event = board.latest_event().or(match self.latest.as_ref() {
            Some(Line::State(event)) => Some(*event),
            _ => None,
        });
        match event {
            Some(event) => text::qualify(text::phase(event), event.estimated || board.estimated()),
            None => text::starting_collector().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capture::fixture::{event, observe},
        protocol::Phase,
    };

    #[test]
    fn pausing_preserves_current_diagnostics_without_resuming_the_display() {
        let board = Board::new(None);
        for line in [
            crate::capture::MULTIPLE_GAMES,
            "Client or data layout unsupported; waiting for a different process.",
            "Waiting for the authorized read-only worker.",
            "Waiting for the authorized enhanced worker.",
        ] {
            let (phase, detail) = live_phase(&board, true, true, Some(line), None);
            assert_eq!(phase, "paused");
            assert_eq!(detail.as_deref(), Some(text::collector_line(line)));
        }
        assert_eq!(
            phase(
                &board,
                true,
                false,
                Some("Waiting for the authorized enhanced worker."),
                false,
            ),
            "starting"
        );
        assert_eq!(live_phase(&board, true, true, None, None), ("paused", None));
    }

    #[test]
    fn capture_read_failures_hide_live_data_but_do_not_disable_resume() {
        let mut board = Board::new(None);
        let now = Instant::now();
        observe(&mut board, event(1, 1, Phase::Capturing), 1.0, 100.0, now);
        for (paused, expected) in [(false, "delayed"), (true, "paused")] {
            let problem = Some("read failed".to_owned());
            assert_eq!(
                live_phase(&board, true, paused, None, problem.clone()),
                (expected, problem)
            );
        }
    }

    #[test]
    fn status_notices_follow_the_visible_boards_quality() {
        let mut board = Board::new(None);
        let now = Instant::now();
        observe(&mut board, event(1, 1, Phase::Capturing), 1.0, 50.0, now);
        let frozen = board.freeze();
        let mut next = event(2, 2, Phase::Capturing);
        next.estimated = true;
        observe(&mut board, next, 1.0, 200.0, now);
        assert_eq!(
            display_notice(&board, false, Some("read failed"), None).unwrap(),
            text::qualify("read failed", true)
        );
        assert_eq!(
            display_notice(&frozen, true, None, Some("new warning")).as_deref(),
            Some("new warning")
        );
        assert_eq!(
            display_notice(&board.freeze(), true, None, None).unwrap(),
            text::qualify(text::paused(), true)
        );
    }

    fn wire(event: Event) -> String {
        format!(
            "{EVENT_PREFIX}{}\r\n",
            serde_json::to_string(&event).unwrap()
        )
    }

    fn feed(output: &mut Output, board: &mut Board, mut bytes: &[u8], now: Instant) {
        let len = bytes.len();
        output.read(&mut bytes, len, board, now).unwrap();
    }

    fn publisher(frames: &mut Vec<serde_json::Value>) -> impl FnMut(&mut Board, &Output) {
        let mut live = crate::capture::LiveOutput::default();
        move |board, status| {
            let phase = live_phase(board, true, false, status.notice(board), None);
            live.emit(board, None, phase, str::to_owned, |line| {
                frames.push(serde_json::from_str(line.strip_prefix("live ").unwrap()).unwrap());
            });
        }
    }

    #[test]
    fn settlement_pipe_order_preserves_the_last_live_peak_without_restoring_tiles() {
        use crate::capture::{Input, fixture::frame};

        for settling_first in [false, true] {
            let now = Instant::now();
            let mut board = Board::new(None);
            let mut input = Input::default();
            let mut status = Output::default();
            let mut frames = Vec::new();
            let mut publish = publisher(&mut frames);

            let settling = event(4, 1, Phase::Settling);
            for (state, seconds, damage) in [
                (event(1, 1, Phase::Capturing), 0., 0.),
                (event(2, 1, Phase::Capturing), 1., 100.),
                (event(3, 1, Phase::Capturing), 1.02, 1020.),
                (settling, 1.04, 1020.),
                (event(5, 1, Phase::Settling), 1.06, 1050.),
                (event(6, 2, Phase::Capturing), 0., 7.),
            ] {
                let mut queued = None;
                input
                    .feed(
                        format!("{}\n", frame(state, seconds, damage)).as_bytes(),
                        |row| {
                            queued = Some(row);
                        },
                    )
                    .unwrap();
                if matches!(state.sequence, 1 | 6) {
                    feed(&mut status, &mut board, wire(state).as_bytes(), now);
                }
                if state.sequence == if settling_first { 3 } else { 4 } {
                    // Stdout already queued this row; only stderr's consumption time differs.
                    assert!(board.keyed_placement().is_some());
                    feed(&mut status, &mut board, wire(settling).as_bytes(), now);
                    assert!(board.keyed_placement().is_none());
                    if !settling_first {
                        assert_eq!(board.live_phase(true), "waitingBattle");
                    }
                }
                board.observe(queued.unwrap(), now);
                publish(&mut board, &status);
                if board.finish_observations() {
                    publish(&mut board, &status);
                }
                if settling_first && state.sequence == 3 {
                    assert_eq!(board.live_phase(true), "waitingBattle");
                    assert!(board.keyed_placement().is_none());
                }
                if matches!(state.sequence, 4 | 5) {
                    assert!(board.keyed_placement().is_none());
                }
            }
            input.finish().unwrap();
            drop(publish);

            let first = frames.iter().filter(|s| s["round"] == 1);
            let spike = first
                .clone()
                .find(|s| s["phase"] == "live" && s["gameSeconds"] == 1.02)
                .unwrap();
            assert_eq!(spike["groupState"], "active");
            assert_eq!(spike["rows"][0]["recentDps"], 1000.);
            assert_eq!(spike["rows"][0]["recentHps"], 250.);
            assert_eq!(spike["board"].is_null(), settling_first);
            let peak = |field: &str| {
                first
                    .clone()
                    .filter_map(|s| s[field].as_f64())
                    .max_by(f64::total_cmp)
            };
            assert_eq!(
                (peak("recentDps"), peak("recentHps")),
                (Some(1000.), Some(250.))
            );

            let ended: Vec<_> = first.filter(|s| s["groupState"] == "ended").collect();
            assert_eq!(ended.len(), 2);
            assert_eq!(ended[0]["total"], 1020.);
            assert_eq!(ended[1]["total"], 1050.);
            assert_eq!(ended[1]["totalHealing"], 262.5);
            for s in ended {
                assert_eq!(s["phase"], "ended");
                assert!(
                    s["board"].is_null() && s["recentDps"].is_null() && s["recentHps"].is_null()
                );
                assert!(s["rows"][0]["recentDps"].is_null() && s["rows"][0]["recentHps"].is_null());
            }
            let next = frames.last().unwrap();
            assert_eq!(next["round"], 2);
            assert_eq!(next["total"], 7.);
            assert!(next["recentDps"].is_null() && next["recentHps"].is_null());
        }
    }

    #[test]
    fn preparation_ahead_of_queued_rows_keeps_the_spike_only_in_history() {
        for extra_settlement in [false, true] {
            for (early, next_early, split) in [
                (false, false, false),
                (true, false, false),
                (true, false, true),
                (true, true, false),
                (true, true, true),
            ] {
                let now = Instant::now();
                let mut board = Board::new(None);
                let mut status = Output::default();
                let mut frames = Vec::new();
                let mut publish = publisher(&mut frames);
                let settle = event(4, 1, Phase::Settling);
                let preparing = 6 + u64::from(extra_settlement);
                let mut transitions = String::new();
                if extra_settlement {
                    transitions.push_str(&wire(event(6, 0, Phase::Settling)));
                }
                transitions.push_str(&wire(event(preparing, 0, Phase::Preparing)));
                let next = event(preparing + 1, 2, Phase::Capturing);
                if next_early {
                    transitions.push_str(&wire(next));
                }

                for (sequence, seconds, damage) in [(1, 0., 0.), (2, 1., 100.)] {
                    observe(
                        &mut board,
                        event(sequence, 1, Phase::Capturing),
                        seconds,
                        damage,
                        now,
                    );
                    publish(&mut board, &status);
                }
                for (state, seconds, damage) in [
                    (event(3, 1, Phase::Capturing), 1.02, 1020.),
                    (settle, 1.04, 1020.),
                    (event(5, 1, Phase::Settling), 1.06, 1050.),
                ] {
                    if early && state.sequence == 3 {
                        let batch = wire(settle) + &transitions;
                        feed(&mut status, &mut board, batch.as_bytes(), now);
                        assert!(board.placement().is_none() && board.recent_dps().is_none());
                    }
                    if !early && state.sequence == 4 {
                        feed(&mut status, &mut board, wire(settle).as_bytes(), now);
                    }
                    observe(&mut board, state, seconds, damage, now);
                    publish(&mut board, &status);
                    if (split || !next_early && state.sequence == 5) && board.finish_observations()
                    {
                        publish(&mut board, &status);
                    }
                    if early {
                        let next_marker_applied = next_early && (split || state.sequence > 3);
                        assert_eq!(
                            board.live_phase(true),
                            if next_marker_applied {
                                "waitingDamage"
                            } else {
                                "waitingBattle"
                            }
                        );
                        assert!(board.placement().is_none());
                        assert!(board.recent_dps().is_none() && board.recent_hps().is_none());
                    }
                }
                if !early {
                    feed(&mut status, &mut board, transitions.as_bytes(), now);
                    publish(&mut board, &status);
                }
                if !next_early {
                    feed(&mut status, &mut board, wire(next).as_bytes(), now);
                }
                observe(&mut board, next, 0., 7., now);
                publish(&mut board, &status);
                if board.finish_observations() {
                    publish(&mut board, &status);
                }
                drop(publish);

                let first = frames.iter().filter(|s| s["round"] == 1);
                let spike = first.clone().find(|s| s["recentDps"] == 1000.).unwrap();
                assert_eq!(spike["recentHps"], 250.);
                assert_eq!(spike["rows"][0]["recentDps"], 1000.);
                assert_eq!(spike["rows"][0]["recentHps"], 250.);
                assert_eq!(spike["archiveOnly"], early);
                assert_eq!(spike["board"].is_null(), early);
                let end = first.clone().next_back().unwrap();
                assert_eq!(end["total"], 1050.);
                assert_eq!(end["groupState"], "ended");
                if early {
                    for s in first.filter(|s| s["archiveOnly"] == false).skip(2) {
                        assert_eq!(s["phase"], "waitingBattle");
                        assert!(
                            s["board"].is_null()
                                && s["recentDps"].is_null()
                                && s["recentHps"].is_null()
                        );
                        assert!(
                            s["rows"][0]["recentDps"].is_null()
                                && s["rows"][0]["recentHps"].is_null()
                        );
                    }
                }
                let current = frames.last().unwrap();
                assert_eq!(current["round"], 2);
                assert_eq!(current["phase"], "live");
                assert_eq!(current["total"], 7.);
                assert!(current["recentDps"].is_null() && current["recentHps"].is_null());
                assert_eq!(current["board"]["units"][0]["col"], next.sequence);
            }
        }
    }

    #[test]
    fn another_local_marker_cannot_overtake_the_row_before_settlement() {
        let now = Instant::now();
        let mut board = Board::new(None);
        let next = event(6, 2, Phase::Starting);
        observe(&mut board, event(1, 1, Phase::Capturing), 0., 0., now);
        observe(&mut board, event(2, 1, Phase::Capturing), 1., 100., now);
        board.follow(event(4, 1, Phase::Settling), now);
        board.follow(next, now);

        observe(&mut board, event(3, 1, Phase::Capturing), 1.02, 1020., now);
        assert_eq!(board.live_phase(true), "live");
        assert_eq!(board.recent_dps(), Some(1000.));
        assert!(board.keyed_placement().is_none());
        board.finish_observations();
        assert_eq!(board.latest_event(), Some(next));
        assert!(board.is_empty());
        observe(&mut board, event(4, 1, Phase::Settling), 1.04, 1020., now);
        observe(&mut board, event(5, 1, Phase::Settling), 1.06, 1050., now);
        assert!(board.is_empty() && board.keyed_placement().is_none());
        assert_eq!(board.take_prior().last().unwrap().total_damage(), 1050.);
    }

    #[test]
    fn interruption_order_does_not_change_the_last_measured_peak() {
        for phase in [
            Phase::Uncertain,
            Phase::Spectating,
            Phase::Paused,
            Phase::Rechecking,
        ] {
            for early in [false, true] {
                let now = Instant::now();
                let mut board = Board::new(None);
                let mut status = Output::default();
                let mut frames = Vec::new();
                let mut publish = publisher(&mut frames);
                let interruption = wire(event(4, 0, phase));
                for (sequence, seconds, damage) in [(1, 0., 0.), (2, 1., 100.), (3, 1.02, 1020.)] {
                    if early && sequence == 3 {
                        feed(&mut status, &mut board, interruption.as_bytes(), now);
                    }
                    observe(
                        &mut board,
                        event(sequence, 1, Phase::Capturing),
                        seconds,
                        damage,
                        now,
                    );
                    publish(&mut board, &status);
                }
                if !early {
                    feed(&mut status, &mut board, interruption.as_bytes(), now);
                    publish(&mut board, &status);
                }
                drop(publish);
                let peak = frames.iter().find(|s| s["recentDps"] == 1000.).unwrap();
                assert_eq!(peak["archiveOnly"], early);
                assert_eq!(peak["recentHps"], 250.);
                let shown = frames.iter().rfind(|s| s["archiveOnly"] == false).unwrap();
                assert_eq!(shown["total"], 1020.);
                assert!(shown["recentDps"].is_null() && shown["recentHps"].is_null());
                assert!(shown["board"].is_null());
            }
        }
    }

    #[test]
    fn queued_peaks_survive_resume_rollover_and_status_eof() {
        let resume = event(6, 1, Phase::Capturing);
        let settle = event(5, 1, Phase::Settling);
        let next = event(6, 2, Phase::Starting);
        for (transitions, eof) in [
            (vec![event(5, 0, Phase::Paused), resume], false),
            (vec![event(5, 2, Phase::Starting)], false),
            (vec![event(5, 0, Phase::Preparing), next], false),
            (vec![settle, next], true),
        ] {
            for split in [false, true] {
                let now = Instant::now();
                let mut board = Board::new(None);
                let mut status = Output::default();
                let mut frames = Vec::new();
                let mut publish = publisher(&mut frames);
                feed(
                    &mut status,
                    &mut board,
                    wire(event(1, 1, Phase::Starting)).as_bytes(),
                    now,
                );
                for (seq, seconds, damage) in [(2, 0., 0.), (3, 1., 100.)] {
                    let state = event(seq, 1, Phase::Capturing);
                    if seq == 2 {
                        feed(&mut status, &mut board, wire(state).as_bytes(), now);
                    }
                    observe(&mut board, state, seconds, damage, now);
                    publish(&mut board, &status);
                }
                for &state in &transitions {
                    feed(&mut status, &mut board, wire(state).as_bytes(), now);
                }
                if eof {
                    status.finish(&mut board, now);
                }
                if split {
                    publish(&mut board, &status);
                }
                observe(&mut board, event(4, 1, Phase::Capturing), 1.02, 1020., now);
                publish(&mut board, &status);
                assert!(board.placement().is_none() && board.recent_dps().is_none());
                if split && board.finish_observations() {
                    publish(&mut board, &status);
                }

                let resumed = transitions.contains(&resume);
                if resumed {
                    observe(&mut board, resume, 1.04, 1030., now);
                    publish(&mut board, &status);
                    assert!(board.recent_dps().is_none() && board.recent_hps().is_none());
                    let end = event(7, 1, Phase::Settling);
                    feed(&mut status, &mut board, wire(end).as_bytes(), now);
                    observe(&mut board, end, 1.06, 1050., now);
                    publish(&mut board, &status);
                } else if eof {
                    observe(&mut board, settle, 1.06, 1050., now);
                    publish(&mut board, &status);
                }
                if board.finish_observations() {
                    publish(&mut board, &status);
                }
                observe(&mut board, event(8, 2, Phase::Capturing), 0., 7., now);
                publish(&mut board, &status);
                drop(publish);

                let mut old = frames.iter().filter(|s| s["round"] == 1);
                let peak = old.clone().find(|s| s["recentDps"] == 1000.).unwrap();
                assert_eq!(peak["archiveOnly"], true);
                assert_eq!(peak["recentHps"], 250.);
                assert_eq!(peak["rows"][0]["recentDps"], 1000.);
                assert_eq!(peak["rows"][0]["recentHps"], 250.);
                assert!(peak["board"].is_null());
                let last = old.next_back().unwrap();
                assert_eq!(last["total"], if resumed || eof { 1050. } else { 1020. });
                let current = frames.last().unwrap();
                assert_eq!(current["round"], 2);
                assert_eq!(current["total"], 7.);
                assert!(current["recentDps"].is_null() && current["recentHps"].is_null());
                if eof {
                    assert!(current["board"].is_null());
                }
            }
        }
    }

    #[test]
    fn a_nonlocal_phase_fences_unread_rows_even_while_settlement_is_pending() {
        for (phase, expected) in [
            (Phase::Spectating, "spectating"),
            (Phase::Paused, "battlePaused"),
            (Phase::Uncertain, "uncertain"),
            (Phase::Rechecking, "syncing"),
        ] {
            let now = Instant::now();
            let mut board = Board::new(None);
            observe(&mut board, event(1, 1, Phase::Capturing), 0., 0., now);
            observe(&mut board, event(2, 1, Phase::Capturing), 1., 100., now);
            board.follow(event(4, 1, Phase::Settling), now);
            board.follow(event(5, 0, phase), now);
            observe(&mut board, event(3, 1, Phase::Capturing), 1.02, 1020., now);
            assert_eq!(board.live_phase(true), expected);
            assert_eq!(board.total_damage(), 1020.);
            assert!(board.recent_dps().is_none() && board.recent_hps().is_none());
            assert!(board.keyed_placement().is_none());
        }
    }

    #[test]
    fn every_completed_transition_in_a_batch_reaches_the_board_and_partial_lines_wait() {
        let now = Instant::now();
        let mut output = Output::default();
        let mut board = Board::new(None);
        observe(&mut board, event(1, 1, Phase::Capturing), 1.0, 42.0, now);
        let preparing = event(2, 0, Phase::Preparing);
        let starting = wire(event(3, 2, Phase::Starting));
        let spectating = event(4, 0, Phase::Spectating);
        let (first, rest) = starting.split_at(starting.len() / 2);
        feed(
            &mut output,
            &mut board,
            format!("{}{first}", wire(preparing)).as_bytes(),
            now,
        );
        assert_eq!(board.rows()[0].damage, 42.0);
        assert!(board.placement().is_none());
        assert_eq!(output.message(&board), text::phase(preparing));
        // If only the latest line were processed, the old round would incorrectly survive.
        feed(
            &mut output,
            &mut board,
            format!("{rest}{}disk", wire(spectating)).as_bytes(),
            now,
        );
        assert!(board.is_empty());
        assert_eq!(board.latest_event(), Some(spectating));
        assert_eq!(output.message(&board), text::phase(spectating));
        feed(&mut output, &mut board, b" full\n", now);
        assert_eq!(output.message(&board), "disk full");
        feed(
            &mut output,
            &mut board,
            format!("{EVENT_PREFIX}{{invalid}}\n{EVENT_PREFIX}\r\n").as_bytes(),
            now,
        );
        assert_eq!(output.message(&board), "disk full");
        assert_eq!(board.latest_event(), Some(spectating));
    }

    #[test]
    fn retained_estimates_and_current_estimated_frames_are_labelled_in_status() {
        let now = Instant::now();
        let mut output = Output::default();
        let mut board = Board::new(None);
        let estimated = Event {
            estimated: true,
            ..event(1, 1, Phase::Capturing)
        };
        feed(&mut output, &mut board, wire(estimated).as_bytes(), now);
        assert_eq!(
            output.message(&board),
            text::qualify(text::phase(estimated), true)
        );
        observe(&mut board, estimated, 3.0, 23.0, now);
        let spectating = event(2, 0, Phase::Spectating);
        feed(&mut output, &mut board, wire(spectating).as_bytes(), now);
        assert_eq!(
            output.message(&board),
            text::qualify(text::phase(spectating), true)
        );
        // Trusted data can beat its status line to the board.
        let trusted = event(3, 2, Phase::Capturing);
        observe(&mut board, trusted, 1.0, 14.0, now);
        assert_eq!(output.message(&board), text::phase(trusted));
    }

    #[test]
    fn disconnect_notices_fence_only_their_worker_not_progress_or_the_next_stream() {
        let now = Instant::now();
        for notice in [
            "Waiting for the official Windows client.",
            "Multiple game clients detected; not selecting one.",
            "Client or data layout unsupported; waiting for a different process.",
            "Waiting for the authorized read-only worker.",
        ] {
            for next_file_first in [false, true] {
                let mut output = Output::default();
                let mut board = Board::new(None);
                let first = event(1, 8, Phase::Capturing);
                let next = Event {
                    stream_id: 2,
                    ..event(1, 1, Phase::Capturing)
                };
                feed(&mut output, &mut board, wire(first).as_bytes(), now);
                observe(&mut board, first, 1.0, 30.0, now);
                feed(&mut output, &mut board, b"Recording to file.jsonl\n", now);
                assert_eq!(output.message(&board), text::phase(first));
                assert!(board.placement().is_some());
                if next_file_first {
                    observe(&mut board, next, 1.0, 3.0, now);
                }
                feed(
                    &mut output,
                    &mut board,
                    format!("{notice}\n").as_bytes(),
                    now,
                );
                if !next_file_first {
                    assert!(board.placement().is_none());
                    observe(&mut board, event(2, 8, Phase::Capturing), 2.0, 42.0, now);
                    assert_eq!(board.rows()[0].damage, 42.0);
                    assert!(board.placement().is_none());
                    assert_eq!(output.message(&board), text::collector_line(notice));
                    observe(&mut board, next, 1.0, 3.0, now);
                }
                assert_eq!(output.message(&board), text::phase(next));
                assert_eq!(board.rows()[0].damage, 3.0);
                assert!(board.placement().is_some());
            }
        }
    }

    #[test]
    fn eof_preserves_an_unterminated_human_error_but_never_shows_wire_fragments() {
        let now = Instant::now();
        for last in ["disk full", ""] {
            let mut output = Output::default();
            let mut board = Board::new(None);
            let active = event(1, 1, Phase::Capturing);
            feed(&mut output, &mut board, wire(active).as_bytes(), now);
            observe(&mut board, active, 1.0, 22.0, now);
            let partial = if last.is_empty() {
                format!("{EVENT_PREFIX}{{\"stream_id\":")
            } else {
                last.to_owned()
            };
            feed(&mut output, &mut board, partial.as_bytes(), now);
            output.finish(&mut board, now);
            assert!(board.placement().is_none());
            if last.is_empty() {
                assert!(!output.message(&board).contains(EVENT_PREFIX));
            } else {
                assert_eq!(output.message(&board), last);
            }
        }
    }
}
