//! Reconciles one collector child's status and snapshot pipes. Both identify the same polls
//! by `(stream_id, sequence)`. Rows are cumulative snapshots, never deltas.
use crate::protocol::{
    CameraKey, CameraPose, Event, MAX_SAMPLE_GAP_SECONDS, Phase, SCHEMA_VERSION, board_key,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const MULTIPLE_GAMES: &str = "Multiple game clients detected; not selecting one.";

/// Preferred span of game time behind a recent DPS or HPS figure.
pub const WINDOW: f64 = 5.0;
/// Game time kept for the curve: its longest span plus the span behind its oldest rate.
const HISTORY: f64 = 600.0 + WINDOW;

/// Cumulative damage and healing for one deployed operator instance, identified by `(player_index,
/// card_uid)`. Optional in JSONL v5; emitted only by instance-aware collectors.
#[derive(Clone, Deserialize)]
pub(crate) struct OperatorInstance {
    pub key: String,
    pub card_uid: u32,
    pub player_index: u32,
    #[serde(flatten)]
    counters: Counters,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Entry {
    schema_version: u32,
    stream_id: u64,
    sequence: u64,
    round_marker: u64,
    game_seconds: f64,
    ended: bool,
    counters_carried_forward: bool,
    estimated: bool,
    #[serde(default)]
    local_seat: Option<u32>,
    operators: BTreeMap<String, Counters>,
    #[serde(default)]
    instances: Vec<OperatorInstance>,
    #[serde(default)]
    board: Option<Placement>,
}

/// The battle map and the tiles deployed operators stand on. An external collector can include
/// other seats' operators.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub level: String,
    pub width: u32,
    pub height: u32,
    pub units: Vec<UnitTile>,
    /// This frame's camera, from a collector that does not publish to the camera link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraPose>,
}

/// An operator's tile: `col` from the left and `row` from the top, and its height type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnitTile {
    pub key: String,
    pub col: u32,
    pub row: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_index: Option<u32>,
}

impl UnitTile {
    /// Whether the aggregated counters, which are the local player's, include this operator.
    /// A tile that names its seat needs a known local seat to match.
    pub fn is_local(&self, local_seat: Option<u32>) -> bool {
        self.player_index
            .is_none_or(|seat| local_seat == Some(seat))
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
struct Counters {
    physical: f64,
    arts: f64,
    true_damage: f64,
    elemental: f64,
    healing: f64,
}

impl Counters {
    fn damage(self) -> f64 {
        self.physical + self.arts + self.true_damage + self.elemental
    }
}

impl Entry {
    // Validate the whole cumulative table before it changes the board's high-water marks.
    // Dropping a bad row only on the GUI wire would make totals and shares disagree.
    fn valid_counters(&self) -> bool {
        if !(1..=128).contains(&self.operators.len())
            || self.game_seconds < 0.0
            || !self.game_seconds.is_finite()
            || self.counters_carried_forward && !self.ended
            || self.local_seat.is_some_and(|seat| seat == 0)
            || self.instances.len() > 256
        {
            return false;
        }
        let valid_parts = |c: Counters| {
            [c.physical, c.arts, c.true_damage, c.elemental, c.healing]
                .into_iter()
                .all(|n| n.is_finite() && n >= 0.0)
        };
        let (mut damage, mut healing) = (0.0, 0.0);
        for (key, c) in &self.operators {
            if !key.starts_with("char_") || key.len() > 256 || !valid_parts(*c) {
                return false;
            }
            damage += c.damage();
            healing += c.healing;
        }
        if !damage.is_finite() || !healing.is_finite() {
            return false;
        }
        if !self.instances.is_empty() {
            let mut seen = BTreeSet::new();
            let (mut inst_damage, mut inst_healing) = (0.0, 0.0);
            for inst in &self.instances {
                if !inst.key.starts_with("char_")
                    || inst.key.len() > 256
                    || inst.card_uid == 0
                    || inst.player_index == 0
                    || !seen.insert((inst.player_index, inst.card_uid))
                    || !valid_parts(inst.counters)
                {
                    return false;
                }
                inst_damage += inst.counters.damage();
                inst_healing += inst.counters.healing;
            }
            if !inst_damage.is_finite() || !inst_healing.is_finite() {
                return false;
            }
        }
        true
    }
}

impl Placement {
    fn valid(&self) -> bool {
        !self.level.is_empty()
            && self.level.len() <= 256
            && (1..=256).contains(&self.width)
            && (1..=256).contains(&self.height)
            && self.units.len() <= 128
            && self.units.iter().all(|unit| {
                unit.key.starts_with("char_")
                    && unit.key.len() <= 110
                    && unit.col < self.width
                    && unit.row < self.height
                    && unit.height <= 1
                    && unit.card_uid.is_none_or(|uid| uid > 0)
                    && unit.player_index.is_none_or(|seat| seat > 0)
            })
    }
}

pub struct Row {
    /// The operator's key, such as `char_143_ghost`.
    pub key: String,
    /// Deployed instance card UID when reported by an instance-aware collector.
    pub card_uid: Option<u32>,
    /// 1-based copy slot (`#1`, `#2`, ...) when an operator has multiple local instances.
    pub instance_index: Option<usize>,
    pub estimated: bool,
    pub damage: f64,
    /// Of the round's damage by all operators.
    pub share: f64,
    pub average_dps: Option<f64>,
    pub dps: Option<f64>,
    pub healing: f64,
    /// Of the round's healing by all operators.
    pub healing_share: f64,
    pub average_hps: Option<f64>,
    pub hps: Option<f64>,
    pub physical: f64,
    pub arts: f64,
    pub true_damage: f64,
    pub elemental: f64,
}

pub type Totals = BTreeMap<String, f64>;
pub type InstanceId = (u32, u32);
pub type InstanceTotals = BTreeMap<InstanceId, f64>;

/// One line of the round: cumulative damage and healing per operator at a game time.
#[derive(Clone, Default)]
pub struct Sample {
    pub(crate) sequence: u64,
    pub(crate) estimated: bool,
    pub(crate) carried: bool,
    pub seconds: f64,
    pub damage: Totals,
    pub healing: Totals,
    pub instance_damage: InstanceTotals,
    pub instance_healing: InstanceTotals,
}

/// Walk the window once per series instead of rescanning five seconds of
/// high-frequency history at every plotted point. Include the nearest baseline
/// at least five game seconds before the first requested point if available.
pub fn rates<'a>(
    samples: &'a VecDeque<Sample>,
    first: usize,
    key: Option<&'a str>,
    healing: bool,
) -> impl Iterator<Item = (f64, Option<f64>)> + 'a {
    let values: fn(&Sample) -> &Totals = if healing {
        |s| &s.healing
    } else {
        |s| &s.damage
    };
    let value = move |s: &Sample| match key {
        Some(id) => values(s).get(id).copied(),
        None if !values(s).is_empty() => Some(values(s).values().sum::<f64>()),
        None => None,
    };
    let cutoff = samples[first].seconds;
    let start = samples
        .partition_point(|s| cutoff - s.seconds >= WINDOW)
        .saturating_sub(1);
    let mut base = start;
    (start..samples.len())
        .map(move |at| {
            let now = &samples[at];
            if now.carried || key.is_some_and(|id| !values(now).contains_key(id)) {
                base = at + 1;
                return (now.seconds, None);
            }
            if at > base {
                let prev = &samples[at - 1];
                if !(0.0..=MAX_SAMPLE_GAP_SECONDS).contains(&(now.seconds - prev.seconds))
                    || key.is_none() && !values(prev).keys().eq(values(now).keys())
                {
                    base = at;
                }
            }
            while base < at && now.seconds - samples[base + 1].seconds >= WINDOW {
                base += 1;
            }
            let span = now.seconds - samples[base].seconds;
            let rate = if at >= first && span >= 1.0 {
                value(now)
                    .zip(value(&samples[base]))
                    .and_then(|(end, start)| (end >= start).then_some((end - start) / span))
            } else {
                None
            };
            (now.seconds, rate)
        })
        .skip(first - start)
}

fn rate_for(
    samples: &VecDeque<Sample>,
    at: usize,
    key: Option<&str>,
    healing: bool,
) -> Option<f64> {
    rates(samples, at, key, healing).next()?.1
}

fn instance_rate_for(
    samples: &VecDeque<Sample>,
    at: usize,
    id: InstanceId,
    healing: bool,
) -> Option<f64> {
    let values: fn(&Sample) -> &InstanceTotals = if healing {
        |s| &s.instance_healing
    } else {
        |s| &s.instance_damage
    };
    let cutoff = samples[at].seconds;
    let start = samples
        .partition_point(|s| cutoff - s.seconds >= WINDOW)
        .saturating_sub(1);
    let mut base = start;
    let mut rate = None;
    for idx in start..=at {
        let now = &samples[idx];
        if now.carried || !values(now).contains_key(&id) {
            base = idx + 1;
            rate = None;
            continue;
        }
        if idx > base {
            let prev = &samples[idx - 1];
            if !(0.0..=MAX_SAMPLE_GAP_SECONDS).contains(&(now.seconds - prev.seconds)) {
                base = idx;
            }
        }
        while base < idx && now.seconds - samples[base + 1].seconds >= WINDOW {
            base += 1;
        }
        let span = now.seconds - samples[base].seconds;
        if idx == at && span >= 1.0 {
            rate = values(now)
                .get(&id)
                .zip(values(&samples[base]).get(&id))
                .and_then(|(&end, &begin)| (end >= begin).then_some((end - begin) / span));
        }
    }
    rate
}

/// An operator's counter in `totals`; one without a counter has 0.
pub fn total(totals: &Totals, key: &str) -> f64 {
    totals.get(key).copied().unwrap_or(0.0)
}

/// Sequence numbers and round markers both restart when the collector opens a new stream.
type Position = (u64, u64);

trait EventExt {
    fn position(self) -> Position;
    fn local_round(self) -> Option<(u64, u64)>;
}

impl EventExt for Event {
    fn position(self) -> Position {
        (self.stream_id, self.sequence)
    }

    fn local_round(self) -> Option<(u64, u64)> {
        (self.round_marker != 0).then_some((self.stream_id, self.round_marker))
    }
}

#[derive(Clone)]
struct Retention {
    from: Position,
    since: Instant,
    expired: bool,
}

// Status events can announce the next round before the snapshot pipe delivers
// the preceding round's last line. Markers without rows cost no history slots.
#[derive(Clone)]
struct PriorRound {
    id: Position,
    number: u64,
    before: Position,
}

/// A local status transition waiting for the last earlier capturing row on stdout.
#[derive(Clone)]
struct PendingEvent {
    through: Position,
    event: Event,
    received: Instant,
}

type Endpoint = (Entry, Option<f64>);

#[derive(Clone)]
struct PendingRound {
    number: u64,
    // Preserve the measured replacement of the last visible tick even if
    // a later settlement arrives in the very same poll.
    correction: Option<Endpoint>,
    latest: Endpoint,
}

/// One Board belongs to one collector process. A local round, the latest
/// lifecycle state and the latest snapshot have independent high-water marks: a later nonlocal
/// status can retire labels without rejecting an earlier, still unread settlement correction.
#[derive(Clone)]
pub struct Board {
    // The GUI numbers rounds across worker restarts. The on-disk marker is per stream.
    display_round: u64,
    rate_segment: u64,
    observed_at_ms: Option<f64>,
    local_seat: Option<u32>,
    latest_breakdown: BTreeMap<String, Counters>,
    latest_instances: BTreeMap<InstanceId, OperatorInstance>,
    ended: bool,
    frozen: bool,
    delayed: bool,
    round: Option<(u64, u64)>,
    latest: Option<(Event, Instant)>,
    pending_events: VecDeque<PendingEvent>,
    // Last row guaranteed by a transition out of Capturing, even if nonlocal
    // phases intervene before the next marker.
    captured_through: Position,
    last_record: Position,
    archive_only: bool,
    unpublished: bool,
    // A replacement of the GUI's last live measurement must reach its peak
    // checkpoint even when snapshots and round markers arrive out of order.
    published_tick: Option<(u64, f64)>,
    prior: VecDeque<PriorRound>,
    pending: VecDeque<PendingRound>,
    visible_from: Position,
    /// Minimum snapshot position required for live rates and active status.
    fresh_from: Position,
    samples: VecDeque<Sample>,
    // One palette per metric for this overlay session. Missing from a wave
    // does not mean sold, so never recycle an operator's index on a round change.
    pub(crate) chart_colors: [BTreeMap<String, usize>; 2],
    placement: Option<(CameraKey, Placement)>,
    keep: Option<Duration>,
    retention: Option<Retention>,
}

/// Tolerance for reconciling per-instance hook totals against `BattleStats` aggregates
/// (accounts for minor float/integer rounding without accepting incomplete or stale tables).
fn instances_match_aggregate(instance_sum: f64, aggregate: f64) -> bool {
    const ABS_TOL: f64 = 1.0;
    const REL_TOL: f64 = 0.02;
    (instance_sum - aggregate).abs() <= ABS_TOL.max(aggregate.abs() * REL_TOL)
}

fn observed_ms() -> Option<f64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_millis() as f64)
}

impl Board {
    pub fn new(keep: Option<Duration>) -> Self {
        Self {
            display_round: 0,
            rate_segment: 0,
            observed_at_ms: None,
            local_seat: None,
            latest_breakdown: BTreeMap::new(),
            latest_instances: BTreeMap::new(),
            ended: false,
            frozen: false,
            delayed: false,
            round: None,
            latest: None,
            pending_events: VecDeque::new(),
            captured_through: (0, 0),
            last_record: (0, 0),
            archive_only: false,
            unpublished: false,
            published_tick: None,
            prior: VecDeque::new(),
            pending: VecDeque::new(),
            visible_from: (0, 0),
            fresh_from: (0, 0),
            samples: VecDeque::new(),
            chart_colors: Default::default(),
            placement: None,
            keep,
            retention: None,
        }
    }

    /// Retires any unpublished observation of the active round into the pending archive queue
    /// before replacing the collector process, matching normal round-rollover archival (even
    /// when the display is paused on an unsettled round).
    pub fn retire_for_switch(&mut self) {
        if let Some(id) = self.round
            && let Some(endpoint) = self.endpoint(id)
        {
            self.queue_endpoint(self.display_round, endpoint);
            self.unpublished = false;
        }
    }

    /// Starts a fresh board for a replacement collector process (such as an automatic fallback),
    /// isolating per-process stream/sequence/round watermarks and displayed rows while keeping
    /// GUI round numbering monotonic, chart colors consistent, and rate segments separated.
    pub fn next_collector(&mut self) -> Self {
        let mut next = Self::new(self.keep);
        next.display_round = self.display_round;
        next.rate_segment = self.rate_segment.saturating_add(1);
        next.chart_colors = std::mem::take(&mut self.chart_colors);
        next
    }

    /// A minute of a made-up battle, shown in edit mode while there is no real one.
    pub fn sample() -> Self {
        const OPERATORS: [(&str, f64, f64); 5] = [
            ("char_1012_skadi2", 2400.0, 60.0),
            ("char_103_angel", 1900.0, 0.0),
            ("char_172_svrash", 1300.0, 0.0),
            ("char_017_huang", 900.0, 0.0),
            ("char_128_plosis", 0.0, 750.0),
        ];
        let mut board = Self::new(None);
        for step in 0..=120 {
            let seconds = f64::from(step) / 2.0;
            // Cumulative, so never decreasing: the rate swings between 0.5 and 1.5 times `rate`.
            let counter = |rate: f64, phase: f64| {
                rate * (seconds + 3.5 * ((seconds / 7.0 + phase).sin() - phase.sin()))
            };
            let (mut damage, mut healing) = (Totals::new(), Totals::new());
            for (index, (key, dps, hps)) in OPERATORS.into_iter().enumerate() {
                damage.insert(key.into(), counter(dps, index as f64));
                healing.insert(key.into(), counter(hps, index as f64 + 0.5));
            }
            board.push(Sample {
                sequence: step as u64 + 1,
                estimated: false,
                carried: false,
                seconds,
                damage,
                healing,
                ..Default::default()
            });
        }
        board
    }

    /// Also applies to a battle that ended already, counting from when it ended.
    pub fn set_keep(&mut self, keep: Option<Duration>) {
        self.keep = keep;
    }

    pub(crate) fn observe(&mut self, entry: Entry, now: Instant) {
        let position = (entry.stream_id, entry.sequence);
        let round = (entry.stream_id, entry.round_marker);
        if entry.schema_version != SCHEMA_VERSION
            || entry.round_marker == 0
            || entry.sequence == 0
            || position <= self.last_record
            || !entry.valid_counters()
        {
            return;
        }
        // This ordered row also proves that no earlier stdout row is left to deliver.
        self.advance_events((entry.stream_id, entry.sequence - 1));
        if self.round.is_some_and(|current| round < current) {
            // Never roll back the visible board, its clock or its retention timer.
            if let Some(prior) = self.prior.iter().find(|r| r.id == round)
                && position < prior.before
            {
                self.last_record = position;
                self.queue_endpoint(prior.number, (entry, observed_ms()));
            }
            return;
        }
        if self.round == Some(round) && position < self.visible_from {
            self.last_record = position;
            return;
        }
        // A snapshot is itself evidence of a local frame, even before its stderr event arrives.
        let phase = if entry.ended {
            Phase::Settling
        } else {
            Phase::Capturing
        };
        self.apply_event(
            Event {
                stream_id: entry.stream_id,
                sequence: entry.sequence,
                round_marker: entry.round_marker,
                phase,
                estimated: entry.estimated,
            },
            now,
        );
        self.last_record = position;
        // The status pipe can announce this poll before its first complete snapshot.
        if let Some((event, received)) = &mut self.latest
            && event.position() == position
        {
            *received = now;
        }
        if self.retention.as_ref().is_some_and(|hold| hold.expired) {
            // A late file correction belongs to history. It must not restart the widget.
            if let Some(group) = self.prior.back().filter(|g| g.id == round) {
                self.queue_endpoint(group.number, (entry, observed_ms()));
            }
            return;
        }
        // A fresh visible row supersedes the hidden endpoint of this very same
        // marker. Do not discard other retired rounds or a late archive-only correction.
        if self.prior.back().is_some_and(|prior| prior.id == round) {
            self.prior.pop_back();
            if self
                .pending
                .back()
                .is_some_and(|group| group.number == self.display_round && !group.latest.0.ended)
            {
                self.pending.pop_back();
            }
        }
        // Save the replacement of a published tick before the clock advances.
        // A poll can include more live rows between that correction and settlement.
        if self.unpublished
            && let Some(last) = self.samples.back()
            && !last.carried
            && ((self.ended && entry.ended)
                || self.published_tick == Some((self.display_round, last.seconds))
                    && (entry.counters_carried_forward || entry.game_seconds != last.seconds))
            && let Some(endpoint) = self.endpoint(round)
        {
            self.queue_endpoint(self.display_round, endpoint);
        }
        // A gap may be an interruption whose status is
        // still in the pipe. A carried total is not a baseline for a correction.
        if self.delayed
            || self.samples.back().is_some_and(|last| {
                last.carried
                    || last.sequence + 1 != entry.sequence
                    || last.estimated != entry.estimated
                    || !(0.0..=MAX_SAMPLE_GAP_SECONDS)
                        .contains(&(entry.game_seconds - last.seconds))
            })
        {
            self.clear_samples();
        }
        let (mut damage, mut healing) = (Totals::new(), Totals::new());
        let (mut instance_damage, mut instance_healing) =
            (InstanceTotals::new(), InstanceTotals::new());
        self.unpublished = true;
        self.ended = entry.ended;
        self.observed_at_ms = observed_ms();
        self.local_seat = entry.local_seat;
        self.latest_breakdown = entry.operators;
        self.latest_instances.clear();
        for (key, c) in &self.latest_breakdown {
            damage.insert(key.clone(), c.damage());
            healing.insert(key.clone(), c.healing);
        }
        for inst in entry.instances {
            let id = (inst.player_index, inst.card_uid);
            instance_damage.insert(id, inst.counters.damage());
            instance_healing.insert(id, inst.counters.healing);
            self.latest_instances.insert(id, inst);
        }
        self.placement = entry
            .board
            .filter(|board| {
                phase == Phase::Capturing
                    && self.pending_events.is_empty()
                    && board.valid()
                    && self.latest_event().is_some_and(|event| {
                        event.phase == Phase::Capturing && event.position() == position
                    })
            })
            .map(|placement| {
                let key = CameraKey {
                    stream_id: entry.stream_id,
                    round_marker: entry.round_marker,
                    board: board_key(
                        &placement.level,
                        placement.width,
                        placement.height,
                        placement
                            .units
                            .iter()
                            .filter(|u| u.is_local(entry.local_seat))
                            .map(|u| (u.key.as_str(), u.col, u.row, u.height)),
                    ),
                };
                (key, placement)
            });
        self.push(Sample {
            sequence: entry.sequence,
            estimated: entry.estimated,
            carried: entry.counters_carried_forward,
            seconds: entry.game_seconds,
            damage,
            healing,
            instance_damage,
            instance_healing,
        });
    }

    fn clear_samples(&mut self) {
        self.delayed = false;
        self.unpublished = false;
        self.samples.clear();
        self.observed_at_ms = None;
        self.local_seat = None;
        self.latest_breakdown.clear();
        self.latest_instances.clear();
        self.ended = false;
        self.rate_segment = self.rate_segment.saturating_add(1);
    }

    pub(crate) fn push(&mut self, sample: Sample) {
        let now = sample.seconds;
        for (colors, totals) in self
            .chart_colors
            .iter_mut()
            .zip([&sample.damage, &sample.healing])
        {
            // Totals is a BTreeMap: simultaneous newcomers get colors in ID order.
            for (key, &value) in totals {
                if value > 0.0 && !colors.contains_key(key) {
                    colors.insert(key.clone(), colors.len());
                }
            }
        }
        // A carried end is a label, not a replacement for a real point at this time.
        if self
            .samples
            .back()
            .is_some_and(|last| last.seconds == now && (!sample.carried || last.carried))
        {
            self.samples.pop_back();
        }
        self.samples.push_back(sample);
        // Keep the newest sample at least HISTORY old as the oldest rate's baseline.
        while self.samples.len() > 2 && now - self.samples[1].seconds >= HISTORY {
            self.samples.pop_front();
        }
    }

    fn endpoint(&self, id: Position) -> Option<Endpoint> {
        let last = self.samples.back().filter(|_| self.unpublished)?;
        Some((
            Entry {
                schema_version: SCHEMA_VERSION,
                stream_id: id.0,
                sequence: last.sequence,
                round_marker: id.1,
                game_seconds: last.seconds,
                ended: self.ended,
                counters_carried_forward: last.carried,
                estimated: last.estimated,
                local_seat: self.local_seat,
                operators: self.latest_breakdown.clone(),
                instances: self.latest_instances.values().cloned().collect(),
                board: None,
            },
            self.observed_at_ms,
        ))
    }

    fn queue_endpoint(&mut self, number: u64, mut endpoint: Endpoint) {
        endpoint.0.board = None;
        if let Some(group) = self
            .pending
            .back_mut()
            .filter(|group| group.number == number)
        {
            let earlier = std::mem::replace(&mut group.latest, endpoint);
            if group.correction.is_none()
                && (earlier.0.ended
                    || self.published_tick == Some((number, earlier.0.game_seconds)))
                && !earlier.0.counters_carried_forward
                && (group.latest.0.counters_carried_forward
                    || earlier.0.game_seconds != group.latest.0.game_seconds)
            {
                group.correction = Some(earlier);
            }
            return;
        }
        self.pending.push_back(PendingRound {
            number,
            correction: None,
            latest: endpoint,
        });
        if self.pending.len() > 19 {
            self.pending.pop_front();
        }
    }

    fn retire(&mut self, id: Position, before: Position) {
        if let Some(endpoint) = self.endpoint(id) {
            self.queue_endpoint(self.display_round, endpoint);
        }
        self.unpublished = false;
        if let Some(group) = self.prior.back_mut().filter(|g| g.id == id) {
            group.before = before;
            return;
        }
        self.prior.push_back(PriorRound {
            id,
            number: self.display_round,
            before,
        });
        // Bound metadata even if an entire stream of markers arrives without a file.
        if self.prior.len() > 1024 {
            self.prior.pop_front();
        }
    }

    /// A paused display may be stopped without Resume. Forward completed groups
    /// immediately, leaving an unfinished observation available for retirement.
    pub fn take_paused(&mut self) -> Vec<Self> {
        let unfinished = self.unpublished && !self.ended;
        if self.ended
            && let Some(endpoint) = self.round.and_then(|id| self.endpoint(id))
        {
            self.queue_endpoint(self.display_round, endpoint);
        }
        self.unpublished = unfinished;
        self.drain_pending()
    }

    /// Only snapshot progress can close a marker's window for late rows.
    pub fn take_prior(&mut self) -> Vec<Self> {
        if self.unpublished && !self.ended {
            self.published_tick = self.seconds().map(|seconds| (self.display_round, seconds));
        }
        self.unpublished = false;
        self.drain_pending()
    }

    fn drain_pending(&mut self) -> Vec<Self> {
        self.prior.retain(|prior| self.last_record < prior.before);
        let mut results = Vec::new();
        for group in self.pending.drain(..) {
            for (entry, observed) in group.correction.into_iter().chain([group.latest]) {
                let mut result = Self::new(None);
                result.observe(entry, Instant::now());
                result.archive_only = true;
                result.placement = None;
                result.observed_at_ms = observed;
                result.display_round = group.number;
                results.push(result);
            }
        }
        results
    }

    /// Only stdout can retire the rate window for an unread capturing row. During
    /// capture each sequence has a row; other phases can consume numbers without one.
    pub fn follow(&mut self, event: Event, now: Instant) {
        if event.sequence == 0 {
            return;
        }
        let pending = self.pending_events.back();
        if pending.is_some_and(|p| event.position() <= p.event.position()) {
            return;
        }
        let previous = self
            .latest_event()
            .into_iter()
            .chain(pending.map(|p| p.event))
            .max_by_key(|e| e.position());
        if event.sequence != u64::MAX
            && let Some(previous) = previous
            && previous.stream_id == event.stream_id
            && previous.sequence < event.sequence
            && previous.phase == Phase::Capturing
        {
            self.captured_through = (event.stream_id, event.sequence - 1);
        }
        if let Some(round) = event.local_round()
            && self.captured_through.0 == event.stream_id
            && self.last_record < self.captured_through
            && (pending.is_some() || self.round != Some(round) || event.phase == Phase::Settling)
        {
            self.placement = None;
            if pending.is_none() && self.round != Some(round) {
                // A direct rollover has no settlement to fence the old rates.
                self.fresh_from = self.fresh_from.max(event.position());
            }
            self.pending_events.push_back(PendingEvent {
                through: self.captured_through,
                event,
                received: now,
            });
            return;
        }
        // Neither a nonlocal phase nor stderr EOF proves stdout has drained.
        if pending.is_some_and(|p| p.event.stream_id != event.stream_id) {
            self.advance_events(event.position());
        }
        self.apply_event(event, now);
    }

    /// Called after publishing a batch, not before the last live row's GUI snapshot.
    pub fn finish_observations(&mut self) -> bool {
        self.advance_events(self.last_record)
    }

    fn advance_events(&mut self, through: Position) -> bool {
        let mut advanced = false;
        while self
            .pending_events
            .front()
            .is_some_and(|p| p.through <= through)
        {
            let pending = self.pending_events.pop_front().unwrap();
            self.apply_event(pending.event, pending.received);
            advanced = true;
        }
        advanced
    }

    /// Marker-zero PRELOAD/BEGIN is not proof of another local round.
    fn apply_event(&mut self, event: Event, now: Instant) {
        let position = event.position();
        let mut new_round = false;
        if let Some(round) = event.local_round() {
            if self.round.is_some_and(|current| round < current) {
                return;
            }
            if self.round != Some(round) {
                if let Some(previous) = self.round {
                    self.retire(previous, position);
                }
                self.clear_samples();
                self.placement = None;
                self.display_round = round.1.max(self.display_round.saturating_add(1));
                self.round = Some(round);
                new_round = true;
            }
        }

        let active =
            event.round_marker != 0 && matches!(event.phase, Phase::Starting | Phase::Capturing);
        // Capturing is also emitted on a change of attribution within the same round.
        // Until that row arrives, the totals belong to the previous observation.
        if event.round_marker == 0 || active {
            self.fresh_from = self.fresh_from.max(position);
        }
        if let Some((latest, received)) = self.latest
            && position <= latest.position()
        {
            // If a start event was missed, a belated local frame can still establish that
            // the current retention interval belongs to a later battle, not the earlier hold.
            if (active || new_round)
                && self
                    .retention
                    .as_ref()
                    .is_some_and(|hold| hold.from < position && position < latest.position())
            {
                let paused_while_active =
                    active && matches!(latest.phase, Phase::Paused | Phase::Rechecking);
                self.retention = (!paused_while_active).then_some(Retention {
                    from: latest.position(),
                    since: received,
                    expired: false,
                });
            }
            return;
        }
        self.latest = Some((event, now));
        self.placement = None;
        if active {
            if !new_round && self.retention.as_ref().is_some_and(|hold| hold.expired) {
                // Reopening this marker requires fresh rows; never resurrect a pre-gap row
                // still buffered in the pipe after the resumption event.
                self.visible_from = position;
            }
            self.retention = None;
        } else if new_round
            || self.retention.is_none() && !matches!(event.phase, Phase::Paused | Phase::Rechecking)
        {
            self.retention = Some(Retention {
                from: position,
                since: now,
                expired: false,
            });
        }
    }

    /// Discovery notices have no poll sequence. Once a worker is gone no poll in *that
    /// stream* can reactivate labels; its buffered JSON rows can still correct the held result.
    pub fn disconnect(&mut self, stream_id: u64, now: Instant) {
        self.follow(
            Event {
                stream_id,
                sequence: u64::MAX,
                round_marker: 0,
                phase: Phase::Loading,
                estimated: false,
            },
            now,
        );
    }

    pub fn latest_event(&self) -> Option<Event> {
        self.latest.map(|(event, _)| event)
    }

    /// Whether the totals actually shown (possibly retained from before a gap) are estimates.
    pub fn estimated(&self) -> bool {
        self.samples.back().is_some_and(|sample| sample.estimated)
    }

    /// A correction does not extend the retention deadline. Expiry hides values, not the
    /// round's identity: the same marker can legitimately resume with a newer local frame.
    pub fn expire(&mut self, now: Instant) -> bool {
        if let (Some(hold), Some(keep)) = (&mut self.retention, self.keep)
            && !hold.expired
            && now.duration_since(hold.since) >= keep
        {
            hold.expired = true;
            if let Some(id) = self.round {
                self.retire(id, (u64::MAX, u64::MAX));
            }
            self.clear_samples();
            self.placement = None;
            return true;
        }
        false
    }

    /// Display pause freezes the totals. The original board continues consuming events.
    pub fn freeze(&self) -> Self {
        let mut copy = self.clone();
        copy.frozen = true;
        copy.placement = None;
        copy
    }

    fn stale_at(&self) -> Option<Instant> {
        let (event, received) = self.latest?;
        (!self.ended && !self.delayed && !self.is_empty() && event.phase == Phase::Capturing)
            .then(|| received + Duration::from_secs(3))
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let expiry = self
            .retention
            .as_ref()
            .filter(|hold| !hold.expired)
            .zip(self.keep)
            .map(|(hold, keep)| hold.since + keep);
        self.stale_at().into_iter().chain(expiry).min()
    }

    /// Retain measured totals until the first fresh row starts a new rate window.
    pub fn check_freshness(&mut self, now: Instant, read_failed: bool) -> bool {
        let silent = self.stale_at().is_some_and(|due| now >= due);
        // A phase announcement may precede its row. An explicit read
        // failure breaks continuity even while waiting for settlement.
        if silent || (read_failed && !self.delayed && !self.is_empty()) {
            self.delayed = true;
            self.placement = None;
            return true;
        }
        false
    }

    fn active(&self) -> bool {
        !self.delayed
            && self.latest_event().is_some_and(|e| {
                e.phase == Phase::Capturing && e.local_round() == self.round && e.round_marker != 0
            })
            && !self.ended
            && self.last_record >= self.fresh_from
    }

    pub fn live_phase(&self, has_game: bool) -> &'static str {
        let Some(event) = self.latest_event() else {
            return if has_game {
                "waitingBattle"
            } else {
                "waitingGame"
            };
        };
        match event.phase {
            Phase::Spectating => "spectating",
            Phase::Uncertain => "uncertain",
            Phase::Paused => "battlePaused",
            Phase::Rechecking => "syncing",
            Phase::Starting => "waitingDamage",
            Phase::Capturing if self.delayed => "delayed",
            Phase::Capturing if self.active() && !self.is_empty() => "live",
            Phase::Capturing => "waitingDamage",
            Phase::Settling if event.round_marker != 0 && self.ended && !self.is_empty() => "ended",
            Phase::Settling
            | Phase::Preparing
            | Phase::Waiting
            | Phase::Loading
            | Phase::Restarting => "waitingBattle",
        }
    }

    pub fn is_empty(&self) -> bool {
        self.samples.back().is_none_or(|s| s.damage.is_empty())
    }

    pub fn local_seat(&self) -> Option<u32> {
        self.local_seat
    }

    /// Deployed operators whose figures the aggregated rows contain.
    fn local_units(&self) -> impl Iterator<Item = &UnitTile> {
        self.placement()
            .into_iter()
            .flat_map(|placement| &placement.units)
            .filter(|unit| unit.is_local(self.local_seat))
    }

    /// The board to show next to the aggregated rows: without other seats or the camera.
    fn local_placement(&self) -> Option<Placement> {
        let placement = self.placement()?;
        Some(Placement {
            level: placement.level.clone(),
            width: placement.width,
            height: placement.height,
            units: self.local_units().cloned().collect(),
            camera: None,
        })
    }

    /// How many copies of an operator share its aggregated row.
    pub fn unit_copies(&self, key: &str) -> usize {
        self.local_units().filter(|unit| unit.key == key).count()
    }

    pub fn total_damage(&self) -> f64 {
        self.samples
            .back()
            .map_or(0.0, |sample| sample.damage.values().sum())
    }

    pub fn total_healing(&self) -> f64 {
        self.samples
            .back()
            .map_or(0.0, |sample| sample.healing.values().sum())
    }

    fn measured_seconds(&self) -> Option<f64> {
        let last = self.samples.back()?;
        (!last.carried && last.seconds > 0.0).then_some(last.seconds)
    }

    pub fn average_dps(&self) -> Option<f64> {
        let seconds = self.measured_seconds()?;
        Some((self.total_damage() / seconds).max(0.0))
    }

    fn recent_rate(&self, key: Option<&str>, healing: bool) -> Option<f64> {
        if self.delayed || self.frozen || self.last_record < self.fresh_from {
            return None;
        }
        let at = self.samples.len().checked_sub(1)?;
        rate_for(&self.samples, at, key, healing)
    }

    pub fn recent_dps(&self) -> Option<f64> {
        self.recent_rate(None, false)
    }

    pub fn average_hps(&self) -> Option<f64> {
        let seconds = self.measured_seconds()?;
        Some((self.total_healing() / seconds).max(0.0))
    }

    pub fn recent_hps(&self) -> Option<f64> {
        self.recent_rate(None, true)
    }

    /// Only fresh tiles from a currently recording local frame may be projected onto the game.
    pub fn placement(&self) -> Option<&Placement> {
        self.keyed_placement().map(|(_, placement)| placement)
    }

    pub fn keyed_placement(&self) -> Option<&(CameraKey, Placement)> {
        self.placement.as_ref()
    }

    pub fn seconds(&self) -> Option<f64> {
        self.samples.back().map(|sample| sample.seconds)
    }

    /// The round's lines, oldest first.
    pub fn samples(&self) -> &VecDeque<Sample> {
        &self.samples
    }

    /// Operators of the current round, highest damage first.
    pub fn rows(&self) -> Vec<Row> {
        let Some(last) = self.samples.back() else {
            return Vec::new();
        };
        let seconds = self.measured_seconds();
        let sum_damage: f64 = last.damage.values().sum();
        let sum_healing: f64 = last.healing.values().sum();
        let mut rows: Vec<Row> = last
            .damage
            .iter()
            .map(|(key, &damage)| {
                let healing = total(&last.healing, key).max(0.0);
                let damage = damage.max(0.0);
                let parts = self.latest_breakdown.get(key).copied().unwrap_or(Counters {
                    physical: damage,
                    arts: 0.0,
                    true_damage: 0.0,
                    elemental: 0.0,
                    healing,
                });
                Row {
                    key: key.clone(),
                    card_uid: None,
                    instance_index: None,
                    estimated: last.estimated,
                    damage,
                    share: if sum_damage > 0.0 {
                        (damage / sum_damage).clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    average_dps: seconds.map(|s| (damage / s).max(0.0)),
                    dps: self.recent_rate(Some(key), false),
                    healing,
                    healing_share: if sum_healing > 0.0 {
                        (healing / sum_healing).clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    average_hps: seconds.map(|s| (healing / s).max(0.0)),
                    hps: self.recent_rate(Some(key), true),
                    physical: parts.physical.max(0.0),
                    arts: parts.arts.max(0.0),
                    true_damage: parts.true_damage.max(0.0),
                    elemental: parts.elemental.max(0.0),
                }
            })
            .collect();
        rows.sort_by(|a, b| b.damage.total_cmp(&a.damage));
        rows
    }

    fn recent_instance_rate(&self, id: InstanceId, healing: bool) -> Option<f64> {
        if self.delayed || self.frozen || self.last_record < self.fresh_from {
            return None;
        }
        let at = self.samples.len().checked_sub(1)?;
        instance_rate_for(&self.samples, at, id, healing)
    }

    /// Cumulative and recent figures for one deployed operator instance `(player_index, card_uid)`,
    /// when the active collector reports per-instance breakdowns.
    pub fn instance_row(&self, player_index: u32, card_uid: u32) -> Option<Row> {
        let last = self.samples.back()?;
        let id = (player_index, card_uid);
        let inst = self.latest_instances.get(&id)?;
        let seconds = self.measured_seconds();
        let damage = last
            .instance_damage
            .get(&id)
            .copied()
            .unwrap_or_else(|| inst.counters.damage())
            .max(0.0);
        let healing = last
            .instance_healing
            .get(&id)
            .copied()
            .unwrap_or(inst.counters.healing)
            .max(0.0);
        let seat_damage: f64 = last
            .instance_damage
            .iter()
            .filter(|((seat, _), _)| *seat == player_index)
            .map(|(_, &v)| v)
            .sum();
        let seat_healing: f64 = last
            .instance_healing
            .iter()
            .filter(|((seat, _), _)| *seat == player_index)
            .map(|(_, &v)| v)
            .sum();
        let (sum_damage, sum_healing) = if self.local_seat == Some(player_index) {
            let local_damage: f64 = last.damage.values().sum();
            let local_healing: f64 = last.healing.values().sum();
            (local_damage.max(seat_damage), local_healing.max(seat_healing))
        } else {
            (seat_damage, seat_healing)
        };
        Some(Row {
            key: inst.key.clone(),
            card_uid: Some(card_uid),
            instance_index: None,
            estimated: last.estimated,
            damage,
            share: if sum_damage > 0.0 {
                (damage / sum_damage).clamp(0.0, 1.0)
            } else {
                0.0
            },
            average_dps: seconds.map(|s| (damage / s).max(0.0)),
            dps: self.recent_instance_rate(id, false),
            healing,
            healing_share: if sum_healing > 0.0 {
                (healing / sum_healing).clamp(0.0, 1.0)
            } else {
                0.0
            },
            average_hps: seconds.map(|s| (healing / s).max(0.0)),
            hps: self.recent_instance_rate(id, true),
            physical: inst.counters.physical.max(0.0),
            arts: inst.counters.arts.max(0.0),
            true_damage: inst.counters.true_damage.max(0.0),
            elemental: inst.counters.elemental.max(0.0),
        })
    }

    /// Rows for the meter widget and GUI table: when an instance-aware collector reports
    /// per-instance figures (`latest_instances`), each local copy is emitted as its own row
    /// (with stable `#1`/`#2` numbering by `card_uid` whenever an operator has 2+ local copies)
    /// as long as the operator's local instance sums reconcile with its aggregated totals.
    /// Incomplete or mismatched instance sets (e.g. mid-round attach or carried-forward
    /// settlements) keep the authoritative operator-aggregated row so displayed totals and
    /// shares remain consistent with the round total.
    pub fn display_rows(&self) -> Vec<Row> {
        let Some(local_seat) = self.local_seat else {
            return self.rows();
        };
        if self.latest_instances.is_empty() {
            return self.rows();
        }
        let Some(last) = self.samples.back() else {
            return self.rows();
        };
        let has_aggregates = !last.damage.is_empty() || !last.healing.is_empty();
        let mut uids_by_key: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
        let mut inst_by_key: BTreeMap<String, Vec<Row>> = BTreeMap::new();
        for (&(seat, uid), inst) in &self.latest_instances {
            if seat != local_seat {
                continue;
            }
            uids_by_key.entry(inst.key.clone()).or_default().insert(uid);
            if let Some(row) = self.instance_row(seat, uid) {
                inst_by_key.entry(inst.key.clone()).or_default().push(row);
            }
        }
        for unit in self.local_units() {
            if let Some(uid) = unit.card_uid {
                uids_by_key.entry(unit.key.clone()).or_default().insert(uid);
            }
        }
        let mut rows = Vec::new();
        let mut covered_keys = BTreeSet::new();
        for (key, mut inst_rows) in inst_by_key {
            if has_aggregates {
                let inst_damage: f64 = inst_rows.iter().map(|r| r.damage).sum();
                let inst_healing: f64 = inst_rows.iter().map(|r| r.healing).sum();
                let agg_damage = total(&last.damage, &key);
                let agg_healing = total(&last.healing, &key);
                if !instances_match_aggregate(inst_damage, agg_damage)
                    || !instances_match_aggregate(inst_healing, agg_healing)
                {
                    continue;
                }
            }
            if let Some(uids) = uids_by_key.get(&key)
                && uids.len() > 1
            {
                for row in &mut inst_rows {
                    if let Some(uid) = row.card_uid {
                        row.instance_index = uids.iter().position(|&u| u == uid).map(|i| i + 1);
                    }
                }
            }
            covered_keys.insert(key);
            rows.extend(inst_rows);
        }
        for row in self.rows() {
            if !covered_keys.contains(&row.key) {
                rows.push(row);
            }
        }
        // Recompute shares across the final displayed rows using one unified denominator so
        // mixed accepted/rejected keys and within-tolerance differences never yield mismatched
        // denominators or shares summing past 100%.
        let displayed_damage: f64 = rows.iter().map(|r| r.damage).sum();
        let displayed_healing: f64 = rows.iter().map(|r| r.healing).sum();
        for row in &mut rows {
            row.share = if displayed_damage > 0.0 {
                (row.damage / displayed_damage).clamp(0.0, 1.0)
            } else {
                0.0
            };
            row.healing_share = if displayed_healing > 0.0 {
                (row.healing / displayed_healing).clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        rows.sort_by(|a, b| {
            b.damage
                .total_cmp(&a.damage)
                .then_with(|| a.key.cmp(&b.key))
                .then_with(|| a.card_uid.cmp(&b.card_uid))
        });
        rows
    }

    /// Operator rows paired with their deployed tiles for head labels. A frame with per-instance
    /// figures labels each identified tile with its own (`copies = 1`) or not at all. Otherwise
    /// local and unattributed tiles share their operator's aggregated row.
    pub fn head_targets(&self) -> Vec<(UnitTile, Row, usize)> {
        let Some(placement) = self.placement() else {
            return Vec::new();
        };
        let rows: BTreeMap<String, Row> = self
            .rows()
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        placement
            .units
            .iter()
            .filter_map(|unit| {
                if let (Some(seat), Some(uid)) = (unit.player_index, unit.card_uid)
                    && !self.latest_instances.is_empty()
                {
                    // Without a record this copy has no figures yet: the aggregated row holds
                    // its siblings' damage, and a zero would be made up.
                    return Some((unit.clone(), self.instance_row(seat, uid)?, 1));
                }
                if !unit.is_local(self.local_seat) {
                    return None;
                }
                let row = rows.get(&unit.key)?;
                Some((
                    unit.clone(),
                    Row {
                        key: row.key.clone(),
                        ..*row
                    },
                    self.unit_copies(&unit.key),
                ))
            })
            .collect()
    }
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSnapshot {
    archive_only: bool,
    phase: &'static str,
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    collector_kind: Option<&'static str>,
    revision: u64,
    observed_at: Option<f64>,
    game_seconds: Option<f64>,
    round: Option<u64>,
    estimated: Option<bool>,
    rate_segment: u64,
    group_state: Option<&'static str>,
    total: Option<f64>,
    average_dps: Option<f64>,
    recent_dps: Option<f64>,
    total_healing: Option<f64>,
    average_hps: Option<f64>,
    recent_hps: Option<f64>,
    rows: Vec<WireRow>,
    board: Option<Placement>,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRow {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    card_uid: Option<u32>,
    total: f64,
    average_dps: Option<f64>,
    recent_dps: Option<f64>,
    healing: Option<f64>,
    average_hps: Option<f64>,
    recent_hps: Option<f64>,
    physical: f64,
    arts: f64,
    true_damage: f64,
    elemental: f64,
    share: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    healing_share: Option<f64>,
}

/// Deduplicates display updates independently of unfinished observations during pause.
#[derive(Default)]
pub struct LiveOutput {
    last: Option<WireSnapshot>,
    paused_at: Option<Position>,
    collector_kind: Option<&'static str>,
}

impl LiveOutput {
    pub fn set_collector_kind(&mut self, kind: Option<&'static str>) {
        self.collector_kind = kind;
    }

    /// Clears per-process deduplication state when switching to a replacement collector while
    /// keeping `last` so emitted `revision` numbers stay strictly monotonic.
    pub fn on_collector_switch(&mut self) {
        self.paused_at = None;
    }
    pub fn emit(
        &mut self,
        board: &mut Board,
        paused: Option<&Board>,
        (phase, detail): (&'static str, Option<String>),
        operator_name: impl Fn(&str) -> String,
        mut publish: impl FnMut(String),
    ) {
        // The display may already be waiting for resumed damage. Sequence order,
        // not the latest phase name, identifies a new pre-interruption measurement.
        let backfill = paused.is_none()
            && board.unpublished
            && !board.ended
            && !board.delayed
            && board.last_record < board.fresh_from;
        let archives = if paused.is_some() {
            board.take_paused()
        } else {
            board.take_prior()
        };
        for prior in archives {
            if let Some(line) = self.next(&prior, "waitingBattle", None, &operator_name) {
                publish(line);
            }
        }
        if let Some(line) = self.next(paused.unwrap_or(board), phase, detail, &operator_name) {
            publish(line);
            if backfill && let Some(line) = self.historical_observation(board) {
                publish(line);
            }
        }
        if paused.is_some()
            && let Some(line) = self.paused_observation(board, operator_name)
        {
            publish(line);
        }
    }

    fn next(
        &mut self,
        board: &Board,
        phase: &'static str,
        detail: Option<String>,
        operator_name: impl Fn(&str) -> String,
    ) -> Option<String> {
        let revision = self.last.as_ref().map_or(0, |last| last.revision);
        let mut payload = live_snapshot(board, phase, detail, revision, operator_name);
        payload.collector_kind = self.collector_kind;
        if self.last.as_ref() == Some(&payload) {
            return None;
        }
        payload.revision += 1;
        let line = Self::encode(&payload)?;
        self.last = Some(payload);
        Some(line)
    }

    /// Pair the visible, rate-free totals with a measurement for history only. The
    /// launcher's current snapshot and our display deduplication stay on the former.
    fn historical_observation(&mut self, board: &Board) -> Option<String> {
        let at = board.samples.len().checked_sub(1)?;
        let rate = |key, healing| rate_for(&board.samples, at, key, healing);
        let last = self.last.as_mut()?;
        let mut payload = last.clone();
        payload.archive_only = true;
        payload.phase = "live";
        payload.group_state = Some("active");
        payload.revision += 1;
        payload.recent_dps = rate(None, false);
        payload.recent_hps = rate(None, true);
        for row in &mut payload.rows {
            if let (Some(uid), Some(seat)) = (row.card_uid, board.local_seat) {
                row.recent_dps = instance_rate_for(&board.samples, at, (seat, uid), false);
                row.recent_hps = instance_rate_for(&board.samples, at, (seat, uid), true);
            } else {
                row.recent_dps = rate(Some(&row.id), false);
                row.recent_hps = rate(Some(&row.id), true);
            }
        }
        let line = Self::encode(&payload)?;
        last.revision = payload.revision;
        Some(line)
    }

    /// Stop can terminate the overlay without another poll. Give the launcher
    /// one copy of each new unfinished observation while the display is frozen.
    /// Leave it unpublished on the board so normal retirement still works.
    fn paused_observation(
        &mut self,
        board: &Board,
        operator_name: impl Fn(&str) -> String,
    ) -> Option<String> {
        if !board.unpublished || board.ended || self.paused_at == Some(board.last_record) {
            return None;
        }
        let last = self.last.as_mut()?;
        let mut payload = live_snapshot(board, "paused", None, last.revision + 1, operator_name);
        payload.collector_kind = self.collector_kind;
        payload.archive_only = true;
        payload.group_state = Some("lastObserved");
        let line = Self::encode(&payload)?;
        // Advance the wire revision without invalidating frozen display deduplication.
        last.revision = payload.revision;
        self.paused_at = Some(board.last_record);
        Some(line)
    }

    fn encode(payload: &WireSnapshot) -> Option<String> {
        let mut json = serde_json::to_string(payload).expect("live snapshot serializes");
        // Compare with the original labels on later ticks, even when escaping
        // forces the wire representation to fall back to operator IDs.
        const MAX_JSON: usize = 256 * 1024 - b"live \n".len();
        if json.len() > MAX_JSON {
            let mut compact = payload.clone();
            for row in &mut compact.rows {
                row.name.clone_from(&row.id);
            }
            json = serde_json::to_string(&compact).expect("compact live snapshot serializes");
            // A large diagnostic or escaped ID can still exceed the GUI reader's limit.
            if json.len() > MAX_JSON {
                return None;
            }
        }
        Some(format!("live {json}"))
    }
}

fn live_snapshot(
    board: &Board,
    phase: &'static str,
    detail: Option<String>,
    revision: u64,
    operator_name: impl Fn(&str) -> String,
) -> WireSnapshot {
    let clean = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
    let clean_opt = |v: Option<f64>| v.filter(|x| x.is_finite()).map(|x| x.max(0.0));
    let has_rows = !board.is_empty();
    let show_rates = phase == "live" && board.active() && !board.frozen;
    let group_state = if !has_rows {
        None
    } else if board.ended {
        Some(if board.samples.back().is_some_and(|s| s.carried) {
            "carriedForward"
        } else {
            "ended"
        })
    } else if board.active() && matches!(phase, "live" | "paused") {
        Some("active")
    } else {
        Some("lastObserved")
    };
    let rows: Vec<WireRow> = board
        .display_rows()
        .into_iter()
        .take(128)
        .map(|row| {
            let mut name = operator_name(&row.key);
            if name.is_empty() || name.len() > 1024 || name.chars().any(char::is_control) {
                name.clone_from(&row.key);
            }
            // Always key instance-aware rows by `char_X#<uid>` so mid-round copy additions or
            // settlement board teardown never mutate `row.id` (preserving GUI peaks & sparklines).
            let id = match row.card_uid {
                Some(uid) => format!("{}#{uid}", row.key),
                None => row.key,
            };
            let name = match row.instance_index {
                Some(index) => format!("{name} #{index}"),
                None => name,
            };
            WireRow {
                id,
                name,
                card_uid: row.card_uid,
                total: clean(row.damage),
                average_dps: clean_opt(row.average_dps),
                recent_dps: if !show_rates {
                    None
                } else {
                    clean_opt(row.dps)
                },
                healing: Some(clean(row.healing)),
                average_hps: clean_opt(row.average_hps),
                recent_hps: if !show_rates {
                    None
                } else {
                    clean_opt(row.hps)
                },
                physical: clean(row.physical),
                arts: clean(row.arts),
                true_damage: clean(row.true_damage),
                elemental: clean(row.elemental),
                share: clean(row.share).min(1.0),
                healing_share: Some(clean(row.healing_share).min(1.0)),
            }
        })
        .collect();
    WireSnapshot {
        archive_only: board.archive_only,
        phase,
        detail,
        collector_kind: None,
        revision,
        estimated: has_rows.then(|| board.estimated()),
        rate_segment: board.rate_segment,
        observed_at: clean_opt(board.observed_at_ms),
        game_seconds: clean_opt(board.seconds()),
        round: has_rows.then_some(board.display_round),
        group_state,
        total: has_rows.then(|| clean(board.total_damage())),
        average_dps: clean_opt(board.average_dps()),
        recent_dps: if !show_rates {
            None
        } else {
            clean_opt(board.recent_dps())
        },
        total_healing: has_rows.then(|| clean(board.total_healing())),
        average_hps: clean_opt(board.average_hps()),
        recent_hps: if !show_rates {
            None
        } else {
            clean_opt(board.recent_hps())
        },
        rows,
        board: if show_rates {
            board.local_placement()
        } else {
            None
        },
    }
}

/// Incremental, bounded JSONL decoder for the collector's stdout pipe.
#[derive(Default)]
pub(crate) struct Input {
    pending: Vec<u8>,
}

impl Input {
    pub(crate) fn feed(&mut self, bytes: &[u8], mut on_entry: impl FnMut(Entry)) -> io::Result<()> {
        for chunk in bytes.split_inclusive(|&b| b == b'\n') {
            if self.pending.len() + chunk.len() > 256 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "oversized snapshot",
                ));
            }
            if chunk.last() != Some(&b'\n') {
                self.pending.extend_from_slice(chunk);
                continue;
            }
            let entry: Entry = if self.pending.is_empty() {
                serde_json::from_slice(chunk)?
            } else {
                self.pending.extend_from_slice(chunk);
                let entry = serde_json::from_slice(&self.pending)?;
                self.pending.clear();
                entry
            };
            if entry.schema_version != SCHEMA_VERSION || !entry.valid_counters() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid snapshot",
                ));
            }
            on_entry(entry);
        }
        Ok(())
    }

    pub(crate) fn finish(&self) -> io::Result<()> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated snapshot",
            ))
        }
    }
}

#[cfg(test)]
pub mod fixture {
    use super::*;

    pub const KEY: &str = "char_4169_caledo";

    pub fn event(sequence: u64, marker: u64, phase: Phase) -> Event {
        Event {
            stream_id: 1,
            sequence,
            round_marker: marker,
            phase,
            estimated: false,
        }
    }

    /// A wire row including the true cumulative counters and a visibly different tile at
    /// each poll. Even a malformed board on an ended row must not put a label back onscreen.
    pub fn frame(event: Event, seconds: f64, damage: f64) -> serde_json::Value {
        serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "source_layout": "windows-pc-2.8.01",
            "capture_id": "1-7",
            "stream_id": event.stream_id,
            "sequence": event.sequence,
            "round_marker": event.round_marker,
            "frame": event.sequence,
            "ended": event.phase == Phase::Settling,
            "estimated": event.estimated,
            "counters_carried_forward": false,
            "game_seconds": seconds,
            "operators": {(KEY): {"physical": damage, "arts": 0, "true_damage": 0, "elemental": 0, "healing": damage / 4.0}},
            "board": {"level": "test", "width": 55, "height": 36,
                      "units": [{"key": KEY, "col": event.sequence % 55, "row": 30, "height": 0}]}
        })
    }

    pub fn observe(board: &mut Board, event: Event, seconds: f64, damage: f64, now: Instant) {
        board.observe(
            serde_json::from_value(frame(event, seconds, damage)).unwrap(),
            now,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{fixture::*, *};
    use std::io::Write;

    fn live(sequence: u64, marker: u64) -> Event {
        event(sequence, marker, Phase::Capturing)
    }

    fn totals(board: &Board) -> Vec<f64> {
        board.rows().iter().map(|row| row.damage).collect()
    }

    #[test]
    fn the_pipe_publishes_each_complete_snapshot_even_across_split_reads() {
        let first = frame(live(1, 1), 1.0, 100.0);
        let second = frame(live(2, 1), 2.0, 300.0).to_string();
        let third = frame(live(3, 1), 3.0, 400.0);
        let (head, rest) = second.split_at(40);
        let mut input = Input::default();
        let mut board = Board::new(None);
        let now = Instant::now();
        let mut received = Vec::new();
        let mut accept = |entry| {
            board.observe(entry, now);
            received.push(board.total_damage());
        };
        input
            .feed(format!("{first}\n{head}").as_bytes(), &mut accept)
            .unwrap();
        assert_eq!(
            input.finish().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        input
            .feed(format!("{rest}\n{third}\n").as_bytes(), accept)
            .unwrap();
        input.finish().unwrap();
        assert_eq!(received, [100.0, 300.0, 400.0]);
        assert_eq!(board.seconds(), Some(3.0));
    }

    #[test]
    fn invalid_or_oversized_pipe_rows_cannot_replace_a_valid_snapshot() {
        let mut invalid = frame(live(2, 1), 2.0, 100.0);
        invalid["schema_version"] = (SCHEMA_VERSION - 1).into();
        let mut input = Input::default();
        for bytes in [
            format!("{invalid}\n").into_bytes(),
            b"{}\n".to_vec(),
            vec![b'x'; 256 * 1024 + 1],
        ] {
            let error = input
                .feed(&bytes, |_| panic!("invalid snapshot delivered"))
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_high_frequency_chart_keeps_the_baseline_before_its_visible_window() {
        let mut board = Board::new(None);
        let now = Instant::now();
        for i in 0..=350 {
            let seconds = i as f64 / 50.0;
            observe(&mut board, live(i + 1, 1), seconds, seconds * seconds, now);
        }
        let mut plotted = rates(board.samples(), 300, Some(KEY), false);
        assert_eq!(plotted.next(), Some((6.0, Some(7.0))));
        assert_eq!(plotted.last(), Some((7.0, Some(9.0))));
        assert_eq!(board.recent_hps(), Some(2.25));
    }

    #[test]
    fn streams_and_markers_replace_totals_and_never_rewind() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(100, 50), 1.0, 100.0, now);
        observe(&mut board, live(101, 50), 2.0, 300.0, now);
        assert_eq!(totals(&board), [300.0]);
        observe(&mut board, live(102, 51), 0.5, 50.0, now);
        let next = Event {
            stream_id: 2,
            ..live(1, 1)
        };
        observe(&mut board, next, 0.0, 7.0, now);
        observe(&mut board, live(103, 52), 0.5, 900.0, now);
        board.follow(event(104, 0, Phase::Spectating), now);
        board.follow(event(105, 53, Phase::Starting), now);
        assert_eq!(totals(&board), [7.0]);
        assert_eq!(board.rows()[0].key, KEY);
        assert_eq!(board.latest_event(), Some(next));
        assert!(board.placement().is_some());
    }

    #[test]
    fn recent_dps_spans_at_least_five_game_seconds() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 1), 0.0, 0.0, now);
        observe(&mut board, live(2, 1), 0.5, 50.0, now);
        assert_eq!(board.rows()[0].dps, None);
        for second in 1..=10 {
            let t = second as f64;
            observe(
                &mut board,
                live(2 + second, 1),
                t,
                100.0 * (t - 5.0).max(0.0),
                now,
            );
        }
        let row = &board.rows()[0];
        assert_eq!((row.dps, row.hps), (Some(100.0), Some(25.0)));
    }

    #[test]
    fn rejects_other_schemas_and_missing_provenance() {
        let mut board = Board::new(None);
        let mut value = frame(live(1, 1), 1.0, 100.0);
        value["schema_version"] = (SCHEMA_VERSION - 1).into();
        board.observe(
            serde_json::from_value(value.clone()).unwrap(),
            Instant::now(),
        );
        assert!(board.is_empty());
        value["schema_version"] = SCHEMA_VERSION.into();
        for required in ["estimated", "sequence", "counters_carried_forward"] {
            let mut incomplete = value.clone();
            incomplete.as_object_mut().unwrap().remove(required);
            assert!(serde_json::from_value::<Entry>(incomplete).is_err());
        }
        board.observe(serde_json::from_value(value).unwrap(), Instant::now());
        assert_eq!(totals(&board), [100.0]);
    }

    #[test]
    fn invalid_counters_never_split_the_total_from_the_rows() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 1), 1.0, 100.0, now);
        for invalid in ["key", "time", "negative", "overflow", "carried", "missing"] {
            let mut row = frame(live(2, 1), 2.0, 200.0);
            match invalid {
                "key" => row["operators"]["other"] = row["operators"][KEY].clone(),
                "time" => row["game_seconds"] = (-1.0).into(),
                "negative" => row["operators"][KEY]["healing"] = (-1.0).into(),
                "overflow" => {
                    row["operators"][KEY]["physical"] = 1e308.into();
                    row["operators"][KEY]["arts"] = 1e308.into();
                }
                "carried" => row["counters_carried_forward"] = true.into(),
                _ => row["operators"] = serde_json::json!({}),
            }
            board.observe(serde_json::from_value(row).unwrap(), now);
            assert_eq!(snapshot(&board).total, Some(100.0), "{invalid}");
        }
        observe(&mut board, live(3, 1), 3.0, 300.0, now);
        assert_eq!(snapshot(&board).total, Some(300.0));
        assert_eq!(board.recent_dps(), None);
    }

    #[test]
    fn camera_key_follows_accepted_tiles_not_the_jsonl_pose_or_sequence() {
        let mut board = Board::new(None);
        let now = Instant::now();
        observe(&mut board, live(1, 1), 1.0, 100.0, now);
        let first = board.keyed_placement().unwrap().0;
        let mut key = None;
        for (i, x) in [Some(-22.4), Some(-20.0), Some(-22.4), None]
            .into_iter()
            .enumerate()
        {
            let mut value = frame(live(2 + i as u64, 1), 2.0, 150.0);
            value["board"]["units"][0]["col"] = 4.into();
            if let Some(x) = x {
                value["board"]["camera"] = serde_json::json!({
                    "position": [x, -19.51, -9.26],
                    "rotation": [-0.258819, 0, 0, 0.9659259],
                    "vertical_fov": 40
                });
            }
            board.observe(serde_json::from_value(value).unwrap(), now);
            let current = board.keyed_placement().unwrap().0;
            assert_ne!(current.board, first.board);
            assert_eq!(current, *key.get_or_insert(current));
            assert_eq!(board.samples.len(), 2);
            assert_eq!(board.rows()[0].dps, Some(50.0));
        }
        let next = Event {
            stream_id: 2,
            ..live(4, 2)
        };
        observe(&mut board, next, 0.0, 1.0, now);
        let replacement = board.keyed_placement().unwrap().0;
        assert_eq!(replacement.board, key.unwrap().board);
        assert_eq!((replacement.stream_id, replacement.round_marker), (2, 2));
        assert!(board.freeze().keyed_placement().is_none());
        board.follow(event(5, 0, Phase::Spectating), now);
        assert_eq!(board.keyed_placement().unwrap().0, replacement);
        board.disconnect(2, now);
        assert!(board.keyed_placement().is_none());
    }

    #[test]
    fn malformed_tiles_hide_labels_without_losing_valid_counters() {
        let mut board = Board::new(None);
        let mut row = frame(live(1, 1), 1.0, 100.0);
        row["board"]["units"][0]["col"] = row["board"]["width"].clone();
        board.observe(serde_json::from_value(row).unwrap(), Instant::now());
        assert!(board.placement().is_none() && snapshot(&board).board.is_none());
        assert_eq!(board.total_damage(), 100.0);
    }

    #[test]
    fn preload_and_nonparticipating_rounds_do_not_clear_the_last_result() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 2), 30.0, 500.0, now);
        for (i, phase) in [
            Phase::Preparing,
            Phase::Starting,
            Phase::Spectating,
            Phase::Preparing,
            Phase::Starting,
        ]
        .into_iter()
        .enumerate()
        {
            board.follow(event(2 + i as u64, 0, phase), now);
            assert_eq!(totals(&board), [500.0]);
            assert!(board.placement().is_none());
        }
        assert!(!board.expire(now + Duration::from_secs(3600)));
        board.follow(event(7, 3, Phase::Starting), now);
        assert!(board.is_empty());
        assert_eq!(board.seconds(), None);
        observe(&mut board, live(2, 2), 31.0, 800.0, now);
        assert!(board.is_empty());
        observe(&mut board, live(8, 3), 2.0, 40.0, now);
        assert_eq!(totals(&board), [40.0]);
    }

    #[test]
    fn file_first_new_round_is_not_closed_by_the_same_rounds_start_or_capture() {
        let now = Instant::now();
        let keep = Duration::from_secs(10);
        for phase in [Phase::Starting, Phase::Capturing] {
            let mut board = Board::new(Some(keep));
            observe(&mut board, live(1, 7), 5.0, 800.0, now);
            board.follow(event(2, 0, Phase::Preparing), now);
            observe(&mut board, live(4, 8), 1.0, 60.0, now);
            board.follow(event(3, 8, phase), now);
            board.follow(live(4, 8), now);
            assert_eq!(totals(&board), [60.0]);
            assert!(board.placement().is_some());
            observe(&mut board, live(5, 8), 2.0, 100.0, now);
            assert_eq!(board.rows()[0].dps, Some(40.0));
            assert!(!board.expire(now + keep));
        }
    }

    #[test]
    fn rechecking_pause_and_other_gaps_hide_tiles_until_fresh_data() {
        let now = Instant::now();
        for phase in [
            Phase::Rechecking,
            Phase::Paused,
            Phase::Waiting,
            Phase::Preparing,
            Phase::Starting,
            Phase::Spectating,
            Phase::Uncertain,
            Phase::Restarting,
            Phase::Loading,
        ] {
            let mut board = Board::new(Some(Duration::from_secs(10)));
            observe(&mut board, live(1, 7), 1.0, 50.0, now);
            observe(&mut board, live(2, 7), 2.0, 90.0, now);
            assert_eq!(board.rows()[0].dps, Some(40.0));
            board.follow(event(3, 0, phase), now);
            assert!(board.placement().is_none());
            assert_eq!(totals(&board), [90.0]);
            assert_eq!(board.rows()[0].dps, None);
            if matches!(phase, Phase::Rechecking | Phase::Paused) {
                assert!(!board.expire(now + Duration::from_secs(30)));
            }
            board.follow(live(4, 7), now);
            assert!(board.placement().is_none());
            observe(&mut board, live(4, 7), 3.0, 150.0, now);
            assert_eq!(board.placement().unwrap().units[0].col, 4);
            assert_eq!(board.rows()[0].dps, None);
        }
    }

    #[test]
    fn a_missing_board_or_settlement_never_reuses_old_tiles() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 7), 1.0, 10.0, now);
        let mut without_tiles = frame(live(2, 7), 2.0, 15.0);
        without_tiles.as_object_mut().unwrap().remove("board");
        board.observe(serde_json::from_value(without_tiles).unwrap(), now);
        assert!(board.placement().is_none());
        observe(&mut board, live(3, 7), 3.0, 20.0, now);
        assert_eq!(board.placement().unwrap().units[0].col, 3);
        observe(&mut board, event(4, 7, Phase::Settling), 4.0, 22.0, now);
        assert!(board.placement().is_none());
        assert_eq!(totals(&board), [22.0]);
    }

    #[test]
    fn a_carried_settlement_is_neither_a_rate_observation_nor_a_baseline() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 7), 9.0, 80.0, now);
        observe(&mut board, live(2, 7), 10.0, 100.0, now);
        let mut end = frame(event(3, 7, Phase::Settling), 11.0, 100.0);
        end["counters_carried_forward"] = true.into();
        board.observe(serde_json::from_value(end).unwrap(), now);
        let row = &board.rows()[0];
        assert_eq!((row.damage, row.dps, row.hps), (100.0, None, None));
        assert!(board.placement().is_none());
        let samples = board.samples();
        assert_eq!(rate_for(samples, 1, Some(KEY), false), Some(20.0));
        assert_eq!(rate_for(samples, 2, Some(KEY), false), None);

        observe(&mut board, event(4, 7, Phase::Settling), 12.0, 150.0, now);
        let row = &board.rows()[0];
        assert_eq!((row.damage, row.dps, row.hps), (150.0, None, None));
        observe(&mut board, event(5, 7, Phase::Settling), 13.0, 190.0, now);
        let row = &board.rows()[0];
        assert_eq!((row.dps, row.hps), (Some(40.0), Some(10.0)));
    }

    #[test]
    fn a_settlement_correction_updates_held_totals_without_labels_or_a_new_timeout() {
        let now = Instant::now();
        let keep = Duration::from_secs(30);
        for file_first in [false, true] {
            let mut board = Board::new(None);
            observe(&mut board, live(1, 9), 28.0, 500.0, now);
            let end = event(2, 9, Phase::Settling);
            let correction = event(3, 9, Phase::Settling);
            if file_first {
                observe(&mut board, end, 29.0, 510.0, now);
                observe(&mut board, correction, 29.0, 480.0, now);
            }
            board.follow(end, now);
            board.follow(event(4, 0, Phase::Preparing), now + Duration::from_secs(3));
            board.follow(event(5, 0, Phase::Spectating), now + Duration::from_secs(4));
            if !file_first {
                observe(&mut board, end, 29.0, 510.0, now + Duration::from_secs(5));
                observe(
                    &mut board,
                    correction,
                    29.0,
                    480.0,
                    now + Duration::from_secs(6),
                );
            }
            // Neither an older correction nor a duplicate can undo the latest total.
            observe(&mut board, end, 29.0, 510.0, now + Duration::from_secs(7));
            assert_eq!(totals(&board), [480.0]);
            assert!(board.placement().is_none());
            board.set_keep(Some(keep));
            assert!(!board.expire(now + keep - Duration::from_millis(1)));
            assert!(board.expire(now + keep));
            assert!(board.is_empty());
            observe(
                &mut board,
                event(6, 9, Phase::Settling),
                30.0,
                520.0,
                now + keep,
            );
            assert!(board.is_empty());
            assert!(!board.expire(now + keep));
        }
    }

    #[test]
    fn a_late_local_result_with_no_start_event_is_visible_while_spectating() {
        let now = Instant::now();
        let keep = Duration::from_secs(10);
        let mut board = Board::new(Some(keep));
        board.follow(event(5, 0, Phase::Spectating), now);
        observe(&mut board, live(2, 7), 4.0, 60.0, now);
        observe(&mut board, event(3, 7, Phase::Settling), 5.0, 70.0, now);
        assert_eq!(totals(&board), [70.0]);
        assert!(board.placement().is_none());
        assert!(board.expire(now + keep));
    }

    #[test]
    fn the_same_local_round_can_resume_even_after_its_retained_rows_expired() {
        let now = Instant::now();
        let keep = Duration::from_secs(10);
        for file_first in [false, true] {
            let mut board = Board::new(Some(keep));
            observe(&mut board, live(1, 7), 1.0, 40.0, now);
            observe(&mut board, live(2, 7), 2.0, 90.0, now);
            board.follow(event(4, 0, Phase::Spectating), now);
            board.follow(event(5, 0, Phase::Starting), now + Duration::from_secs(4));
            assert!(board.expire(now + keep));
            let resume = Event {
                estimated: true,
                ..live(8, 7)
            };
            if file_first {
                observe(&mut board, resume, 4.0, 200.0, now + keep);
                board.follow(resume, now + keep);
            } else {
                board.follow(resume, now + keep);
                observe(&mut board, live(3, 7), 2.5, 110.0, now + keep);
                assert!(board.is_empty());
                assert!(board.placement().is_none());
                observe(&mut board, resume, 4.0, 200.0, now + keep);
            }
            assert_eq!(totals(&board), [200.0]);
            assert!(
                board.take_prior().is_empty(),
                "resumed group is already visible"
            );
            assert!(board.estimated() && board.rows()[0].estimated);
            assert!(board.rows()[0].dps.is_none());
            assert_eq!(board.placement().unwrap().units[0].col, 8);
            observe(
                &mut board,
                Event {
                    sequence: 9,
                    ..resume
                },
                5.0,
                240.0,
                now + keep,
            );
            assert_eq!(board.rows()[0].dps, Some(40.0));
            assert!(!board.expire(now + keep * 2));
        }
    }

    #[test]
    fn independently_batched_pipe_and_file_never_bridge_a_missing_observation() {
        let now = Instant::now();
        for events_first in [false, true] {
            let mut board = Board::new(None);
            let pipe = |board: &mut Board| {
                for ev in [
                    live(1, 7),
                    event(3, 0, Phase::Rechecking),
                    live(4, 7),
                    event(6, 0, Phase::Paused),
                    live(7, 7),
                ] {
                    board.follow(ev, now);
                }
            };
            if events_first {
                pipe(&mut board);
            }
            for (seq, seconds, damage) in [
                (1, 1., 40.),
                (2, 2., 90.),
                (4, 3., 150.),
                (5, 4., 200.),
                (7, 5., 400.),
                (8, 6., 425.),
            ] {
                observe(&mut board, live(seq, 7), seconds, damage, now);
            }
            if !events_first {
                pipe(&mut board);
            }
            assert_eq!(totals(&board), [425.0]);
            assert_eq!(board.rows()[0].dps, Some(25.0));
            assert_eq!(board.samples().front().unwrap().seconds, 5.0);
            assert_eq!(board.placement().unwrap().units[0].col, 8);
        }
    }

    #[test]
    fn two_inactive_events_still_cut_two_gaps_when_their_intervening_start_is_missing() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 7), 0.0, 0.0, now);
        board.follow(event(2, 0, Phase::Spectating), now);
        board.follow(event(5, 0, Phase::Rechecking), now);
        observe(&mut board, live(3, 7), 1.0, 25.0, now);
        observe(&mut board, live(4, 7), 2.0, 50.0, now);
        observe(&mut board, live(6, 7), 3.0, 150.0, now);
        assert_eq!(totals(&board), [150.0]);
        assert_eq!(board.rows()[0].dps, None);
        observe(&mut board, live(7, 7), 4.0, 180.0, now);
        assert_eq!(board.rows()[0].dps, Some(30.0));
    }

    #[test]
    fn a_long_pipe_backlog_preserves_totals_and_recovers_measurable_rates() {
        let now = Instant::now();
        let mut board = Board::new(None);
        let last = 145;
        for seq in (2..last).step_by(2) {
            board.follow(event(seq, 0, Phase::Rechecking), now);
            board.follow(live(seq + 1, 4), now);
        }
        observe(&mut board, live(1, 4), 0.0, 25.0, now);
        observe(&mut board, live(3, 4), 1.0, 75.0, now);
        assert_eq!(totals(&board), [75.0]);
        assert_eq!(board.rows()[0].dps, None);
        observe(&mut board, live(last, 4), 2.0, 200.0, now);
        assert_eq!(board.rows()[0].dps, None);
        observe(&mut board, live(last + 1, 4), 3.0, 222.0, now);
        assert_eq!(board.rows()[0].dps, Some(22.0));
    }

    #[test]
    fn another_clock_gap_breaks_rates_even_if_the_round_was_already_estimated() {
        let now = Instant::now();
        let mut board = Board::new(None);
        let est = |sequence| Event {
            estimated: true,
            ..live(sequence, 7)
        };
        observe(&mut board, est(1), 1.0, 20.0, now);
        observe(&mut board, est(2), 2.0, 40.0, now);
        assert_eq!(board.rows()[0].dps, Some(20.0));
        let resumed = 2.0 + MAX_SAMPLE_GAP_SECONDS + 0.1;
        observe(&mut board, est(3), resumed, 115.0, now);
        assert_eq!(board.rows()[0].dps, None);
        assert_eq!(board.samples().front().unwrap().seconds, resumed);
        observe(&mut board, est(4), resumed + 1.0, 155.0, now);
        assert_eq!(board.rows()[0].dps, Some(40.0));
    }

    #[test]
    fn malformed_and_oversized_snapshots_never_enter_the_live_board() {
        let mut wrong_version = frame(live(1, 1), 1.0, 10.0);
        wrong_version["schema_version"] = (SCHEMA_VERSION - 1).into();
        for bytes in [
            format!("{wrong_version}\n").into_bytes(),
            vec![b'x'; 256 * 1024 + 1],
            b"{}\n".to_vec(),
        ] {
            let error = Input::default()
                .feed(&bytes, |_| panic!("invalid snapshot delivered"))
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn long_multibyte_names_and_escaped_labels_cannot_break_the_live_stream() {
        let mut board = Board::new(None);
        let mut entry: Entry = serde_json::from_value(frame(live(1, 1), 1.0, 100.0)).unwrap();
        for i in 1..128 {
            entry
                .operators
                .insert(format!("char_{i}"), Counters::default());
        }
        board.observe(entry, Instant::now());
        for name in ["中".repeat(342), "\\".repeat(1024)] {
            let mut output = LiveOutput::default();
            let wire = output.next(&board, "live", None, |_| name.clone()).unwrap();
            assert!(
                output
                    .next(&board, "live", None, |_| name.clone())
                    .is_none()
            );
            assert!(wire.len() < 256 * 1024);
            let json: serde_json::Value =
                serde_json::from_str(wire.strip_prefix("live ").unwrap()).unwrap();
            assert_eq!(json["rows"][0]["name"], "char_4169_caledo");
            assert_eq!(json["total"], 100.0);
        }
    }

    #[test]
    fn an_oversized_fallback_does_not_break_the_next_live_message() {
        let board = Board::new(None);
        let mut output = LiveOutput::default();
        assert!(
            output
                .next(&board, "error", Some("!".repeat(256 * 1024)), str::to_owned)
                .is_none()
        );
        let line = output
            .next(&board, "error", Some("retry".into()), str::to_owned)
            .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(line.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(json["revision"], 1);
        assert_eq!(json["detail"], "retry");
        assert!(
            output
                .next(&board, "error", Some("retry".into()), str::to_owned)
                .is_none()
        );
        assert!(
            output
                .next(&board, "error", Some("changed".into()), str::to_owned)
                .is_some()
        );
    }

    #[test]
    fn live_snapshot_preserves_breakdown_healing_and_clears_rates_when_paused() {
        let mut board = Board::new(None);
        let now = Instant::now();
        for t in 1..=6 {
            observe(&mut board, live(t, 2), t as f64, 100.0 * t as f64, now);
        }
        let mut output = LiveOutput::default();
        let active = output.next(&board, "live", None, str::to_owned).unwrap();
        assert!(output.next(&board, "live", None, str::to_owned).is_none());
        let json: serde_json::Value =
            serde_json::from_str(active.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(json["estimated"], false);
        assert_eq!(json["phase"], "live");
        assert_eq!(json["revision"], 1);
        assert_eq!(json["round"], 2);
        assert_eq!(json["groupState"], "active");
        assert_eq!(json["total"], 600.0);
        assert_eq!(json["totalHealing"], 150.0);
        assert_eq!(json["recentDps"], 100.0);
        assert_eq!(json["recentHps"], 25.0);
        assert_eq!(json["rows"][0]["physical"], 600.0);
        assert_eq!(json["rows"][0]["healing"], 150.0);

        let waiting = output
            .next(&board, "waitingBattle", None, str::to_owned)
            .unwrap();
        let retained: serde_json::Value =
            serde_json::from_str(waiting.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(retained["revision"], 2);
        assert_eq!(retained["groupState"], "lastObserved");
        assert_eq!(retained["total"], 600.0);
        assert!(retained["recentDps"].is_null());
        assert!(retained["rows"][0]["recentHps"].is_null());

        board.follow(event(7, 0, Phase::Preparing), now);
        let frozen = board.freeze();
        let paused = output.next(&frozen, "paused", None, str::to_owned).unwrap();
        let paused_json: serde_json::Value =
            serde_json::from_str(paused.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(paused_json["phase"], "paused");
        assert_eq!(paused_json["revision"], 3);
        assert_eq!(paused_json["groupState"], "lastObserved");
        assert_eq!(paused_json["total"], 600.0);
        assert!(paused_json["recentDps"].is_null());
        assert!(paused_json["recentHps"].is_null());
        assert!(paused_json["rows"][0]["recentDps"].is_null());
        assert!(paused_json["rows"][0]["recentHps"].is_null());
    }

    fn snapshot(board: &Board) -> WireSnapshot {
        live_snapshot(board, board.live_phase(true), None, 1, str::to_owned)
    }

    #[test]
    fn an_explicit_read_error_between_settling_and_its_row_breaks_rates() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 1), 1., 100., now);
        observe(&mut board, live(2, 1), 2., 600., now);
        let end = event(3, 1, Phase::Settling);
        board.follow(end, now);
        board.check_freshness(now, false);
        assert_eq!(board.recent_dps(), Some(500.));
        board.check_freshness(now, true);
        assert!(board.recent_dps().is_none() && board.recent_hps().is_none());
        assert!(board.placement().is_none());
        observe(&mut board, end, 3., 700., now);
        assert_eq!(snapshot(&board).total, Some(700.));
        assert!(board.recent_dps().is_none() && board.recent_hps().is_none());
    }

    #[test]
    fn read_failures_and_silence_publish_one_delay_and_restart_rates_on_fresh_data() {
        for error in [false, true] {
            let mut board = Board::new(Some(Duration::from_secs(1)));
            let now = Instant::now();
            observe(&mut board, live(1, 1), 1.0, 100.0, now);
            observe(&mut board, live(2, 1), 2.0, 600.0, now);
            let mut output = LiveOutput::default();
            let emit = |out: &mut LiveOutput, b: &Board| {
                out.next(b, b.live_phase(true), None, str::to_owned)
            };
            assert!(emit(&mut output, &board).is_some());
            assert!(board.placement().is_some());
            assert_eq!(board.recent_dps(), Some(500.0));
            let deadline = board.next_deadline().unwrap();
            assert_eq!(deadline, now + Duration::from_secs(3));
            let later = if error {
                now + Duration::from_secs(1)
            } else {
                deadline
            };
            assert!(!board.check_freshness(now, false));
            assert!(emit(&mut output, &board).is_none());
            assert!(board.check_freshness(later, error));
            assert!(emit(&mut output, &board).is_some());
            assert!(!board.check_freshness(later, false));
            assert_eq!(board.next_deadline(), None);
            assert!(!board.expire(later));
            assert!(emit(&mut output, &board).is_none());
            let delayed = snapshot(&board);
            assert_eq!(delayed.phase, "delayed");
            assert_eq!(delayed.total, Some(600.0));
            assert_eq!(delayed.total_healing, Some(150.0));
            assert!(delayed.recent_dps.is_none() && delayed.recent_hps.is_none());
            assert!(delayed.rows[0].recent_dps.is_none() && delayed.rows[0].recent_hps.is_none());
            assert!(delayed.board.is_none() && board.keyed_placement().is_none());
            assert!(board.recent_dps().is_none() && board.recent_hps().is_none());
            board.follow(live(3, 1), later);
            assert_ne!(board.live_phase(true), "live");
            observe(&mut board, live(3, 1), 3.0, 750.0, later);
            assert_eq!(board.live_phase(true), "live");
            assert!(board.placement().is_some() && board.recent_dps().is_none());
            observe(&mut board, live(4, 1), 4.0, 950.0, later);
            assert_eq!(board.recent_dps(), Some(200.0));
            assert_eq!(board.recent_hps(), Some(50.0));
            board.follow(event(5, 0, Phase::Spectating), later);
            board.check_freshness(later + Duration::from_secs(4), false);
            assert_eq!(board.live_phase(true), "spectating");
        }
    }

    #[test]
    fn attribution_transition_waits_for_the_matching_file_row() {
        let now = Instant::now();
        for file_first in [false, true] {
            let mut board = Board::new(None);
            observe(&mut board, live(1, 1), 1.0, 100.0, now);
            observe(&mut board, live(2, 1), 2.0, 200.0, now);
            let changed = Event {
                estimated: true,
                ..live(3, 1)
            };
            if !file_first {
                board.follow(changed, now);
                let pending = snapshot(&board);
                assert_eq!(pending.group_state, Some("lastObserved"));
                assert_eq!(
                    (pending.total, pending.estimated),
                    (Some(200.0), Some(false))
                );
                assert!(pending.board.is_none() && pending.recent_dps.is_none());
                assert!(board.rows()[0].dps.is_none() && board.recent_hps().is_none());
            }
            observe(&mut board, changed, 3.0, 600.0, now);
            board.follow(changed, now);
            let resumed = snapshot(&board);
            assert_eq!((resumed.phase, resumed.estimated), ("live", Some(true)));
            assert!(resumed.board.is_some() && resumed.recent_dps.is_none());
            observe(
                &mut board,
                Event {
                    sequence: 4,
                    ..changed
                },
                4.0,
                700.0,
                now,
            );
            assert_eq!(
                (board.recent_dps(), board.recent_hps()),
                (Some(100.0), Some(25.0))
            );
        }
    }

    #[test]
    fn gaps_hide_labels_and_rates_and_cannot_reuse_a_previous_streams_round() {
        let now = Instant::now();
        for (phase, name) in [
            (Phase::Paused, "battlePaused"),
            (Phase::Spectating, "spectating"),
            (Phase::Uncertain, "uncertain"),
            (Phase::Rechecking, "syncing"),
            (Phase::Starting, "waitingDamage"),
            (Phase::Loading, "waitingBattle"),
        ] {
            let mut board = Board::new(None);
            observe(&mut board, live(1, 1), 1.0, 100.0, now);
            observe(&mut board, live(2, 1), 2.0, 200.0, now);
            let initial = snapshot(&board);
            assert_eq!(
                (initial.recent_dps, initial.recent_hps),
                (Some(100.0), Some(25.0))
            );
            assert!(initial.board.is_some());
            let frozen = board.freeze();
            board.follow(event(3, 0, phase), now);
            let held = snapshot(&board);
            assert_eq!(
                (held.phase, held.group_state, held.total),
                (name, Some("lastObserved"), Some(200.0))
            );
            assert!(
                held.board.is_none()
                    && held.rows[0].recent_hps.is_none()
                    && held.recent_dps.is_none()
            );
            assert_eq!(held.estimated, Some(false));
            for seq in [4, 5] {
                observe(
                    &mut board,
                    Event {
                        estimated: true,
                        ..live(seq, 1)
                    },
                    seq as f64,
                    100.0 * seq as f64,
                    now,
                );
            }
            let resumed = snapshot(&board);
            assert_eq!(resumed.estimated, Some(true));
            assert_ne!(initial.rate_segment, resumed.rate_segment);
            assert_eq!(
                (resumed.recent_dps, resumed.recent_hps),
                (Some(100.0), Some(25.0))
            );
            assert!(frozen.placement().is_none() && frozen.rows()[0].dps.is_none());
            assert_eq!(frozen.total_damage(), 200.0);
            observe(
                &mut board,
                Event {
                    stream_id: 2,
                    ..live(1, 1)
                },
                1.0,
                10.0,
                now,
            );
            let next = snapshot(&board);
            assert_eq!(
                (next.round, next.total, next.recent_hps),
                (Some(2), Some(10.0), None)
            );
        }
    }

    #[test]
    fn carried_and_corrected_totals_stay_in_one_group_without_live_rates() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 4), 1.0, 100.0, now);
        let mut end = frame(event(2, 4, Phase::Settling), 2.0, 100.0);
        end["counters_carried_forward"] = true.into();
        board.observe(serde_json::from_value(end).unwrap(), now);
        let held = snapshot(&board);
        assert_eq!(
            (held.phase, held.group_state, held.total_healing),
            ("ended", Some("carriedForward"), Some(25.0))
        );
        assert!(held.board.is_none() && held.recent_dps.is_none() && held.recent_hps.is_none());
        observe(
            &mut board,
            Event {
                estimated: true,
                ..event(3, 4, Phase::Settling)
            },
            2.0,
            120.0,
            now,
        );
        assert!(held.average_dps.is_none() && held.average_hps.is_none());
        assert!(held.rows[0].average_dps.is_none() && held.rows[0].average_hps.is_none());
        let corrected = snapshot(&board);
        assert_eq!(
            (
                corrected.round,
                corrected.group_state,
                corrected.total_healing
            ),
            (held.round, Some("ended"), Some(30.0))
        );
        assert_eq!(
            (corrected.estimated, corrected.recent_hps),
            (Some(true), None)
        );
    }

    #[test]
    fn a_new_operator_needs_a_measured_baseline_for_totals_and_individual_rates() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 1), 1.0, 100.0, now);
        let mut added = frame(live(2, 1), 2.0, 200.0);
        added["operators"]["char_added"] = added["operators"][KEY].clone();
        board.observe(serde_json::from_value(added).unwrap(), now);
        let value = snapshot(&board);
        assert!(value.recent_dps.is_none() && value.recent_hps.is_none());
        let row = value.rows.iter().find(|r| r.id == "char_added").unwrap();
        assert!(row.recent_dps.is_none() && row.recent_hps.is_none());
    }

    #[test]
    fn a_roster_change_restarts_only_the_affected_windows() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 1), 1.0, 100.0, now);
        for (seq, seconds, extra) in [(2, 2.0, 500.0), (3, 2.5, 520.0), (4, 3.0, 550.0)] {
            let mut pair = frame(live(seq, 1), seconds, 300.0);
            pair["operators"]["char_added"] =
                frame(live(seq, 1), seconds, extra)["operators"][KEY].clone();
            board.observe(serde_json::from_value(pair).unwrap(), now);
            if seconds < 3.0 {
                assert_eq!((board.recent_dps(), board.recent_hps()), (None, None));
                assert_eq!(board.recent_rate(Some("char_added"), false), None);
            }
        }
        assert_eq!(
            (board.recent_dps(), board.recent_hps()),
            (Some(50.0), Some(12.5))
        );
        assert_eq!(board.recent_rate(Some(KEY), false), Some(100.0));
        assert_eq!(board.recent_rate(Some("char_added"), true), Some(12.5));
    }

    #[test]
    fn same_poll_corrections_reach_history_before_the_next_round_in_either_order() {
        let now = Instant::now();
        for pipe_first in [true, false] {
            let mut board = Board::new(None);
            let mut output = LiveOutput::default();
            observe(&mut board, live(1, 1), 10.0, 1000.0, now);
            assert!(board.take_prior().is_empty());
            output.next(&board, "live", None, str::to_owned).unwrap();
            let end = event(2, 1, Phase::Settling);
            let next = live(4, 2);
            if pipe_first {
                board.follow(end, now);
                board.follow(next, now);
                // The previous line may be split across file reads.
                assert!(board.take_prior().is_empty());
            }
            let mut carried = frame(end, 11.0, 1000.0);
            carried["counters_carried_forward"] = true.into();
            board.observe(serde_json::from_value(carried).unwrap(), now);
            observe(&mut board, event(3, 1, Phase::Settling), 11.0, 1300.0, now);
            observe(&mut board, next, 0.5, 15.0, now);
            if !pipe_first {
                board.follow(end, now);
                board.follow(next, now);
            }

            let prior = board.take_prior();
            assert_eq!(prior.len(), 1);
            let line = output
                .next(&prior[0], "waitingBattle", None, str::to_owned)
                .unwrap();
            let result: serde_json::Value =
                serde_json::from_str(line.strip_prefix("live ").unwrap()).unwrap();
            assert_eq!(result["round"], 1);
            assert_eq!(result["groupState"], "ended");
            assert_eq!(result["total"], 1300.0);
            assert_eq!(result["totalHealing"], 325.0);
            assert!(result["board"].is_null() && result["recentDps"].is_null());
            assert_eq!(
                (snapshot(&board).round, board.total_damage()),
                (Some(2), 15.0)
            );
            observe(&mut board, event(5, 1, Phase::Settling), 11.5, 9999.0, now);
            assert!(board.take_prior().is_empty());
            assert_eq!(board.total_damage(), 15.0);
        }
    }

    #[test]
    fn unmarked_and_carried_endpoints_stay_distinct_and_do_not_revive_expired_rows() {
        let now = Instant::now();
        let mut board = Board::new(Some(Duration::from_secs(1)));
        observe(&mut board, live(1, 1), 9.0, 100.0, now);
        let measured = board.observed_at_ms;
        let mut carried = frame(event(2, 2, Phase::Settling), 3.0, 90.0);
        carried["counters_carried_forward"] = true.into();
        board.observe(serde_json::from_value(carried).unwrap(), now);
        observe(&mut board, live(3, 3), 1.0, 50.0, now);
        let prior = board.take_prior();
        assert_eq!(prior.len(), 2);
        let held = live_snapshot(&prior[0], "waitingBattle", None, 1, str::to_owned);
        assert_eq!(
            (held.group_state, held.observed_at),
            (Some("lastObserved"), measured)
        );
        let carried = live_snapshot(&prior[1], "waitingBattle", None, 2, str::to_owned);
        assert_eq!(
            (carried.group_state, carried.average_dps),
            (Some("carriedForward"), None)
        );
        board.follow(event(4, 0, Phase::Preparing), now);
        assert!(board.expire(now + Duration::from_secs(1)));
        board.follow(live(6, 4), now);
        observe(&mut board, event(5, 3, Phase::Settling), 2.0, 321.0, now);
        let history = board.take_prior();
        assert_eq!(history.len(), 1);
        assert!(history[0].archive_only);
        assert_eq!(history[0].total_damage(), 321.0);
        assert!(board.is_empty());
    }

    #[test]
    fn pausing_keeps_the_board_frozen_but_publishes_completed_groups_before_stop() {
        let mut board = Board::new(None);
        let now = Instant::now();
        observe(&mut board, live(1, 1), 1., 100., now);
        assert!(board.take_prior().is_empty());
        let frozen = board.freeze();
        observe(&mut board, event(2, 1, Phase::Settling), 2., 120., now);
        let updates = board.take_paused();
        assert_eq!(updates.len(), 1);
        assert!(updates[0].archive_only && updates[0].ended);
        assert_eq!(updates[0].total_damage(), 120.);
        assert_eq!(frozen.total_damage(), 100.);
        observe(&mut board, live(3, 2), 1., 15., now);
        assert!(board.take_paused().is_empty());
        board.follow(live(4, 3), now);
        let retired = board.take_paused();
        assert_eq!(retired.len(), 1);
        assert_eq!(retired[0].total_damage(), 15.);
        assert!(board.take_paused().is_empty());
    }

    #[test]
    fn a_paused_poll_stages_each_new_unfinished_observation_once_without_thawing_the_display() {
        let mut board = Board::new(None);
        let now = Instant::now();
        let mut output = LiveOutput::default();
        let mut poll = |board: &mut Board, paused: Option<&Board>| {
            let mut snapshots = Vec::new();
            let phase = if paused.is_some() { "paused" } else { "live" };
            output.emit(board, paused, (phase, None), str::to_owned, |line| {
                let json =
                    serde_json::from_str::<serde_json::Value>(line.strip_prefix("live ").unwrap())
                        .unwrap();
                snapshots.push(json);
            });
            snapshots
        };
        observe(&mut board, live(1, 1), 1., 100., now);
        poll(&mut board, None);
        let frozen = board.freeze();
        let paused = Some(&frozen);
        assert_eq!(poll(&mut board, paused)[0]["total"], 100.);
        for seq in [2, 3] {
            observe(&mut board, live(seq, 1), seq as f64, seq as f64 * 100., now);
            let updates = poll(&mut board, paused);
            assert_eq!(updates.len(), 1);
            let row = &updates[0];
            assert_eq!(row["revision"], seq + 1);
            assert_eq!(row["archiveOnly"], true);
            assert_eq!(row["phase"], "paused");
            assert_eq!(row["groupState"], "lastObserved");
            assert_eq!(row["total"], seq as f64 * 100.);
            assert_eq!(row["totalHealing"], seq as f64 * 25.);
            assert!(
                row["board"].is_null() && row["recentDps"].is_null() && row["recentHps"].is_null()
            );
            assert!(poll(&mut board, paused).is_empty());
        }
        // Retirement still reports the last row even without a settlement.
        observe(&mut board, live(4, 2), 1., 15., now);
        let updates = poll(&mut board, paused);
        assert_eq!(updates.len(), 3);
        assert_eq!(updates[0]["phase"], "waitingBattle");
        assert_eq!(updates[0]["total"], 300.);
        assert_eq!(updates[1]["total"], 100.);
        assert_eq!(updates[2]["round"], 2);
        assert_eq!(updates[2]["total"], 15.);
        assert_eq!(updates[2]["archiveOnly"], true);
        let resumed = poll(&mut board, None);
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0]["archiveOnly"], false);
        assert_eq!(resumed[0]["total"], 15.);
    }

    #[test]
    fn a_live_roster_correction_precedes_settlement_even_on_immediate_rollover() {
        for rollover in ["none", "file", "event"] {
            let now = Instant::now();
            let mut board = Board::new(None);
            let mut output = LiveOutput::default();
            let mut poll = |board: &mut Board| {
                let mut frames = Vec::new();
                output.emit(
                    board,
                    None,
                    (board.live_phase(true), None),
                    str::to_owned,
                    |line| {
                        frames.push(
                            serde_json::from_str::<serde_json::Value>(
                                line.strip_prefix("live ").unwrap(),
                            )
                            .unwrap(),
                        );
                    },
                );
                frames
            };
            observe(&mut board, live(1, 1), 1., 100., now);
            poll(&mut board);
            observe(&mut board, live(2, 1), 2., 600., now);
            assert_eq!(poll(&mut board)[0]["recentDps"], 500.);
            let next = live(5, 2);
            if rollover == "event" {
                board.follow(next, now);
            }
            for (event, seconds, a, b) in [
                (live(3, 1), 2., 600., 20.),
                (event(4, 1, Phase::Settling), 3., 650., 30.),
            ] {
                let mut entry = frame(event, seconds, a);
                entry["operators"][KEY]["healing"] = 150.into();
                entry["operators"]["char_b"] = frame(event, seconds, b)["operators"][KEY].clone();
                entry["operators"]["char_b"]["healing"] = 5.into();
                board.observe(serde_json::from_value(entry).unwrap(), now);
            }
            if rollover != "none" {
                observe(&mut board, next, 1., 10., now);
            }
            let frames = poll(&mut board);
            assert_eq!(frames[0]["total"], 620., "{rollover}");
            assert_eq!(frames[0]["archiveOnly"], true);
            assert_eq!(frames[0]["groupState"], "lastObserved");
            assert!(frames[0]["board"].is_null() && frames[0]["recentDps"].is_null());
            assert_eq!(frames[1]["groupState"], "ended");
            assert_eq!(frames[1]["total"], 680.);
            assert_eq!(frames[1]["totalHealing"], 155.);
            assert_eq!(
                frames.last().unwrap()["round"],
                if rollover == "none" { 1 } else { 2 }
            );
            assert!(poll(&mut board).is_empty());
        }
    }

    #[test]
    fn a_later_live_row_in_the_same_poll_cannot_hide_a_published_tick_correction() {
        for last_in_poll in [4, 5, 6] {
            let mut batch = Vec::new();
            let mut input = Input::default();
            let mut board = Board::new(None);
            let mut output = LiveOutput::default();
            let mut frames = Vec::new();
            for (event, seconds, a, b) in [
                (live(1, 1), 1., 100., 0.),
                (live(2, 1), 2., 600., 0.),
                (live(3, 1), 2., 600., 20.),
                (live(4, 1), 2.5, 620., 25.),
                (event(5, 1, Phase::Settling), 3., 650., 30.),
                (live(6, 2), 1., 10., 0.),
            ] {
                let mut row = frame(event, seconds, a);
                if b > 0. {
                    row["operators"][KEY]["healing"] = 150.into();
                    row["operators"]["char_b"] = frame(event, seconds, b)["operators"][KEY].clone();
                    row["operators"]["char_b"]["healing"] = 5.into();
                }
                writeln!(batch, "{row}").unwrap();
                if event.sequence > 2 && event.sequence < last_in_poll {
                    continue;
                }
                input
                    .feed(&batch, |entry| board.observe(entry, Instant::now()))
                    .unwrap();
                batch.clear();
                let phase = board.live_phase(true);
                output.emit(&mut board, None, (phase, None), str::to_owned, |line| {
                    frames.push(
                        serde_json::from_str::<serde_json::Value>(
                            line.strip_prefix("live ").unwrap(),
                        )
                        .unwrap(),
                    );
                });
            }
            assert_eq!(frames[1]["recentDps"], 500.);
            assert_eq!(frames[2]["total"], 620., "batch through {last_in_poll}");
            assert_eq!(frames[2]["groupState"], "lastObserved");
            assert_eq!(frames[2]["archiveOnly"], true);
            assert!(frames[2]["recentDps"].is_null() && frames[2]["board"].is_null());
            let end = &frames[frames.len() - 2];
            assert_eq!(end["groupState"], "ended");
            assert_eq!(end["total"], 680.);
            assert_eq!(end["totalHealing"], 155.);
            assert_eq!(frames.last().unwrap()["round"], 2);
            assert_eq!(frames.len(), if last_in_poll == 4 { 6 } else { 5 });
        }
    }

    #[test]
    fn same_poll_measured_corrections_reach_the_gui_in_order() {
        for event_first in [false, true] {
            let mut board = Board::new(None);
            let now = Instant::now();
            observe(&mut board, live(1, 1), 1., 100., now);
            observe(&mut board, live(2, 1), 2., 600., now);
            board.take_prior();
            if event_first {
                board.follow(live(5, 2), now);
            }
            observe(&mut board, event(3, 1, Phase::Settling), 2., 150., now);
            observe(&mut board, event(4, 1, Phase::Settling), 3., 160., now);
            observe(&mut board, live(5, 2), 1., 30., now);
            let amendments = board.take_prior();
            assert_eq!(
                amendments
                    .iter()
                    .map(Board::total_damage)
                    .collect::<Vec<_>>(),
                [150., 160.]
            );
            assert!(
                amendments
                    .iter()
                    .all(|value| value.ended && value.archive_only && value.display_round == 1)
            );
            assert!(board.take_prior().is_empty());
        }
    }

    #[test]
    fn an_empty_marker_does_not_evict_a_measured_group() {
        let mut board = Board::new(None);
        let now = Instant::now();
        observe(&mut board, live(1, 1), 1., 100., now);
        board.take_prior();
        observe(&mut board, event(2, 1, Phase::Settling), 2., 120., now);
        board.follow(event(3, 2, Phase::Starting), now);
        for n in 3..=21 {
            observe(&mut board, live(n + 1, n), 1., n as f64, now);
        }
        let previous = board.take_prior();
        assert_eq!(previous.len(), 19);
        assert_eq!(
            (previous[0].display_round, previous[0].total_damage()),
            (1, 120.)
        );
        assert_eq!(previous[1].display_round, 3);
        assert_eq!(previous.last().unwrap().display_round, 20);
    }

    #[test]
    fn resuming_a_later_marker_does_not_advance_file_progress() {
        let now = Instant::now();
        let later = now + Duration::from_secs(2);
        let mut board = Board::new(Some(Duration::from_secs(1)));
        observe(&mut board, live(1, 1), 1., 100., now);
        let mut carry = frame(event(2, 1, Phase::Settling), 2., 100.);
        carry["counters_carried_forward"] = true.into();
        board.observe(serde_json::from_value(carry).unwrap(), now);
        board.take_prior();
        board.follow(live(4, 2), now);
        board.follow(event(5, 0, Phase::Spectating), now);
        assert!(board.expire(later));
        board.follow(live(6, 2), later);
        assert!(board.take_prior().is_empty());
        observe(&mut board, event(3, 1, Phase::Settling), 2., 120., later);
        observe(&mut board, live(4, 2), 1., 50., later);
        assert!(board.is_empty());
        let result = board.take_prior();
        assert_eq!(result.len(), 1);
        assert_eq!(
            (result[0].display_round, result[0].total_damage()),
            (1, 120.)
        );
        observe(&mut board, live(6, 2), 3., 75., later);
        assert_eq!(board.total_damage(), 75.);
        assert_eq!(board.recent_dps(), None);
    }

    #[test]
    fn expiry_does_not_discard_a_correction_or_restart_the_widget() {
        for late in [false, true] {
            for next in [false, true] {
                for status_first in [false, true] {
                    for total in [600.0, 601.0] {
                        let now = Instant::now();
                        let deadline = now + Duration::from_secs(1);
                        let mut board = Board::new(Some(Duration::from_secs(1)));
                        observe(&mut board, event(1, 1, Phase::Settling), 10.0, 600.0, now);
                        assert!(board.take_prior().is_empty());
                        board.follow(event(2, 0, Phase::Rechecking), now);
                        if late {
                            assert!(board.expire(deadline));
                            assert!(board.take_prior().is_empty());
                        }
                        let mut end = event(3, 1, Phase::Settling);
                        end.estimated = true;
                        let b = live(4, 2);
                        let time = if late {
                            deadline + Duration::from_millis(500)
                        } else {
                            deadline
                        };
                        if status_first {
                            board.follow(end, time);
                            if next {
                                board.follow(b, time);
                            }
                        }
                        observe(&mut board, end, 10.0, total, time);
                        if next {
                            observe(&mut board, b, 1.0, 9.0, time);
                        }
                        if !status_first {
                            board.follow(end, time);
                            if next {
                                board.follow(b, time);
                            }
                        }
                        board.expire(time);
                        let updates = board.take_prior();
                        assert_eq!(updates.len(), 1);
                        let entry =
                            live_snapshot(&updates[0], "waitingBattle", None, 1, str::to_owned);
                        assert!(entry.archive_only);
                        assert_eq!(
                            (
                                entry.round,
                                entry.total,
                                entry.total_healing,
                                entry.estimated
                            ),
                            (Some(1), Some(total), Some(total / 4.0), Some(true))
                        );
                        assert_eq!(entry.group_state, Some("ended"));
                        assert!(board.take_prior().is_empty());
                        assert_eq!(board.is_empty(), !next);
                        if next {
                            assert_eq!(board.total_damage(), 9.0);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_same_clock_carried_end_preserves_the_measured_point_without_a_rate() {
        let now = Instant::now();
        let mut board = Board::new(None);
        for n in 1..=3 {
            observe(&mut board, live(n, 1), n as f64, n as f64 * 100.0, now);
        }
        let mut end = frame(event(4, 1, Phase::Settling), 3.0, 300.0);
        end["counters_carried_forward"] = true.into();
        board.observe(serde_json::from_value(end).unwrap(), now);
        assert_eq!(board.samples().len(), 4);
        assert_eq!(rate_for(board.samples(), 2, None, false), Some(100.0));
        assert_eq!(rate_for(board.samples(), 2, None, true), Some(25.0));
        assert_eq!((board.recent_dps(), board.average_dps()), (None, None));
    }

    #[test]
    fn queued_groups_expire_on_the_correct_deadline_before_a_file_first_start() {
        let keep = Duration::from_secs(1);
        for (include_a, read_a) in [(false, false), (true, true), (true, false)] {
            let mut board = Board::new(Some(keep));
            let now = Instant::now();
            let a = event(1, 1, Phase::Capturing);
            let aa = event(2, 1, Phase::Capturing);
            let b = event(5, 2, Phase::Capturing);
            let bb = event(6, 2, Phase::Capturing);
            if include_a {
                board.follow(a, now);
                board.follow(aa, now);
                if read_a {
                    observe(&mut board, a, 1.0, 100.0, now);
                    observe(&mut board, aa, 6.0, 600.0, now);
                }
                board.follow(event(3, 0, Phase::Loading), now);
                board.follow(event(4, 0, Phase::Starting), now);
                if read_a {
                    assert_eq!(board.rows()[0].damage, 600.0);
                }
            }
            board.follow(b, now);
            board.follow(bb, now);
            board.follow(event(7, 0, Phase::Preparing), now);
            if include_a && !read_a {
                observe(&mut board, a, 1.0, 100.0, now);
                observe(&mut board, aa, 6.0, 600.0, now);
            }
            observe(&mut board, b, 1.0, 9.0, now);
            observe(&mut board, bb, 2.0, 11.0, now);
            let last = &board.rows()[0];
            assert_eq!((last.damage, last.dps, last.hps), (11.0, None, None));
            assert!(board.placement().is_none());
            assert!(!board.expire(now + keep - Duration::from_millis(1)));
            assert!(board.expire(now + keep));
            board.follow(event(8, 0, Phase::Starting), now + keep);
            assert!(board.is_empty());
            assert_eq!(snapshot(&board).round, None);
            let c = event(9, 3, Phase::Capturing);
            observe(&mut board, c, 1.0, 19.0, now + keep);
            board.follow(c, now + keep);
            let next = &board.rows()[0];
            assert_eq!((next.damage, next.dps, next.hps), (19.0, None, None));
            assert_eq!(snapshot(&board).group_state, Some("active"));
        }
    }

    #[test]
    fn v5_instances_resolve_duplicate_operators_and_teammates_independently() {
        let mut board = Board::new(None);
        let now = Instant::now();
        let make = |seq: u64, t: f64, a: f64, b: f64, mate: f64| -> Entry {
            serde_json::from_value(serde_json::json!({
                "schema_version": SCHEMA_VERSION,
                "stream_id": 1,
                "sequence": seq,
                "round_marker": 7,
                "game_seconds": t,
                "ended": false,
                "counters_carried_forward": false,
                "estimated": false,
                "local_seat": 1,
                "operators": {
                    "char_103_angel": {
                        "physical": a + b, "arts": 0.0, "true_damage": 0.0,
                        "elemental": 0.0, "healing": 0.0
                    }
                },
                "instances": [
                    {
                        "key": "char_103_angel", "card_uid": 101, "player_index": 1,
                        "physical": a, "arts": 0.0, "true_damage": 0.0,
                        "elemental": 0.0, "healing": 0.0
                    },
                    {
                        "key": "char_103_angel", "card_uid": 102, "player_index": 1,
                        "physical": b, "arts": 0.0, "true_damage": 0.0,
                        "elemental": 0.0, "healing": 0.0
                    },
                    {
                        "key": "char_103_angel", "card_uid": 201, "player_index": 2,
                        "physical": mate, "arts": 0.0, "true_damage": 0.0,
                        "elemental": 0.0, "healing": 10.0
                    }
                ],
                "board": {
                    "level": "Activities/ACT3AUTOCHESS/level_act3autochess_m01",
                    "width": 55,
                    "height": 36,
                    "units": [
                        { "key": "char_103_angel", "col": 3, "row": 5, "height": 1, "card_uid": 101, "player_index": 1 },
                        { "key": "char_103_angel", "col": 4, "row": 5, "height": 1, "card_uid": 102, "player_index": 1 },
                        { "key": "char_103_angel", "col": 8, "row": 5, "height": 1, "card_uid": 201, "player_index": 2 }
                    ]
                }
            }))
            .unwrap()
        };
        let e1 = event(1, 7, Phase::Capturing);
        let e2 = event(2, 7, Phase::Capturing);
        board.follow(e1, now);
        board.observe(make(1, 1.0, 100.0, 20.0, 50.0), now);
        board.follow(e2, now);
        board.observe(make(2, 3.0, 300.0, 100.0, 150.0), now);

        let targets = board.head_targets();
        assert_eq!(targets.len(), 3);
        let by_uid = |uid: u32| {
            targets
                .iter()
                .find(|(u, _, _)| u.card_uid == Some(uid))
                .expect("instance target")
        };
        let (_, first, c1) = by_uid(101);
        assert_eq!(*c1, 1);
        assert_eq!(first.damage, 300.0);
        assert!((first.share - 0.75).abs() < 1e-9);
        assert_eq!(first.dps, Some(100.0));

        let (_, second, c2) = by_uid(102);
        assert_eq!(*c2, 1);
        assert_eq!(second.damage, 100.0);
        assert!((second.share - 0.25).abs() < 1e-9);
        assert_eq!(second.dps, Some(40.0));

        let (_, mate, cm) = by_uid(201);
        assert_eq!(*cm, 1);
        assert_eq!(mate.damage, 150.0);
        assert!((mate.share - 1.0).abs() < 1e-9);
        assert_eq!(mate.dps, Some(50.0));
        assert_eq!(mate.healing, 10.0);
    }

    #[test]
    fn head_targets_never_attribute_local_totals_to_teammate_tiles_without_instances() {
        let mut board = Board::new(None);
        let now = Instant::now();
        let entry: Entry = serde_json::from_value(serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "stream_id": 1,
            "sequence": 1,
            "round_marker": 9,
            "game_seconds": 4.0,
            "ended": false,
            "counters_carried_forward": false,
            "estimated": false,
            "local_seat": 1,
            "operators": {
                "char_103_angel": {
                    "physical": 400.0, "arts": 0.0, "true_damage": 0.0,
                    "elemental": 0.0, "healing": 0.0
                }
            },
            "board": {
                "level": "Activities/ACT3AUTOCHESS/level_act3autochess_m01",
                "width": 55,
                "height": 36,
                "units": [
                    { "key": "char_103_angel", "col": 3, "row": 5, "height": 1, "card_uid": 101, "player_index": 1 },
                    { "key": "char_103_angel", "col": 4, "row": 5, "height": 1, "card_uid": 102, "player_index": 1 },
                    { "key": "char_103_angel", "col": 8, "row": 5, "height": 1, "card_uid": 201, "player_index": 2 }
                ]
            }
        }))
        .unwrap();
        let e1 = event(1, 9, Phase::Capturing);
        board.follow(e1, now);
        board.observe(entry, now);

        let targets = board.head_targets();
        assert_eq!(targets.len(), 2);
        assert!(targets.iter().all(|(u, row, copies)| {
            u.player_index == Some(1) && row.damage == 400.0 && *copies == 2
        }));
    }

    /// Two local copies and a teammate's, of one operator. Only copy 101 has dealt damage.
    fn shared_board() -> serde_json::Value {
        serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "stream_id": 1,
            "sequence": 1,
            "round_marker": 9,
            "game_seconds": 4.0,
            "ended": false,
            "counters_carried_forward": false,
            "estimated": false,
            "local_seat": 1,
            "operators": {
                "char_103_angel": {
                    "physical": 400.0, "arts": 0.0, "true_damage": 0.0,
                    "elemental": 0.0, "healing": 0.0
                }
            },
            "instances": [
                {
                    "key": "char_103_angel", "card_uid": 101, "player_index": 1,
                    "physical": 400.0, "arts": 0.0, "true_damage": 0.0,
                    "elemental": 0.0, "healing": 0.0
                }
            ],
            "board": {
                "level": "Activities/ACT3AUTOCHESS/level_act3autochess_m01",
                "width": 55,
                "height": 36,
                "units": [
                    { "key": "char_103_angel", "col": 3, "row": 30, "height": 0, "card_uid": 101, "player_index": 1 },
                    { "key": "char_103_angel", "col": 4, "row": 30, "height": 0, "card_uid": 102, "player_index": 1 },
                    { "key": "char_103_angel", "col": 40, "row": 2, "height": 0, "card_uid": 201, "player_index": 2 }
                ]
            }
        })
    }

    fn observed(entry: serde_json::Value) -> Board {
        let now = Instant::now();
        let mut board = Board::new(None);
        board.follow(event(1, 9, Phase::Capturing), now);
        board.observe(serde_json::from_value(entry).unwrap(), now);
        board
    }

    #[test]
    fn a_copy_without_an_instance_record_never_shows_its_siblings_damage() {
        let board = observed(shared_board());
        let targets = board.head_targets();
        assert_eq!(targets.len(), 1);
        let (unit, row, copies) = &targets[0];
        assert_eq!((unit.card_uid, row.damage, *copies), (Some(101), 400.0, 1));

        // An explicit zero is a measurement.
        let mut entry = shared_board();
        let mut zero = entry["instances"][0].clone();
        zero["card_uid"] = 102.into();
        zero["physical"] = 0.0.into();
        entry["instances"].as_array_mut().unwrap().push(zero);
        let board = observed(entry);
        let targets = board.head_targets();
        assert_eq!(targets.len(), 2);
        assert_eq!((targets[1].1.damage, targets[1].2), (0.0, 1));
    }

    #[test]
    fn only_local_tiles_count_as_copies_and_reach_the_gui() {
        let board = observed(shared_board());
        assert_eq!(board.unit_copies("char_103_angel"), 2);
        let sent = snapshot(&board).board.unwrap();
        assert!(sent.units.iter().all(|unit| unit.player_index == Some(1)));
        assert_eq!(sent.units.len(), 2);
        // Exact per-instance labels still need the whole board.
        assert_eq!(board.placement().unwrap().units.len(), 3);
    }

    #[test]
    fn tiles_of_a_named_seat_are_not_local_while_the_local_seat_is_unknown() {
        let mut entry = shared_board();
        entry.as_object_mut().unwrap().remove("local_seat");
        entry.as_object_mut().unwrap().remove("instances");
        entry["board"]["units"][0]
            .as_object_mut()
            .unwrap()
            .remove("player_index");
        let board = observed(entry);
        let targets = board.head_targets();
        assert_eq!(targets.len(), 1);
        assert_eq!((targets[0].0.card_uid, targets[0].2), (Some(101), 1));
    }

    #[test]
    fn the_camera_key_covers_only_local_tiles() {
        let key = |entry| observed(entry).keyed_placement().unwrap().0;
        let mut alone = shared_board();
        alone["board"]["units"].as_array_mut().unwrap().pop();
        assert_eq!(key(shared_board()), key(alone));
        let mut moved = shared_board();
        moved["board"]["units"][1]["col"] = 5.into();
        assert_ne!(key(shared_board()), key(moved));
    }

    #[test]
    fn a_frame_camera_reaches_the_overlay_but_not_the_gui() {
        let mut entry = shared_board();
        entry["board"]["camera"] = serde_json::json!({
            "position": [-22.4, -19.51, -9.26],
            "rotation": [-0.258_819, 0.0, 0.0, 0.965_925_9],
            "vertical_fov": 40.0
        });
        let board = observed(entry);
        assert!(board.placement().unwrap().camera.is_some());
        assert!(snapshot(&board).board.unwrap().camera.is_none());
    }

    #[test]
    fn rejects_invalid_v5_instance_and_seat_fields() {
        let base = serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "stream_id": 1,
            "sequence": 1,
            "round_marker": 1,
            "game_seconds": 1.0,
            "ended": false,
            "counters_carried_forward": false,
            "estimated": false,
            "local_seat": 1,
            "operators": {
                "char_103_angel": {
                    "physical": 10.0, "arts": 0.0, "true_damage": 0.0,
                    "elemental": 0.0, "healing": 0.0
                }
            }
        });
        let bad_cases = [
            {
                let mut v = base.clone();
                v["local_seat"] = 0.into();
                v
            },
            {
                let mut v = base.clone();
                v["instances"] = serde_json::json!([
                    {"key":"char_103_angel","card_uid":101,"player_index":1,"physical":5.0,"arts":0.0,"true_damage":0.0,"elemental":0.0,"healing":0.0},
                    {"key":"char_103_angel","card_uid":101,"player_index":1,"physical":5.0,"arts":0.0,"true_damage":0.0,"elemental":0.0,"healing":0.0}
                ]);
                v
            },
            {
                let mut v = base.clone();
                v["instances"] = serde_json::json!([
                    {"key":"char_103_angel","card_uid":0,"player_index":1,"physical":5.0,"arts":0.0,"true_damage":0.0,"elemental":0.0,"healing":0.0}
                ]);
                v
            },
            {
                let mut v = base.clone();
                v["instances"] = serde_json::json!([
                    {"key":"char_103_angel","card_uid":101,"player_index":1,"physical":-1.0,"arts":0.0,"true_damage":0.0,"elemental":0.0,"healing":0.0}
                ]);
                v
            },
        ];
        for bad in bad_cases {
            let mut line = serde_json::to_vec(&bad).unwrap();
            line.push(b'\n');
            let mut input = Input::default();
            assert!(input.feed(&line, |_| {}).is_err(), "accepted invalid {bad}");
        }
    }

    #[test]
    fn display_rows_split_duplicate_local_instances_with_stable_numbering() {
        let mut board = Board::new(None);
        let now = Instant::now();
        let ev = fixture::event(1, 1, Phase::Capturing);
        let mut row = fixture::frame(ev, 2.0, 450.0);
        row["local_seat"] = 1.into();
        row["operators"] = serde_json::json!({
            "char_103_angel": {"physical": 450.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            "char_002_amiya": {"physical": 0.0, "arts": 200.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        });
        row["instances"] = serde_json::json!([
            {"key": "char_103_angel", "card_uid": 102, "player_index": 1, "physical": 300.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            {"key": "char_103_angel", "card_uid": 101, "player_index": 1, "physical": 150.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            {"key": "char_002_amiya", "card_uid": 201, "player_index": 1, "physical": 0.0, "arts": 200.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            {"key": "char_103_angel", "card_uid": 999, "player_index": 2, "physical": 900.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        ]);
        board.follow(ev, now);
        let mut input = Input::default();
        input
            .feed(format!("{row}\n").as_bytes(), |entry| board.observe(entry, now))
            .unwrap();

        let rows = board.display_rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].key, "char_103_angel");
        assert_eq!(rows[0].card_uid, Some(102));
        assert_eq!(rows[0].instance_index, Some(2));
        assert_eq!(rows[0].damage, 300.0);

        assert_eq!(rows[1].key, "char_002_amiya");
        assert_eq!(rows[1].card_uid, Some(201));
        assert_eq!(rows[1].instance_index, None);
        assert_eq!(rows[1].damage, 200.0);

        assert_eq!(rows[2].key, "char_103_angel");
        assert_eq!(rows[2].card_uid, Some(101));
        assert_eq!(rows[2].instance_index, Some(1));
        assert_eq!(rows[2].damage, 150.0);

        let snap = live_snapshot(&board, "live", None, 1, |k| k.to_owned());
        assert_eq!(snap.rows[0].id, "char_103_angel#102");
        assert_eq!(snap.rows[0].name, "char_103_angel #2");
        assert_eq!(snap.rows[0].card_uid, Some(102));
        assert_eq!(snap.rows[1].id, "char_002_amiya#201");
        assert_eq!(snap.rows[1].name, "char_002_amiya");
        assert_eq!(snap.rows[2].id, "char_103_angel#101");
        assert_eq!(snap.rows[2].name, "char_103_angel #1");
        assert_eq!(snap.rows[2].card_uid, Some(101));
    }

    #[test]
    fn display_rows_keep_aggregate_when_instances_diverge_or_are_incomplete() {
        let mut board = Board::new(None);
        let now = Instant::now();
        let ev = fixture::event(1, 1, Phase::Capturing);
        // Case 1: carried-forward settlement aggregate = 100, while hook instances updated to 80 + 70 = 150.
        let mut row = fixture::frame(ev, 2.0, 100.0);
        row["local_seat"] = 1.into();
        row["operators"] = serde_json::json!({
            "char_103_angel": {"physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            "char_002_amiya": {"physical": 0.0, "arts": 1000.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        });
        // Case 2: incomplete mid-round attach for char_002_amiya (aggregate 1000 vs single instance 200).
        row["instances"] = serde_json::json!([
            {"key": "char_103_angel", "card_uid": 101, "player_index": 1, "physical": 80.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            {"key": "char_103_angel", "card_uid": 102, "player_index": 1, "physical": 70.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            {"key": "char_002_amiya", "card_uid": 201, "player_index": 1, "physical": 0.0, "arts": 200.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        ]);
        board.follow(ev, now);
        let mut input = Input::default();
        input
            .feed(format!("{row}\n").as_bytes(), |entry| board.observe(entry, now))
            .unwrap();

        let rows = board.display_rows();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.card_uid.is_none()));
        assert_eq!(rows[0].key, "char_002_amiya");
        assert_eq!(rows[0].damage, 1000.0);
        assert_eq!(rows[1].key, "char_103_angel");
        assert_eq!(rows[1].damage, 100.0);
        let share_sum: f64 = rows.iter().map(|r| r.share).sum();
        assert!((share_sum - 1.0).abs() < 1e-9);

        // Mixed reconciliation case 1: A matches (100 == 100), B mismatches (150 != 100).
        // Both displayed rows must share one denominator (200 -> 50% + 50%, not 40% + 50%).
        let mut mixed1 = Board::new(None);
        let mut r1 = fixture::frame(ev, 3.0, 200.0);
        r1["local_seat"] = 1.into();
        r1["operators"] = serde_json::json!({
            "char_a": {"physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            "char_b": {"physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        });
        r1["instances"] = serde_json::json!([
            {"key": "char_a", "card_uid": 1, "player_index": 1, "physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            {"key": "char_b", "card_uid": 2, "player_index": 1, "physical": 150.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        ]);
        mixed1.follow(ev, now);
        let mut in1 = Input::default();
        in1.feed(format!("{r1}\n").as_bytes(), |entry| mixed1.observe(entry, now))
            .unwrap();
        let rows1 = mixed1.display_rows();
        assert_eq!(rows1.len(), 2);
        assert!((rows1[0].share - 0.5).abs() < 1e-9);
        assert!((rows1[1].share - 0.5).abs() < 1e-9);

        // Mixed reconciliation case 2: A within tolerance (102 vs 100), B rejected (20 vs 100).
        // Displayed rows are 102 and 100 -> unified denominator 202, sum == 100% (not 101%).
        let mut mixed2 = Board::new(None);
        let mut r2 = fixture::frame(ev, 4.0, 200.0);
        r2["local_seat"] = 1.into();
        r2["operators"] = serde_json::json!({
            "char_a": {"physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            "char_b": {"physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        });
        r2["instances"] = serde_json::json!([
            {"key": "char_a", "card_uid": 1, "player_index": 1, "physical": 102.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0},
            {"key": "char_b", "card_uid": 2, "player_index": 1, "physical": 20.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 0.0}
        ]);
        mixed2.follow(ev, now);
        let mut in2 = Input::default();
        in2.feed(format!("{r2}\n").as_bytes(), |entry| mixed2.observe(entry, now))
            .unwrap();
        let rows2 = mixed2.display_rows();
        assert_eq!(rows2.len(), 2);
        let sum2: f64 = rows2.iter().map(|r| r.share).sum();
        assert!((sum2 - 1.0).abs() < 1e-9);
        assert!((rows2[0].share - 102.0 / 202.0).abs() < 1e-9);
        assert!((rows2[1].share - 100.0 / 202.0).abs() < 1e-9);

        // Mixed healing reconciliation: A & B aggregates 100/100 (damage/healing); instance
        // healing 102 (accepted within tolerance) vs 20 (rejected -> falls back to 100).
        // Wire snapshot keeps authoritative totalHealing = 200 while rows carry unified
        // healingShare over displayed sum 202 (102/202 + 100/202 == 1.0, matching overlay).
        let mut mixed_heal = Board::new(None);
        let mut r3 = fixture::frame(ev, 5.0, 200.0);
        r3["local_seat"] = 1.into();
        r3["operators"] = serde_json::json!({
            "char_a": {"physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 100.0},
            "char_b": {"physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 100.0}
        });
        r3["instances"] = serde_json::json!([
            {"key": "char_a", "card_uid": 1, "player_index": 1, "physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 102.0},
            {"key": "char_b", "card_uid": 2, "player_index": 1, "physical": 100.0, "arts": 0.0, "true_damage": 0.0, "elemental": 0.0, "healing": 20.0}
        ]);
        mixed_heal.follow(ev, now);
        let mut in3 = Input::default();
        in3.feed(format!("{r3}\n").as_bytes(), |entry| {
            mixed_heal.observe(entry, now)
        })
        .unwrap();
        let snap3 = live_snapshot(&mixed_heal, "live", None, 1, |k| k.to_owned());
        assert_eq!(snap3.total_healing, Some(200.0));
        assert_eq!(snap3.rows.len(), 2);
        let hs_a = snap3.rows[0].healing_share.expect("row A healing_share");
        let hs_b = snap3.rows[1].healing_share.expect("row B healing_share");
        assert!((hs_a - 102.0 / 202.0).abs() < 1e-9);
        assert!((hs_b - 100.0 / 202.0).abs() < 1e-9);
        assert!((hs_a + hs_b - 1.0).abs() < 1e-9);
    }

    #[test]
    fn next_collector_isolates_disconnect_and_round_watermarks_while_keeping_monotonic_rounds() {
        let now = Instant::now();
        let tile = serde_json::json!({
            "level": "garrison",
            "width": 55,
            "height": 36,
            "units": [{"key": "char_103_angel", "col": 39, "row": 30, "height": 0, "player_index": 1, "card_uid": 101}]
        });

        // Scenario 1: old collector emitted only Loading on stream 1 and disconnected (`u64::MAX`).
        let mut board = Board::new(None);
        board.follow(fixture::event(1, 0, Phase::Loading), now);
        board.disconnect(1, now);
        board = board.next_collector();

        let ev1 = fixture::event(1, 1, Phase::Capturing);
        let mut frame1 = fixture::frame(ev1, 1.0, 9.0);
        frame1["board"] = tile.clone();
        board.follow(ev1, now);
        let mut input = Input::default();
        input
            .feed(format!("{frame1}\n").as_bytes(), |entry| board.observe(entry, now))
            .unwrap();
        assert!(board.active());
        assert_eq!(board.total_damage(), 9.0);
        assert!(board.placement().is_some());
        let (phase, _) = crate::status::live_phase(&board, true, false, None, None);
        assert_eq!(phase, "live");

        // Scenario 2: old collector reached round 7 with damage 700; replacement starts at stream 1 round 1 with damage 9.
        let mut live_out = LiveOutput::default();
        let mut emitted = Vec::new();
        let mut old = Board::new(None);
        let ev7 = fixture::event(1, 7, Phase::Capturing);
        let frame7 = fixture::frame(ev7, 10.0, 700.0);
        old.follow(ev7, now);
        let mut input7 = Input::default();
        input7
            .feed(format!("{frame7}\n").as_bytes(), |entry| old.observe(entry, now))
            .unwrap();
        live_out.emit(&mut old, None, ("live", None), |k| k.to_owned(), |l| emitted.push(l));

        let mut next = old.next_collector();
        live_out.on_collector_switch();
        live_out.emit(&mut next, None, ("starting", None), |k| k.to_owned(), |l| emitted.push(l));

        let ev_new = fixture::event(1, 1, Phase::Capturing);
        let frame_new = fixture::frame(ev_new, 1.0, 9.0);
        next.follow(ev_new, now);
        let mut input_new = Input::default();
        input_new
            .feed(format!("{frame_new}\n").as_bytes(), |entry| next.observe(entry, now))
            .unwrap();
        live_out.emit(&mut next, None, ("live", None), |k| k.to_owned(), |l| emitted.push(l));

        let parsed: Vec<serde_json::Value> = emitted
            .iter()
            .map(|l| serde_json::from_str(l.strip_prefix("live ").unwrap()).unwrap())
            .collect();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0]["round"], 7);
        assert_eq!(parsed[0]["total"], 700.0);
        assert_eq!(parsed[2]["round"], 8);
        assert_eq!(parsed[2]["total"], 9.0);
        assert!(parsed[0]["revision"].as_u64().unwrap() < parsed[1]["revision"].as_u64().unwrap());
        assert!(parsed[1]["revision"].as_u64().unwrap() < parsed[2]["revision"].as_u64().unwrap());
        assert!(parsed[2]["rateSegment"].as_u64().unwrap() > parsed[0]["rateSegment"].as_u64().unwrap());
    }

    #[test]
    fn paused_unsettled_round_retires_to_archive_once_before_collector_switch() {
        let now = Instant::now();
        let mut live_out = LiveOutput::default();
        let mut emitted = Vec::new();
        let mut board = Board::new(None);
        let mut input = Input::default();

        // Round 7 reaches 600, then user pauses display.
        let ev1 = fixture::event(1, 7, Phase::Capturing);
        let f600 = fixture::frame(ev1, 10.0, 600.0);
        board.follow(ev1, now);
        input
            .feed(format!("{f600}\n").as_bytes(), |entry| board.observe(entry, now))
            .unwrap();
        live_out.emit(&mut board, None, ("live", None), |k| k.to_owned(), |l| emitted.push(l));

        let paused = board.freeze();
        live_out.emit(
            &mut board,
            Some(&paused),
            ("paused", None),
            |k| k.to_owned(),
            |l| emitted.push(l),
        );

        // While paused, unsettled Round 7 frame 700 arrives, then fallback switches collector.
        let ev2 = fixture::event(2, 7, Phase::Capturing);
        let f700 = fixture::frame(ev2, 12.0, 700.0);
        board.follow(ev2, now);
        input
            .feed(format!("{f700}\n").as_bytes(), |entry| board.observe(entry, now))
            .unwrap();
        live_out.emit(
            &mut board,
            Some(&paused),
            ("paused", None),
            |k| k.to_owned(),
            |l| emitted.push(l),
        );

        // Retire before swapping boards (as `App::switch_collector` does).
        board.retire_for_switch();
        live_out.emit(
            &mut board,
            Some(&paused),
            ("paused", None),
            |k| k.to_owned(),
            |l| emitted.push(l),
        );

        let mut next = board.next_collector();
        live_out.on_collector_switch();
        let ev_new = fixture::event(1, 1, Phase::Capturing);
        let f9 = fixture::frame(ev_new, 1.0, 9.0);
        next.follow(ev_new, now);
        let mut input_new = Input::default();
        input_new
            .feed(format!("{f9}\n").as_bytes(), |entry| next.observe(entry, now))
            .unwrap();
        live_out.emit(
            &mut next,
            None,
            ("live", None),
            |k| k.to_owned(),
            |l| emitted.push(l),
        );

        let parsed: Vec<serde_json::Value> = emitted
            .iter()
            .map(|l| serde_json::from_str(l.strip_prefix("live ").unwrap()).unwrap())
            .collect();
        // Exactly one real waitingBattle/archiveOnly retirement carrying Round 7 total 700.
        let retired_700: Vec<&serde_json::Value> = parsed
            .iter()
            .filter(|s| {
                s["archiveOnly"] == true
                    && s["phase"] == "waitingBattle"
                    && s["round"] == 7
                    && s["total"] == 700.0
            })
            .collect();
        assert_eq!(retired_700.len(), 1, "emitted: {parsed:?}");
        let last = parsed.last().unwrap();
        assert_eq!(last["round"], 8);
        assert_eq!(last["total"], 9.0);
    }
}
