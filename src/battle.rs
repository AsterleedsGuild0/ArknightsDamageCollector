mod garrison;

use crate::protocol::{CameraPose, MAX_SAMPLE_GAP_SECONDS, Phase, board_key};
use garrison::{Engagement, Local, View};
use std::collections::{BTreeMap, HashMap, btree_map::Entry};
use std::io::{self, ErrorKind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::record::{Board, Frame, OperatorDamage, UnitTile};

const ROOT_RVA: u64 = 147_274_440;
const LAZY_ROOT: u64 = 0x2000_0001 | (45_929 << 1);
const ADDRESS_MIN: u64 = 0x1_0000;
const ADDRESS_LIMIT: u64 = 0x7fff_ffff_ffff;
const CLASS_PARENT: u64 = 88;
const STATIC_FIELDS: u64 = 184;
const NATIVE: u64 = 16;
/// The logger selects a map side, not necessarily the local player's.
const PLAYER_SIDE: u64 = 24;
const LOGGER: u64 = 224;
const LEVEL: u64 = 352;
const GAME_MODE: u64 = 376;
const STATE: u64 = 552;
const CLOCK: u64 = 20;
const OWNER: u64 = 24;
const STATS: u64 = 48;
const ROWS: u64 = 48;
const DAMAGE: u64 = 56;
const LIST_HEAD: u64 = 16;
const ARRAY_LENGTH: u64 = 24;
const ARRAY_DATA: u64 = 32;
const MAX_ROWS: usize = 128;
const ROW_SIZE: usize = 16;
const MAX_KEY: usize = 110;
const MAX_SECONDS: i64 = 259_200;
const SECOND: i64 = 1 << 32;
/// `BattleController.m_mapData`, `.<unitManager>k__BackingField` and `.<levelId>k__BackingField`.
const MAP_DATA: u64 = 360;
const UNIT_MANAGER: u64 = 704;
const LEVEL_ID: u64 = 720;
/// `MapData.map` (`Int16[,]`, row-major tile indices) and `MapData.tiles` (`TileData[]`).
const MAP_GRID: u64 = 16;
const MAP_TILES: u64 = 24;
const ARRAY_BOUNDS: u64 = 16;
/// `UnitManager.<characters>k__BackingField`, `UnorderedArray<T>.m_items` and `.<count>`.
const CHARACTERS: u64 = 24;
const UNIT_ITEMS: u64 = 16;
const UNIT_COUNT: u64 = 32;
/// `Unit.<playerSide>k__BackingField`, `Unit.<id>k__BackingField`, `Character.m_rootTile`.
const UNIT_SIDE: u64 = 32;
const UNIT_ID: u64 = 328;
const ROOT_TILE: u64 = 976;
/// `Tile._data` and `TileData.heightType`.
const TILE_DATA: u64 = 80;
const HEIGHT_TYPE: u64 = 24;
const MAX_UNITS: u64 = 1024;
const MAX_MAP_SIDE: u64 = 128;
const MAX_LEVEL: usize = 160;
/// Parents followed when checking that a class derives from another.
const MAX_DERIVATION: usize = 8;
/// `CameraController` TypeInfo, active Unity camera and cached render pose.
const CAMERA_RVA: u64 = 0x8cffe50;
const ACTIVE_CAMERA: u64 = 0x18;
const CAMERA_POSE: u64 = 0xd8;
/// `BattleController` up to `LEVEL_ID`: its identity and the references its derivations
/// follow, in one read.
const CONTROLLER_FIELDS: usize = LEVEL_ID as usize + 8;

pub(crate) trait Memory {
    fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()>;
}

#[derive(Clone, Copy)]
pub(crate) struct Image {
    pub base: u64,
    pub size: u64,
}

impl Image {
    fn battle_root(self) -> io::Result<u64> {
        require(
            pointer(self.base)
                && self.size >= ROOT_RVA + 8
                && self.size <= ADDRESS_LIMIT - self.base,
            "battle root outside module",
        )?;
        Ok(self.base + ROOT_RVA)
    }
}

pub(crate) enum Snapshot {
    Waiting,
    State(Phase),
    Live(Frame),
    /// Counters were valid, but the local view was lost during the later placement read.
    Interrupted(Frame),
    /// The game updated the battle clock or a collection while it was being read (see `torn`).
    /// Nothing was observed or invalidated: drop the read like a missed poll.
    Skipped,
}

/// IL2CPP classes live as long as the process and never change their names. Whether a class
/// pointer has a name is checked once; later objects of that class cost one read, not four.
/// Type metadata links (a TypeInfo slot, a class's parent and static storage) never change
/// once set, so each is read until it holds a value.
#[derive(Default)]
struct Classes {
    names: Mutex<HashMap<(u64, &'static str, &'static str), bool>>,
    links: Mutex<HashMap<u64, u64>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    controller: u64,
    native: u64,
    level: u64,
    mode: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CounterSource {
    logger: u64,
    stats: u64,
    rows: u64,
}

/// A board and what it relies on: the deployments, whose change is a torn read, and the map,
/// its source and the card index, whose change leaves the board out.
struct Placement {
    board: Board,
    deployments: Vec<Record>,
    sources: Vec<Record>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CameraScope {
    root: u64,
    identity: Identity,
    /// The rest of the verified battle: its type links, mode class, clock storage and state.
    class: u64,
    parent: u64,
    singleton: u64,
    mode_class: u64,
    statics: u64,
    state: u32,
    side: u32,
    local: Local,
    round: u64,
    key: u64,
}

/// A nonempty placement verified by statistics, which re-verify ownership and the formation
/// at every poll and replace or revoke the target. Contains no pose and owns no memory handle.
pub(crate) struct CameraTarget {
    scope: CameraScope,
    classes: Arc<Classes>,
    // Statistics and camera checks can finish out of order. Keep both clocks monotonic
    // without replacing the target or invalidating the pose on each forward tick.
    // Taking the floor permanently revokes this target, including in-flight reads.
    floor: Mutex<Option<(u32, i64)>>,
}

impl CameraTarget {
    pub(crate) fn board_key(&self) -> u64 {
        self.scope.key
    }

    pub(crate) fn round_marker(&self) -> u64 {
        self.scope.round
    }

    pub(crate) fn read(
        &self,
        memory: &impl Memory,
        image: Image,
    ) -> io::Result<Option<CameraPose>> {
        let root = image.battle_root()?;
        let scope = &self.scope;
        require(root == scope.root, "camera battle image changed")?;
        let reader = Reader {
            memory,
            classes: &self.classes,
            session: None,
        };
        let (frame, time) = self
            .floor
            .lock()
            .unwrap()
            .ok_or_else(|| invalid("camera target revoked"))?;
        // The clock before the pose: the final check rejects a rewind during this read too.
        let tick = reader.bytes::<12>(scope.statics, CLOCK)?;
        require(
            word32(&tick) >= frame && word64(&tick[4..]) as i64 >= time,
            "camera battle changed",
        )?;
        let battle = Battle {
            root,
            class: scope.class,
            parent: scope.parent,
            singleton: scope.singleton,
            identity: scope.identity,
            mode_class: scope.mode_class,
            statics: scope.statics,
            tick,
            state: scope.state,
            side: scope.side,
        };
        // Between statistics polls, a switch of the viewed seat or of the garrison state must
        // still hide the labels at once. Check around the pose, even after a failed one: the
        // fixed fallback also requires the local view. The battle's identity, side and clock
        // are checked once, after the pose.
        let check_view = || require(reader.same_view(&scope.local)?, "camera view changed");
        check_view()?;
        let pose = reader.camera(image).ok();
        check_view()?;
        // A forward tick is normal, including during this read. A rewind is not.
        let (frame, time) = reader.checked_clock(&battle)?;
        let mut guard = self.floor.lock().unwrap();
        let floor = guard
            .as_mut()
            .ok_or_else(|| invalid("camera target revoked"))?;
        require(
            frame >= floor.0 && time >= floor.1,
            "camera clock regressed",
        )?;
        *floor = (frame, time);
        Ok(pose)
    }
}

struct Tracking {
    // The engagement that supplied the counters. An empty settlement can
    // advance the HUD without proving that its next table belongs to us.
    id: Engagement,
    identity: Identity,
    side: u32,
    source: Option<CounterSource>,
    frame: u32,
    time: i64,
    sampled: Instant,
    settled_at: Option<Engagement>,
    estimated: bool,
    counters: BTreeMap<String, OperatorDamage>,
}

impl Tracking {
    // A list can be cleared in place. Growth elsewhere can mask a reset of one
    // counter or even the replacement of a row without a change in table size.
    fn continues(&self, operators: &BTreeMap<String, OperatorDamage>) -> bool {
        self.counters.iter().all(|(key, old)| {
            operators.get(key).is_some_and(|new| {
                new.physical >= old.physical
                    && new.arts >= old.arts
                    && new.true_damage >= old.true_damage
                    && new.elemental >= old.elemental
                    && new.healing >= old.healing
            })
        })
    }
}

#[derive(Default)]
pub(crate) struct Decoder {
    tracking: Option<Tracking>,
    round: u64,
    interrupted: bool,
    camera_target: Option<Arc<CameraTarget>>,
    // While no target is active, retain the last verified (round, frame, time).
    detached_clock: Option<(u64, u32, i64)>,
    classes: Arc<Classes>,
    plan: FetchPlan,
    /// The singleton store slot that held the garrison manager in the previous sample.
    manager_slot: Option<u64>,
    /// The keys of the counter rows the previous sample read.
    row_keys: Option<RowKeys>,
}

/// The keys of a counter row list as last read: each row's key string object and its key, if
/// it names an operator. A list whose head (with its version) and rows are unchanged was not
/// modified since, so its rows kept the same immutable strings alive: the keys still hold.
struct RowKeys {
    rows: u64,
    head: [u8; 16],
    entries: Vec<u8>,
    keys: Vec<(u64, Option<String>)>,
}

impl Decoder {
    pub(crate) fn camera_target(&self) -> Option<Arc<CameraTarget>> {
        self.camera_target.clone()
    }

    /// Standalone archival path: take the optional pose inside the frame's strict recheck.
    pub(crate) fn sample<M: Memory>(&mut self, memory: &M, image: Image) -> io::Result<Snapshot> {
        self.sample_with_camera(memory, image, true)
    }

    /// The dedicated camera reader takes its own observations, never statistics ticks.
    pub(crate) fn sample_stats(
        &mut self,
        memory: &impl Memory,
        image: Image,
    ) -> io::Result<Snapshot> {
        self.sample_with_camera(memory, image, false)
    }

    fn sample_with_camera(
        &mut self,
        memory: &impl Memory,
        image: Image,
        inline_camera: bool,
    ) -> io::Result<Snapshot> {
        let mut verified = None;
        let session = Session {
            fetched: Session::fetch(memory, &self.plan.view).into(),
            manager_slot: self.manager_slot.into(),
            row_keys: self.row_keys.take().into(),
            ..Session::default()
        };
        let result = match self.read(memory, &session, image, inline_camera, &mut verified) {
            Err(error) if torn(&error) => Ok(Snapshot::Skipped),
            result => result,
        };
        self.manager_slot = session.manager_slot.get();
        self.row_keys = session.row_keys.take();
        self.plan = session.plan();
        // The camera reader verifies its own target; a skipped read neither confirms nor revokes it.
        if !matches!(result, Ok(Snapshot::Skipped)) {
            self.update_target(verified);
        }
        if result.is_err() {
            self.interrupted = true;
        }
        result
    }

    fn update_target(&mut self, verified: Option<(CameraScope, u32, i64)>) {
        if let (Some(target), Some((scope, frame, time))) = (&self.camera_target, &verified)
            && target.scope == *scope
        {
            let mut guard = target.floor.lock().unwrap();
            let floor = guard.as_mut().expect("active camera target");
            *floor = (floor.0.max(*frame), floor.1.max(*time));
            return;
        }

        if let Some(target) = self.camera_target.take() {
            let (frame, time) = target
                .floor
                .lock()
                .unwrap()
                .take()
                .expect("active camera target");
            self.detached_clock = Some((target.scope.round, frame, time));
        }
        if let Some((scope, frame, time)) = verified {
            let floor = match self.detached_clock.take() {
                Some((round, f, t)) if round == scope.round => (f.max(frame), t.max(time)),
                _ => (frame, time),
            };
            self.camera_target = Some(Arc::new(CameraTarget {
                scope,
                classes: Arc::clone(&self.classes),
                floor: Mutex::new(Some(floor)),
            }));
        }
    }

    /// A later SETTLE may have no engagement ID. Forget a superseded group as soon
    /// as we see the new engagement, even if we only ever spectate it.
    fn interrupt(&mut self, battle: &Battle, id: Option<Engagement>) {
        self.interrupted = true;
        if self.tracking.as_ref().is_some_and(|last| {
            last.identity != battle.identity
                || id.is_some_and(|id| id != last.settled_at.unwrap_or(last.id))
        }) {
            self.tracking = None;
        }
    }

    /// SETTLE/END may arrive after the battle clock has already been reset. Close
    /// only the existing group, at its last observed tick, without reading a new table.
    fn settle(&mut self, battle: &Battle, id: Option<Engagement>) -> Snapshot {
        self.interrupt(battle, id);
        let Some(last) = self.tracking.as_mut() else {
            return Snapshot::State(Phase::Settling);
        };
        last.settled_at.get_or_insert(last.id);
        Snapshot::Live(Frame {
            round_marker: self.round,
            frame: last.frame,
            game_seconds: last.time as f64 / SECOND as f64,
            ended: true,
            estimated: last.estimated,
            local_seat: Some(last.id.seat),
            operators: BTreeMap::new(),
            instances: Vec::new(),
            board: None,
        })
    }

    fn read(
        &mut self,
        memory: &impl Memory,
        session: &Session,
        image: Image,
        inline_camera: bool,
        verified: &mut Option<(CameraScope, u32, i64)>,
    ) -> io::Result<Snapshot> {
        // First reads may be served by the session; rechecks always read memory.
        let first = Reader {
            memory,
            classes: &self.classes,
            session: Some(session),
        };
        let reader = Reader {
            memory,
            classes: &self.classes,
            session: None,
        };
        let Some((battle, refs)) = first.battle(image.battle_root()?)? else {
            self.tracking = None;
            return Ok(Snapshot::Waiting);
        };
        let from = session.log.borrow().len();
        let mut collections = Vec::new();
        let view = first.deferring(&mut collections, COLLECTIONS_CHANGED, |held| {
            first.phase(&battle, held)
        })?;
        let viewed = session.records(from);
        let identity = battle.held();
        let trace = Trace(spans(viewed.iter()));
        let identity_trace = Trace(spans(identity.iter()));
        let collections = Trace(spans(collections.iter()));
        // A recheck compares the battle's identity, the bytes the view was derived from and,
        // for counters, their source in one joined pass. Unchanged, they hold what the exact
        // checks verify; only a change takes those, in order. A collection the view was read
        // through that changed makes it a torn read. The view is a function of its bytes, so
        // only changed bytes need the full derivation, which may still find the same view.
        // Then the clock tells a forward tick (`Ok(false)`) from a rewind.
        let tick = || Ok(reader.clock(&battle)? == (battle.frame(), battle.time()));
        let check = |joined: &Trace, source: Option<&Trace>| {
            // Only a poll that reads counters passes their source.
            let counted = source.is_some();
            if !reader.unchanged(joined)? {
                stable(reader.unchanged(&collections)?, COLLECTIONS_CHANGED)?;
                if let Some(source) = source {
                    require(reader.unchanged(source)?, "counter source changed")?;
                }
                if !reader.unchanged(&trace)? {
                    let again = reader.holding(&mut Vec::new(), COLLECTIONS_CHANGED, |held| {
                        reader.phase(&battle, held)
                    })?;
                    // The battle ending during this read is the game moving on, like a clock
                    // tick: the next poll reads its end. Any other change of view is not.
                    stable(!again.ends(&view), "battle ended while reading")?;
                    // A status-only poll attributes nothing: the game moving on to another
                    // state or battle during it leaves nothing to reject, and the next poll
                    // reads where it went.
                    stable(again == view || counted, "garrison state moved on")?;
                    require(again == view, "garrison view changed")?;
                }
                let same = reader.unchanged(&identity_trace)?;
                stable(same || counted, "battle moved on")?;
                require(same, "battle changed while reading")?;
            }
            tick()
        };
        let state_trace = Trace(spans(viewed.iter().chain(&identity)));
        let recheck_view = || stable(check(&state_trace, None)?, "battle clock advanced");
        let (id, ended) = match &view {
            View::State(phase) => {
                recheck_view()?;
                match phase {
                    Phase::Settling => return Ok(self.settle(&battle, None)),
                    Phase::Paused => {}
                    // PRELOAD and BEGIN cannot establish a new baseline. Keep the
                    // ended table for comparison when joint defense reaches MAIN.
                    Phase::Starting => {
                        self.tracking = self.tracking.take().filter(|t| t.settled_at.is_some())
                    }
                    Phase::Waiting => self.interrupt(&battle, None),
                    _ => self.tracking = None,
                }
                return Ok(Snapshot::State(*phase));
            }
            View::Suspended(phase, id) => {
                recheck_view()?;
                self.interrupt(&battle, Some(*id));
                return Ok(Snapshot::State(*phase));
            }
            View::Finished(id) => (*id, true),
            View::Local(local) => (local.id, local.ended),
        };
        let frame = battle.frame();
        let time = battle.time();
        let previous = self.tracking.as_ref().filter(|last| {
            // An ended group is not followed into the next HUD round: its table is no
            // longer trusted there.
            last.settled_at
                .map_or_else(|| id.continues(last.id), |end| end == id)
                && last.identity == battle.identity
                && (last.side == battle.side || matches!(view, View::Finished(_)))
                && frame >= last.frame
                && time >= last.time
        });
        // Completion cannot seed a group from a stale table, nor reopen a finished one.
        if ended && previous.is_none() {
            recheck_view()?;
            return Ok(self.settle(&battle, Some(id)));
        }
        if !ended && previous.is_some_and(|last| last.settled_at.is_some()) {
            recheck_view()?;
            return Ok(Snapshot::State(Phase::Settling));
        }

        // A vanished side at END is evidence for carry-forward only. Do not follow
        // a logger which may already be filtering for a different player.
        let controller = battle.identity.controller;
        let mut derived = Vec::new();
        let source = match view {
            View::Local(_) => {
                session.begin_local(memory, &self.plan.local);
                first.counter_source(controller, refs.logger, &mut derived)?
            }
            _ => None,
        };
        let source_trace = Trace(spans(derived.iter()));
        let joined = Trace(spans(viewed.iter().chain(&identity).chain(&derived)));
        let recheck = || check(&joined, Some(&source_trace));
        let table = source.filter(|s| s.rows != 0);
        let mut keys = Vec::new();
        let operators = match table {
            Some(s) if !ended || previous.is_some_and(|last| last.source == Some(s)) => {
                first.operators(s.rows, &mut keys)?
            }
            _ => BTreeMap::new(),
        };
        stable(recheck()?, "battle clock advanced")?;
        if ended && operators.is_empty() {
            // Carry the original quality, but a later correction spans the lost side.
            if matches!(view, View::Finished(_)) {
                self.interrupted = true;
            }
            let last = self
                .tracking
                .as_mut()
                .expect("settlement requires a known battle");
            // Match later corrections here, but do not relabel the carried counters.
            last.settled_at = Some(id);
            return Ok(Snapshot::Live(Frame {
                round_marker: self.round,
                frame,
                game_seconds: time as f64 / SECOND as f64,
                ended: true,
                estimated: last.estimated,
                local_seat: Some(id.seat),
                operators,
                instances: Vec::new(),
                board: None,
            }));
        }
        if table.is_none() && previous.is_some() {
            self.interrupted = true;
            return Ok(Snapshot::Waiting);
        }
        // A joint defense starts on the table its battle ended with, about a poll before the
        // game clears it: the same rows with the ended group's exact counters are not this
        // engagement's. A restart of the same engagement is a new group as before.
        if previous.is_none()
            && !ended
            && !operators.is_empty()
            && self.tracking.as_ref().is_some_and(|last| {
                last.settled_at.is_some_and(|end| end != id)
                    && last.source == table
                    && last.counters == operators
            })
        {
            return Ok(Snapshot::State(Phase::Starting));
        }

        let previous = previous.filter(|last| {
            (ended && last.id == id)
                || (last.source.is_none_or(|s| Some(s) == table) && last.continues(&operators))
        });
        // A reset cannot establish cross-HUD continuity. Keep a confirmed
        // empty end eligible for a later correction, but retire a superseded live group.
        if ended && previous.is_none() {
            self.tracking = self.tracking.take().filter(|t| t.settled_at.is_some());
            return Ok(Snapshot::State(Phase::Settling));
        }
        let continuing = previous.is_some();
        let round = if continuing {
            self.round
        } else {
            self.round
                .checked_add(1)
                .ok_or_else(|| invalid("round marker overflow"))?
        };

        // Read the tiles before committing this poll: a torn placement skips the whole poll,
        // so a frame never loses its board to a torn read. Losing ownership keeps the counters,
        // which passed their own recheck, but breaks the interval after this frame.
        let mut lost = false;
        let board = if let View::Local(local) = &view
            && table.is_some()
            && !ended
            && !operators.is_empty()
        {
            // An unavailable board can coincide with a view switch, which the recheck reports.
            let placement = match first.board(&battle, &refs, local, &keys) {
                Ok(Some(mut placement)) => {
                    if inline_camera && !placement.board.units.is_empty() {
                        placement.board.camera = first.camera(image).ok();
                    }
                    Ok(Some(placement))
                }
                Err(error) if torn(&error) => Err(error),
                _ => Ok(None),
            };
            // What the placement relies on joins the final recheck's pass. Only a change takes
            // its exact checks: changed deployments are a torn read, a changed map, map source
            // or card index leaves the board out.
            let (placement, same) = match placement {
                Ok(Some(placement)) => {
                    let all = Trace(spans(
                        viewed
                            .iter()
                            .chain(&identity)
                            .chain(&derived)
                            .chain(&placement.deployments)
                            .chain(&placement.sources),
                    ));
                    if reader.unchanged(&all).unwrap_or(false) {
                        (Ok(Some(placement)), tick())
                    } else {
                        let placement = match reader.still(&placement.deployments) {
                            Ok(still) => stable(still, "units changed while reading").map(|()| {
                                reader
                                    .still(&placement.sources)
                                    .unwrap_or(false)
                                    .then_some(placement)
                            }),
                            Err(_) => Ok(None),
                        };
                        (placement, recheck())
                    }
                }
                placement => (placement, recheck()),
            };
            // The counters passed their own recheck within their tick. A forward tick during
            // placement changes neither them nor a placement whose every read held still, so
            // only a rewind (an error of the clock read) rejects here.
            match (same.map(|_forward| ()), placement) {
                (Err(error), _) if !torn(&error) => {
                    lost = true;
                    None
                }
                (Err(error), _) | (_, Err(error)) => return Err(error),
                (Ok(()), Ok(placement)) => placement.map(|Placement { board, .. }| {
                    if !inline_camera && !board.units.is_empty() {
                        let scope = CameraScope {
                            root: battle.root,
                            identity: battle.identity,
                            class: battle.class,
                            parent: battle.parent,
                            singleton: battle.singleton,
                            mode_class: battle.mode_class,
                            statics: battle.statics,
                            state: battle.state,
                            side: battle.side,
                            local: *local,
                            round,
                            key: board_key(
                                &board.level,
                                board.width,
                                board.height,
                                board
                                    .units
                                    .iter()
                                    .map(|u| (u.key.as_str(), u.col, u.row, u.height)),
                            ),
                        };
                        *verified = Some((scope, frame, time));
                    }
                    board
                }),
            }
        } else {
            None
        };

        self.round = round;
        // Only an observed empty local table proves a clean baseline. A missing
        // pointer is not an empty table. Sampling is best effort, not an event log.
        let sampled = Instant::now();
        let estimated = table.is_none()
            || (!operators.is_empty()
                && previous.is_none_or(|last| {
                    last.estimated
                        || self.interrupted
                        || time - last.time > (MAX_SAMPLE_GAP_SECONDS * SECOND as f64) as i64
                        || sampled.duration_since(last.sampled) > Duration::from_secs(2)
                }));
        self.interrupted = lost;
        // The frame moves to the recorder. Reuse the decoder's keys between polls. An ended
        // group keeps its counters to recognize its table under the next engagement.
        let mut counters = BTreeMap::new();
        if continuing && let Some(last) = self.tracking.take() {
            counters = last.counters;
        }
        if ended {
            counters.retain(|key, _| operators.contains_key(key));
        }
        for (key, value) in &operators {
            if let Some(old) = counters.get_mut(key) {
                old.clone_from(value);
            } else {
                counters.insert(key.clone(), value.clone());
            }
        }
        self.tracking = Some(Tracking {
            id,
            identity: battle.identity,
            side: battle.side,
            source: table,
            frame,
            time,
            sampled,
            settled_at: ended.then_some(id),
            estimated,
            counters,
        });
        let frame = Frame {
            round_marker: round,
            frame,
            game_seconds: time as f64 / SECOND as f64,
            ended,
            estimated,
            local_seat: Some(id.seat),
            operators,
            instances: Vec::new(),
            board,
        };
        Ok(if lost {
            Snapshot::Interrupted(frame)
        } else {
            Snapshot::Live(frame)
        })
    }
}

const COLLECTIONS_CHANGED: &str = "garrison collections changed while reading";

/// The controller's references, read with its identity. Rechecks read them again.
struct ControllerRefs {
    logger: u64,
    map: u64,
    units: u64,
    level_id: u64,
}

struct Battle {
    root: u64,
    class: u64,
    parent: u64,
    singleton: u64,
    identity: Identity,
    mode_class: u64,
    statics: u64,
    tick: [u8; 12],
    state: u32,
    side: u32,
}

impl Battle {
    /// What `checked_clock` verifies of the battle's identity, as held reads: the singleton
    /// slot, the controller's identity fields and the game mode's class. Its type links are
    /// cached and never change.
    fn held(&self) -> Vec<Record> {
        let Identity {
            controller,
            native,
            level,
            mode,
        } = self.identity;
        vec![
            Record::u64(self.singleton, controller),
            Record::u64(controller, self.class),
            Record::u64(controller + NATIVE, native),
            Record::u32(controller + PLAYER_SIDE, self.side),
            Record::u64(controller + LEVEL, level),
            Record::u64(controller + GAME_MODE, mode),
            Record::u32(controller + STATE, self.state),
            Record::u64(mode, self.mode_class),
        ]
    }

    fn frame(&self) -> u32 {
        word32(&self.tick)
    }

    fn time(&self) -> i64 {
        word64(&self.tick[4..]) as i64
    }
}

struct List {
    head: [u8; 16],
    items: u64,
}

impl List {
    /// The head and live rows of the list at `object`, to be compared again with other held
    /// reads: the head names the same backing array, whose length cannot change, and every
    /// modification through the list bumps the version it holds.
    fn hold(&self, object: u64, rows: &[u8], held: &mut Vec<Record>) {
        held.push(Record {
            address: object + LIST_HEAD,
            bytes: self.head.to_vec(),
        });
        if !rows.is_empty() {
            held.push(Record {
                address: self.items + ARRAY_DATA,
                bytes: rows.to_vec(),
            });
        }
    }
}

const LIST: (&str, &str) = ("List`1", "System.Collections.Generic");
const PAIR_LIST: (&str, &str) = ("ListDict`2", "Torappu");
const PAIRS: (&str, &str) = ("KeyValuePair`2[]", "System.Collections.Generic");

struct Reader<'a, M> {
    memory: &'a M,
    classes: &'a Classes,
    session: Option<&'a Session>,
}

/// One read and the bytes it returned.
#[derive(Clone)]
struct Record {
    address: u64,
    bytes: Vec<u8>,
}

impl Record {
    fn u64(address: u64, value: u64) -> Self {
        Self {
            address,
            bytes: value.to_le_bytes().to_vec(),
        }
    }

    fn u32(address: u64, value: u32) -> Self {
        Self {
            address,
            bytes: value.to_le_bytes().to_vec(),
        }
    }

    /// `len` bytes at `offset` of `fields`, which were read from `object`.
    fn field(object: u64, fields: &[u8], offset: u64, len: usize) -> Self {
        Self {
            address: object + offset,
            bytes: fields[offset as usize..][..len].to_vec(),
        }
    }
}

/// Reads close together taken again at once, possibly of different objects.
struct Span {
    start: u64,
    len: usize,
    parts: Vec<(usize, Vec<u8>)>,
}

/// A span this short touches at most two pages, the first holding its first read and the last
/// its last one, so reading the bytes between reads never touches an unmapped page. Reads that
/// touch or overlap leave no bytes between them and join at any length.
const SPAN_LIMIT: u64 = 4096;

fn spans<'r>(records: impl Iterator<Item = &'r Record>) -> Vec<Span> {
    let mut records: Vec<_> = records.collect();
    records.sort_by_key(|record| record.address);
    let mut spans: Vec<Span> = Vec::new();
    for record in records {
        let start = record.address;
        let end = start + record.bytes.len() as u64;
        match spans.last_mut() {
            Some(span)
                if start <= span.start + span.len as u64
                    || end.max(span.start + span.len as u64) - span.start <= SPAN_LIMIT =>
            {
                span.len = span.len.max((end - span.start) as usize);
                span.parts
                    .push(((start - span.start) as usize, record.bytes.clone()));
            }
            _ => spans.push(Span {
                start,
                len: record.bytes.len(),
                parts: vec![(0, record.bytes.clone())],
            }),
        }
    }
    spans
}

/// The bytes a derivation was read from, to be compared again in one read per span.
struct Trace(Vec<Span>);

struct Fetched {
    start: u64,
    bytes: Vec<u8>,
    served: Vec<bool>,
}

/// Never join a view read with data that requires a verified local seat.
#[derive(Default)]
struct FetchPlan {
    view: Vec<(u64, usize)>,
    local: Vec<(u64, usize)>,
}

/// Each phase fetches the corresponding spans from the previous poll. Each
/// byte serves at most one first read. Rechecks always go to memory.
#[derive(Default)]
struct Session {
    fetched: std::cell::RefCell<Vec<Fetched>>,
    log: std::cell::RefCell<Vec<Record>>,
    local_from: std::cell::Cell<Option<usize>>,
    /// The singleton store slot to look for the garrison manager first, then where it was.
    manager_slot: std::cell::Cell<Option<u64>>,
    /// The previous sample's row keys, then this sample's.
    row_keys: std::cell::RefCell<Option<RowKeys>>,
}

impl Session {
    fn fetch(memory: &impl Memory, plan: &[(u64, usize)]) -> Vec<Fetched> {
        plan.iter()
            .filter_map(|&(start, len)| {
                let mut bytes = vec![0; len];
                memory.read(start, &mut bytes).ok()?;
                Some(Fetched {
                    start,
                    bytes,
                    served: vec![false; len],
                })
            })
            .collect()
    }

    fn begin_local(&self, memory: &impl Memory, plan: &[(u64, usize)]) {
        self.local_from.set(Some(self.log.borrow().len()));
        *self.fetched.borrow_mut() = Self::fetch(memory, plan);
    }

    fn serve(&self, address: u64, buffer: &mut [u8]) -> bool {
        let mut fetched = self.fetched.borrow_mut();
        let i = fetched.partition_point(|span| span.start <= address);
        let Some(span) = i.checked_sub(1).map(|i| &mut fetched[i]) else {
            return false;
        };
        let from = (address - span.start) as usize;
        let to = from + buffer.len();
        if to > span.bytes.len() || span.served[from..to].contains(&true) {
            return false;
        }
        buffer.copy_from_slice(&span.bytes[from..to]);
        span.served[from..to].fill(true);
        true
    }

    /// The reads logged since `from`.
    fn records(&self, from: usize) -> Vec<Record> {
        self.log.borrow()[from..].to_vec()
    }

    fn plan(self) -> FetchPlan {
        let log = self.log.into_inner();
        let (view, local) = log.split_at(self.local_from.get().unwrap_or(log.len()));
        let ranges = |records: &[Record]| {
            spans(records.iter())
                .into_iter()
                .map(|span| (span.start, span.len))
                .collect()
        };
        FetchPlan {
            view: ranges(view),
            local: ranges(local),
        }
    }
}

impl<M: Memory> Reader<'_, M> {
    fn battle(&self, root: u64) -> io::Result<Option<(Battle, ControllerRefs)>> {
        let class = self.link(root, 0)?;
        if class == LAZY_ROOT {
            return Ok(None);
        }
        self.class(class, "BattleController", "Torappu.Battle")?;
        let (parent, statics) = self.class_links(class)?;
        self.class(parent, "SingletonMonoBehaviour`1", "Torappu")?;
        let singleton = self.link(parent, STATIC_FIELDS)?;
        if singleton == 0 {
            return Ok(None);
        }
        require(pointer(singleton), "invalid singleton storage")?;
        let controller = self.ptr(singleton, 0)?;
        if controller == 0 {
            return Ok(None);
        }
        require(pointer(controller), "invalid controller")?;
        let fields = self.bytes::<CONTROLLER_FIELDS>(controller, 0)?;
        // While the battle scene is replaced between rounds, the slot keeps pointing for about a
        // second at memory that no longer holds a controller: there is no battle to read yet.
        if word64(&fields) != class {
            return Ok(None);
        }
        let mode = field64(&fields, GAME_MODE);
        if mode == 0 {
            return Ok(None);
        }
        require(pointer(mode), "invalid game mode")?;
        let mode_class = self.ptr(mode, 0)?;
        if !self.class_matches(mode_class, "AutoChessGameMode", "")? {
            return Ok(None);
        }
        let native = field64(&fields, NATIVE);
        if native == 0 {
            return Ok(None);
        }
        require(pointer(native), "invalid native controller")?;
        let level = field64(&fields, LEVEL);
        require(level == 0 || pointer(level), "invalid level pointer")?;
        require(pointer(statics), "invalid battle clock storage")?;
        let battle = Battle {
            root,
            class,
            parent,
            singleton,
            identity: Identity {
                controller,
                native,
                level,
                mode,
            },
            mode_class,
            statics,
            // Read the clock directly before the local fetch and again after the counters.
            tick: self.raw().bytes(statics, CLOCK)?,
            state: field32(&fields, STATE),
            side: field32(&fields, PLAYER_SIDE),
        };
        require(
            battle.state <= 3
                && battle.side <= 4
                && (0..MAX_SECONDS * SECOND).contains(&battle.time()),
            "invalid battle clock, state or side",
        )?;
        let refs = ControllerRefs {
            logger: field64(&fields, LOGGER),
            map: field64(&fields, MAP_DATA),
            units: field64(&fields, UNIT_MANAGER),
            level_id: field64(&fields, LEVEL_ID),
        };
        Ok(Some((battle, refs)))
    }

    /// A class's parent and static field storage.
    fn class_links(&self, class: u64) -> io::Result<(u64, u64)> {
        Ok((
            self.link(class, CLASS_PARENT)?,
            self.link(class, STATIC_FIELDS)?,
        ))
    }

    /// A pointer in type metadata. Neither served from nor recorded in a session.
    fn link(&self, base: u64, offset: u64) -> io::Result<u64> {
        let slot = base.wrapping_add(offset);
        if let Some(&value) = self.classes.links.lock().unwrap().get(&slot) {
            return Ok(value);
        }
        let value = self.raw().ptr(base, offset)?;
        if value != 0 && value != LAZY_ROOT {
            self.classes.links.lock().unwrap().insert(slot, value);
        }
        Ok(value)
    }

    /// `logger` is the controller's logger reference. The fields the source is derived from,
    /// including each object's class, join `held`: unchanged, they give the same source.
    fn counter_source(
        &self,
        controller: u64,
        logger: u64,
        held: &mut Vec<Record>,
    ) -> io::Result<Option<CounterSource>> {
        held.push(Record::u64(controller + LOGGER, logger));
        if logger == 0 {
            return Ok(None);
        }
        let fields =
            self.fields::<{ STATS as usize + 8 }>(logger, "BattleLogger", "Torappu.Battle")?;
        require(
            field64(&fields, OWNER) == controller,
            "battle logger has a different owner",
        )?;
        held.extend([0, OWNER, STATS].map(|offset| Record::field(logger, &fields, offset, 8)));
        let stats = field64(&fields, STATS);
        if stats == 0 {
            return Ok(None);
        }
        let fields = self.fields::<{ ROWS as usize + 8 }>(stats, "BattleStats", "")?;
        held.extend([0, ROWS].map(|offset| Record::field(stats, &fields, offset, 8)));
        Ok(Some(CounterSource {
            logger,
            stats,
            rows: field64(&fields, ROWS),
        }))
    }

    /// Also returns each row's key string object and its key, if it names an operator: strings
    /// are immutable, and the rows keep them alive, so a unit naming the same object names the
    /// same key. The keys of an unmodified list are taken from the previous sample.
    fn operators(
        &self,
        rows: u64,
        keys: &mut Vec<(u64, Option<String>)>,
    ) -> io::Result<BTreeMap<String, OperatorDamage>> {
        let (list, entries) = self.pair_list(rows, MAX_ROWS, ROW_SIZE)?;
        let known = self
            .session
            .and_then(|session| session.row_keys.take())
            .filter(|last| last.rows == rows && last.head == list.head && last.entries == entries)
            .map(|last| last.keys);
        let mut held = Vec::new();
        list.hold(rows, &entries, &mut held);
        let operators = self.holding(&mut held, "operator rows changed while reading", |held| {
            let mut operators = BTreeMap::new();
            let mut text = [0; MAX_KEY * 2];
            for (i, entry) in entries.chunks_exact(ROW_SIZE).enumerate() {
                let key = match &known {
                    Some(known) => known[i].1.clone(),
                    None => self
                        .operator_key(word64(entry), &mut text)?
                        .map(str::to_owned),
                };
                keys.push((word64(entry), key.clone()));
                if let Some(key) = key {
                    match operators.entry(key) {
                        Entry::Vacant(slot) => {
                            slot.insert(self.damage(word64(&entry[8..]), held)?);
                        }
                        Entry::Occupied(_) => return Err(invalid("duplicate operator key")),
                    }
                }
            }
            Ok(operators)
        })?;
        // Only rows that held still while their keys were read vouch for them.
        if let Some(session) = self.session {
            *session.row_keys.borrow_mut() = Some(RowKeys {
                rows,
                head: list.head,
                entries,
                keys: keys.clone(),
            });
        }
        Ok(operators)
    }

    /// Runs a derivation that defers its stability checks into `held`. A derivation error after
    /// a held read changed is a torn read, which the change explains; otherwise the caller
    /// compares `held` again once it no longer relies on the derivation.
    fn deferring<T>(
        &self,
        held: &mut Vec<Record>,
        reason: &'static str,
        derive: impl FnOnce(&mut Vec<Record>) -> io::Result<T>,
    ) -> io::Result<T> {
        let result = derive(held);
        // The derivation's own error stands if the comparison cannot be made.
        let changed =
            matches!(&result, Err(error) if !torn(error)) && !self.still(held).unwrap_or(true);
        stable(!changed, reason)?;
        result
    }

    /// `deferring`, then compares every held read again at once.
    fn holding<T>(
        &self,
        held: &mut Vec<Record>,
        reason: &'static str,
        derive: impl FnOnce(&mut Vec<Record>) -> io::Result<T>,
    ) -> io::Result<T> {
        let value = self.deferring(held, reason, derive)?;
        stable(self.still(held)?, reason)?;
        Ok(value)
    }

    /// Whether every held read still returns its bytes: reads within 4 KiB of each other take
    /// one read, always from memory.
    fn still(&self, held: &[Record]) -> io::Result<bool> {
        self.raw().unchanged(&Trace(spans(held.iter())))
    }

    /// This reader outside any session: reads go to memory and are not logged.
    fn raw(&self) -> Self {
        Reader {
            session: None,
            ..*self
        }
    }

    /// Whether every recorded read still returns its bytes.
    fn unchanged(&self, trace: &Trace) -> io::Result<bool> {
        let mut buffer = [0; SPAN_LIMIT as usize];
        let mut large = Vec::new();
        for span in &trace.0 {
            let bytes = if span.len <= buffer.len() {
                &mut buffer[..span.len]
            } else {
                large.resize(span.len, 0);
                &mut large[..]
            };
            match self.read(span.start, 0, bytes) {
                Ok(()) => {
                    if span.parts.iter().any(|(offset, expected)| {
                        bytes[*offset..*offset + expected.len()] != expected[..]
                    }) {
                        return Ok(false);
                    }
                }
                // Joining reads only saves calls and must not change an outcome: if the span
                // cannot be read whole, compare each read by itself.
                Err(_) if span.parts.len() > 1 => {
                    for (offset, expected) in &span.parts {
                        let part = &mut bytes[..expected.len()];
                        self.read(span.start, *offset as u64, part)?;
                        if part != &expected[..] {
                            return Ok(false);
                        }
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }

    /// A different controller, state or side, or a rewind, is a discontinuity even during
    /// optional placement; a forward clock is not: under Wine a read of several hundred reads
    /// spans the 30 Hz battle tick routinely.
    fn checked_clock(&self, battle: &Battle) -> io::Result<(u32, i64)> {
        let Identity {
            controller,
            native,
            level,
            mode,
        } = battle.identity;
        let same_controller = |fields: &[u8; CONTROLLER_FIELDS]| {
            word64(fields) == battle.class
                && field64(fields, GAME_MODE) == mode
                && field64(fields, NATIVE) == native
                && field64(fields, LEVEL) == level
                && field32(fields, STATE) == battle.state
                && field32(fields, PLAYER_SIDE) == battle.side
        };
        require(
            self.link(battle.root, 0)? == battle.class
                && self.class_links(battle.class)? == (battle.parent, battle.statics)
                && self.link(battle.parent, STATIC_FIELDS)? == battle.singleton
                && self.ptr(battle.singleton, 0)? == controller
                && same_controller(&self.bytes(controller, 0)?)
                && self.ptr(mode, 0)? == battle.mode_class,
            "battle changed while reading",
        )?;
        self.clock(battle)
    }

    /// The battle clock now, which may only have moved forward.
    fn clock(&self, battle: &Battle) -> io::Result<(u32, i64)> {
        let tick = self.bytes::<12>(battle.statics, CLOCK)?;
        let frame = word32(&tick);
        let time = word64(&tick[4..]) as i64;
        require(
            frame >= battle.frame() && (battle.time()..MAX_SECONDS * SECOND).contains(&time),
            "invalid battle clock progression",
        )?;
        Ok((frame, time))
    }

    /// The tiles this player's deployed operators stand on. Units of the other player, traps,
    /// and operators not standing on a tile of the map are left out; `None` before the level
    /// is named. What the placement relies on is held for the caller to compare again.
    fn board(
        &self,
        battle: &Battle,
        refs: &ControllerRefs,
        local: &Local,
        keys: &[(u64, Option<String>)],
    ) -> io::Result<Option<Placement>> {
        let controller = battle.identity.controller;
        let (map, level_id) = (refs.map, refs.level_id);
        if level_id == 0 {
            return Ok(None);
        }
        let level = self
            .ascii(level_id, b"_#.-/", &mut [0; MAX_LEVEL * 2])?
            .to_owned();
        let fields = self.fields::<{ MAP_TILES as usize + 8 }>(map, "MapData", "Torappu")?;
        let (grid, tiles) = (field64(&fields, MAP_GRID), field64(&fields, MAP_TILES));
        let mut sources = vec![
            Record::u64(controller + MAP_DATA, map),
            Record::u64(controller + LEVEL_ID, level_id),
            Record::field(map, &fields, MAP_GRID, 8),
            Record::field(map, &fields, MAP_TILES, 8),
        ];
        let (rows, cols) = self.grid_size(
            grid,
            &self.fields(grid, "Int16[,]", "System")?,
            &mut sources,
        )?;
        let mut cells = vec![0; (2 * rows * cols) as usize];
        self.read(grid, ARRAY_DATA, &mut cells)?;
        let header =
            self.fields::<{ ARRAY_LENGTH as usize + 8 }>(tiles, "TileData[]", "Torappu")?;
        let tile_count = field64(&header, ARRAY_LENGTH);
        require(
            (1..=MAX_MAP_SIDE * MAX_MAP_SIDE).contains(&tile_count),
            "invalid map tiles",
        )?;
        sources.push(Record::field(tiles, &header, ARRAY_LENGTH, 8));
        let mut tile_data = vec![0; (8 * tile_count) as usize];
        self.read(tiles, ARRAY_DATA, &mut tile_data)?;
        let mut units = Vec::new();
        let deployments = self.deployments(
            battle,
            refs.units,
            local,
            keys,
            &mut sources,
            |key, data, height, card_uid, player_index| {
                // The tile's place is the one grid cell holding its data's index.
                let index = tile_data.chunks_exact(8).position(|p| word64(p) == data);
                let mut places = cells
                    .chunks_exact(2)
                    .enumerate()
                    .filter(|(_, cell)| {
                        index.is_some_and(|index| {
                            i16::from_le_bytes([cell[0], cell[1]]) as usize == index
                        })
                    })
                    .map(|(place, _)| place as u64);
                if let (Some(place), None) = (places.next(), places.next()) {
                    units.push(UnitTile {
                        key: key.to_owned(),
                        col: (place % cols) as u32,
                        row: (place / cols) as u32,
                        height,
                        card_uid: Some(card_uid),
                        player_index: Some(player_index),
                    });
                }
            },
        )?;
        // The same arrays can acquire different indices or tile references in place: hold
        // the bytes used for placement.
        sources.push(Record {
            address: grid + ARRAY_DATA,
            bytes: cells,
        });
        sources.push(Record {
            address: tiles + ARRAY_DATA,
            bytes: tile_data,
        });
        units.sort_by(|a, b| {
            (&a.key, a.row, a.col, a.player_index, a.card_uid).cmp(&(
                &b.key,
                b.row,
                b.col,
                b.player_index,
                b.card_uid,
            ))
        });
        Ok(Some(Placement {
            board: Board {
                level,
                width: cols as u32,
                height: rows as u32,
                units,
                camera: None,
            },
            deployments,
            sources,
        }))
    }

    /// `header` is the `Int16[,]` at `grid`: its bounds pointer and total length, which join
    /// `held` with the bounds.
    fn grid_size(
        &self,
        grid: u64,
        header: &[u8; ARRAY_LENGTH as usize + 8],
        held: &mut Vec<Record>,
    ) -> io::Result<(u64, u64)> {
        let at = field64(header, ARRAY_BOUNDS);
        let bounds = self.bytes::<32>(at, 0)?;
        let (rows, cols) = (word64(&bounds), word64(&bounds[16..]));
        require(
            word32(&bounds[8..]) == 0
                && word32(&bounds[24..]) == 0
                && (1..=MAX_MAP_SIDE).contains(&rows)
                && (1..=MAX_MAP_SIDE).contains(&cols)
                && field64(header, ARRAY_LENGTH) == rows * cols,
            "invalid map grid",
        )?;
        held.extend([
            Record::field(grid, header, ARRAY_BOUNDS, 8),
            Record::field(grid, header, ARRAY_LENGTH, 8),
            Record {
                address: at,
                bytes: bounds.to_vec(),
            },
        ]);
        Ok((rows, cols))
    }

    /// `manager` is the controller's unit manager reference. Returns what the deployments
    /// rely on, held for the caller to compare again; the map's references join `sources`.
    fn deployments(
        &self,
        battle: &Battle,
        manager: u64,
        local: &Local,
        keys: &[(u64, Option<String>)],
        sources: &mut Vec<Record>,
        mut place: impl FnMut(&str, u64, u32, u32, u32),
    ) -> io::Result<Vec<Record>> {
        let controller = battle.identity.controller;
        let characters = field64(
            &self.fields::<{ CHARACTERS as usize + 8 }>(
                manager,
                "UnitManager",
                "Torappu.Battle",
            )?,
            CHARACTERS,
        );
        let header =
            self.fields::<{ UNIT_COUNT as usize + 4 }>(characters, "UnorderedArray`1", "Torappu")?;
        let (items, count) = (field64(&header, UNIT_ITEMS), field32(&header, UNIT_COUNT));
        // Slots past the count keep units that left the field, still pointing at their tiles.
        let count = u64::from(count);
        require(count <= MAX_UNITS, "invalid unit count")?;
        // The array's header and its live slots in one read.
        let mut array = [0; (ARRAY_DATA + 8 * MAX_UNITS) as usize];
        let array = &mut array[..(ARRAY_DATA + 8 * count) as usize];
        require(pointer(items), "invalid managed object")?;
        self.read(items, 0, array)?;
        self.class(word64(array), "Unit[]", "Torappu.Battle")?;
        require(count <= field64(array, ARRAY_LENGTH), "invalid unit count")?;
        let slots = &array[ARRAY_DATA as usize..];
        // The units, and every deployment and tile read through them, hold still until all are
        // read.
        let mut held = vec![
            Record::u64(controller + UNIT_MANAGER, manager),
            Record::u64(manager + CHARACTERS, characters),
            Record::field(characters, &header, UNIT_ITEMS, 8),
            Record::field(characters, &header, UNIT_COUNT, 4),
        ];
        if !slots.is_empty() {
            held.push(Record {
                address: items + ARRAY_DATA,
                bytes: slots.to_vec(),
            });
        }
        let mut text = [0; MAX_KEY * 2];
        self.deferring(&mut held, "units changed while reading", |held| {
            self.local_units(
                local,
                battle.side,
                slots,
                held,
                sources,
                |fields, card_uid, player_index, held| {
                    let id = field64(fields, UNIT_ID);
                    let key = match keys.iter().find(|(object, _)| *object == id) {
                        Some((_, Some(key))) => key.as_str(),
                        // A row's key that names no operator.
                        Some((_, None)) => return Ok(()),
                        None => match self.operator_key(id, &mut text)? {
                            Some(key) => key,
                            None => return Ok(()),
                        },
                    };
                    let tile = field64(fields, ROOT_TILE);
                    if tile == 0 {
                        return Ok(());
                    }
                    let data = field64(
                        &self.fields::<{ TILE_DATA as usize + 8 }>(
                            tile,
                            "Tile",
                            "Torappu.Battle",
                        )?,
                        TILE_DATA,
                    );
                    let height = field32(
                        &self
                            .fields::<{ HEIGHT_TYPE as usize + 4 }>(data, "TileData", "Torappu")?,
                        HEIGHT_TYPE,
                    );
                    require(height <= 8, "invalid tile height")?;
                    place(key, data, height, card_uid, player_index);
                    held.push(Record::u64(tile + TILE_DATA, data));
                    Ok(())
                },
            )
        })?;
        Ok(held)
    }

    fn camera(&self, image: Image) -> io::Result<CameraPose> {
        require(image.size >= CAMERA_RVA + 8, "camera root outside module")?;
        let class = self.link(image.base, CAMERA_RVA)?;
        self.class(class, "CameraController", "Torappu.Battle")?;
        let parent = self.link(class, CLASS_PARENT)?;
        self.class(parent, "SingletonMonoBehaviour`1", "Torappu")?;
        let statics = self.link(parent, STATIC_FIELDS)?;
        require(pointer(statics), "invalid camera singleton storage")?;
        let controller = self.ptr(statics, 0)?;
        require(pointer(controller), "camera controller differs from root")?;
        // The controller's class, active camera and cached pose in one read.
        let fields = self.bytes::<{ CAMERA_POSE as usize + 32 }>(controller, 0)?;
        require(
            word64(&fields) == class,
            "camera controller differs from root",
        )?;
        let camera = field64(&fields, ACTIVE_CAMERA);
        let camera_fields =
            self.fields::<{ NATIVE as usize + 8 }>(camera, "Camera", "UnityEngine")?;
        require(
            pointer(field64(&camera_fields, NATIVE)),
            "invalid native camera",
        )?;
        // Other controller fields animate; only these must hold still.
        let held = |fields: &[u8; CAMERA_POSE as usize + 32]| {
            (
                word64(fields),
                field64(fields, ACTIVE_CAMERA),
                <[u8; 32]>::try_from(&fields[CAMERA_POSE as usize..]).unwrap(),
            )
        };
        let native = |fields: &[u8; NATIVE as usize + 8]| (word64(fields), field64(fields, NATIVE));
        require(
            held(&self.bytes(controller, 0)?) == held(&fields)
                && native(&self.bytes(camera, 0)?) == native(&camera_fields)
                && self.ptr(statics, 0)? == controller,
            "camera changed while reading",
        )?;
        let bytes = &fields[CAMERA_POSE as usize..];
        let at = |slot| f32::from_bits(word32(&bytes[slot * 4..]));
        let pose = CameraPose {
            position: std::array::from_fn(at),
            rotation: std::array::from_fn(|slot| at(3 + slot)),
            vertical_fov: at(7),
        };
        require(pose.valid(), "invalid camera pose")?;
        Ok(pose)
    }

    fn operator_key<'b>(
        &self,
        object: u64,
        storage: &'b mut [u8; MAX_KEY * 2],
    ) -> io::Result<Option<&'b str>> {
        let key = self.ascii(object, b"_#.-", storage)?;
        Ok(key.starts_with("char_").then_some(key))
    }

    /// Decode the managed UTF-16 string in place, allocating only for keys kept by statistics.
    fn ascii<'b>(&self, object: u64, extra: &[u8], storage: &'b mut [u8]) -> io::Result<&'b str> {
        let length = field32(&self.fields::<20>(object, "String", "System")?, 16) as usize;
        require(
            (1..=storage.len() / 2).contains(&length),
            "invalid string length",
        )?;
        self.read(object, 20, &mut storage[..2 * length])?;
        for i in 0..length {
            let byte = storage[2 * i];
            require(
                storage[2 * i + 1] == 0 && (byte.is_ascii_alphanumeric() || extra.contains(&byte)),
                "invalid string",
            )?;
            storage[i] = byte;
        }
        Ok(std::str::from_utf8(&storage[..length]).expect("validated ASCII"))
    }

    /// The list pointer and list head the counters were read through join `held`.
    fn damage(&self, row: u64, held: &mut Vec<Record>) -> io::Result<OperatorDamage> {
        let types = field64(
            &self.fields::<{ DAMAGE as usize + 8 }>(row, "CharAdvancedStats", "")?,
            DAMAGE,
        );
        let (list, values) = self.list(types, LIST, 6, 4, None)?;
        require(values.len() == 24, "invalid damage counter count")?;
        let at = |slot: usize| {
            let value = f32::from_bits(word32(&values[4 * slot..]));
            require((0.0..=1e15).contains(&value), "invalid damage counter")?;
            Ok::<_, io::Error>(f64::from(value))
        };
        // Slot 0 is not a tracked counter.
        let damage = OperatorDamage {
            physical: at(1)?,
            arts: at(2)?,
            true_damage: at(3)?,
            elemental: at(5)?,
            healing: at(4)?,
        };
        held.push(Record::u64(row + DAMAGE, types));
        list.hold(types, &[], held);
        Ok(damage)
    }

    /// A `Torappu.ListDict` and its rows of `size` bytes.
    fn pair_list(&self, object: u64, max: usize, size: usize) -> io::Result<(List, Vec<u8>)> {
        self.list(object, PAIR_LIST, max, size, Some(PAIRS))
    }

    /// A list object's class and head in one read, then its backing array's class, length and
    /// live rows of `size` bytes in another.
    fn list(
        &self,
        object: u64,
        (name, namespace): (&'static str, &'static str),
        max: usize,
        size: usize,
        array: Option<(&'static str, &'static str)>,
    ) -> io::Result<(List, Vec<u8>)> {
        let fields = self.fields::<{ LIST_HEAD as usize + 16 }>(object, name, namespace)?;
        let head: [u8; 16] = fields[LIST_HEAD as usize..].try_into().unwrap();
        let items = word64(&head);
        let count = word32(&head[8..]) as usize;
        require(count <= max, "invalid list count")?;
        let list = List { head, items };
        if items == 0 && count == 0 {
            return Ok((list, Vec::new()));
        }
        require(pointer(items), "invalid list backing array")?;
        let mut rows = vec![0; ARRAY_DATA as usize + size * count];
        if let Some((name, namespace)) = array {
            self.read(items, 0, &mut rows)?;
            self.class(word64(&rows), name, namespace)?;
        } else {
            // Address order is not a version fence. Fetch the mutable counters
            // only after reading their list head, never from a prefetched span.
            self.raw().read(items, 0, &mut rows)?;
        }
        require(
            (count as u64..=65_536).contains(&field64(&rows, ARRAY_LENGTH)),
            "invalid list backing capacity",
        )?;
        rows.drain(..ARRAY_DATA as usize);
        Ok((list, rows))
    }

    fn object(&self, object: u64, name: &'static str, namespace: &'static str) -> io::Result<()> {
        require(pointer(object), "invalid managed object")?;
        self.class(self.ptr(object, 0)?, name, namespace)
    }

    /// A managed object's header and its first `N` bytes of fields in one read.
    fn fields<const N: usize>(
        &self,
        object: u64,
        name: &'static str,
        namespace: &'static str,
    ) -> io::Result<[u8; N]> {
        require(pointer(object), "invalid managed object")?;
        let fields = self.bytes::<N>(object, 0)?;
        self.class(word64(&fields), name, namespace)?;
        Ok(fields)
    }

    /// Whether `class` is the named class or derives from it, within `MAX_DERIVATION` parents.
    /// Parents are type metadata links, read once.
    fn derives(
        &self,
        mut class: u64,
        name: &'static str,
        namespace: &'static str,
    ) -> io::Result<bool> {
        for _ in 0..=MAX_DERIVATION {
            if self.class_matches(class, name, namespace)? {
                return Ok(true);
            }
            class = self.link(class, CLASS_PARENT)?;
            if class == 0 {
                break;
            }
        }
        Ok(false)
    }

    fn class(&self, class: u64, name: &'static str, namespace: &'static str) -> io::Result<()> {
        require(
            self.class_matches(class, name, namespace)?,
            "unexpected managed type",
        )
    }

    fn class_matches(
        &self,
        class: u64,
        name: &'static str,
        namespace: &'static str,
    ) -> io::Result<bool> {
        require(pointer(class), "invalid managed class")?;
        let key = (class, name, namespace);
        if let Some(&matches) = self.classes.names.lock().unwrap().get(&key) {
            return Ok(matches);
        }
        // Immutable metadata: neither served from nor recorded in a session.
        let raw = self.raw();
        let names = raw.bytes::<16>(class, 16)?;
        let mut matches = true;
        for (address, expected) in [(word64(&names), name), (word64(&names[8..]), namespace)] {
            let mut text = [0; 64];
            let text = &mut text[..expected.len() + 1];
            raw.read(address, 0, text)?;
            if !text.starts_with(expected.as_bytes()) || text[expected.len()] != 0 {
                matches = false;
                break;
            }
        }
        self.classes.names.lock().unwrap().insert(key, matches);
        Ok(matches)
    }

    fn ptr(&self, base: u64, offset: u64) -> io::Result<u64> {
        Ok(word64(&self.bytes::<8>(base, offset)?))
    }

    fn bytes<const N: usize>(&self, base: u64, offset: u64) -> io::Result<[u8; N]> {
        let mut buffer = [0; N];
        self.read(base, offset, &mut buffer)?;
        Ok(buffer)
    }

    fn read(&self, base: u64, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        require(
            (ADDRESS_MIN..ADDRESS_LIMIT).contains(&base),
            "invalid read base",
        )?;
        let address = base
            .checked_add(offset)
            .ok_or_else(|| invalid("read address overflow"))?;
        require(
            address <= ADDRESS_LIMIT - buffer.len() as u64,
            "invalid read extent",
        )?;
        let Some(session) = self.session else {
            return self.memory.read(address, buffer);
        };
        if !session.serve(address, buffer) {
            self.memory.read(address, buffer)?;
        }
        session.log.borrow_mut().push(Record {
            address,
            bytes: buffer.to_vec(),
        });
        Ok(())
    }
}

fn pointer(address: u64) -> bool {
    (ADDRESS_MIN..ADDRESS_LIMIT).contains(&address) && address & 7 == 0
}

fn word64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes[..8].try_into().unwrap())
}

fn word32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn field64(fields: &[u8], offset: u64) -> u64 {
    word64(&fields[offset as usize..])
}

fn field32(fields: &[u8], offset: u64) -> u32 {
    word32(&fields[offset as usize..])
}

fn require(condition: bool, reason: &'static str) -> io::Result<()> {
    if condition {
        Ok(())
    } else {
        Err(invalid(reason))
    }
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, reason)
}

/// Fails with a torn read: the game changed a value while it was being read. This is not
/// malformed data, and the next poll validates everything again.
fn stable(condition: bool, reason: &'static str) -> io::Result<()> {
    if condition {
        Ok(())
    } else {
        Err(io::Error::new(ErrorKind::Interrupted, reason))
    }
}

pub(crate) fn torn(error: &io::Error) -> bool {
    error.kind() == ErrorKind::Interrupted && error.raw_os_error().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeSet;

    mod bench;

    const IMAGE: Image = Image {
        base: 0x4000_0000,
        size: CAMERA_RVA + 8,
    };
    const ROOT: u64 = IMAGE.base + ROOT_RVA;
    const CTRL: u64 = 0x14_000;
    const LOG: u64 = 0x15_000;
    const CLOCK_AT: u64 = 0x18_000 + CLOCK;
    const ENTRIES: u64 = 0x19_000 + ARRAY_DATA;
    const VALUES: u64 = 0x1e_000 + ARRAY_DATA;
    const MAPD: u64 = 0x50_000;
    const GRID: u64 = 0x52_000;
    const TILES: u64 = 0x55_000;
    const MGR: u64 = 0x59_000;
    const CHARS: u64 = 0x5b_000;
    const ITEMS: u64 = 0x5d_000;
    const LOCAL: u64 = 0x61_000;
    const OTHER: u64 = 0x62_000;
    const MACHINE: u64 = 0x76_000;
    const ACTIVE: u64 = 0x77_000;
    const CENTER: u64 = 0x78_000;
    const OBSERVER: u64 = 0x79_000;
    const AREAS: u64 = 0x7b_000;
    const AREA: u64 = 0x7c_000 + ARRAY_DATA + 4;
    const FINISHED: u64 = 0x80_000 + 0x14;
    const CARD: u64 = 0x84_000;
    const VIEW: u64 = 0xc3_000;
    const SEAT: u32 = 3;

    /// The byte at `at` within a read of `bytes` at `address`, if the read covers it. Readers
    /// may take a field alone or with its neighbours, so races target addresses, not reads.
    fn byte_at(address: u64, bytes: &mut [u8], at: u64) -> Option<&mut u8> {
        bytes.get_mut(usize::try_from(at.checked_sub(address)?).ok()?)
    }

    fn covers(address: u64, bytes: &[u8], at: u64) -> bool {
        at.checked_sub(address)
            .is_some_and(|i| i < bytes.len() as u64)
    }

    /// Overwrites the bytes of `value` at `at` that a read at `address` covers.
    fn patch(address: u64, bytes: &mut [u8], at: u64, value: &[u8]) {
        for (i, &byte) in value.iter().enumerate() {
            if let Some(slot) = byte_at(address, bytes, at + i as u64) {
                *slot = byte;
            }
        }
    }

    /// A managed allocation is contiguous: fields an object leaves unset read as zero up to
    /// this size (past `Character`'s last field), so readers may take several fields at once.
    const OBJECT_SPAN: u64 = 0x600;

    #[derive(Default)]
    struct Scene {
        bytes: BTreeMap<u64, u8>,
        name_offset: u64,
        classes: BTreeSet<u64>,
        /// Addresses whose header names a registered class.
        objects: BTreeSet<u64>,
    }

    impl Scene {
        fn new() -> Self {
            let mut s = Self {
                name_offset: 0x30_000,
                ..Self::default()
            };
            s.class(0x11_000, "BattleController", "Torappu.Battle");
            s.class(0x12_000, "SingletonMonoBehaviour`1", "Torappu");
            let links = [
                (ROOT, 0x11_000),
                (0x11_000 + CLASS_PARENT, 0x12_000),
                (0x12_000 + STATIC_FIELDS, 0x13_000),
                (0x13_000, CTRL),
                (CTRL, 0x11_000),
                (CTRL + NATIVE, 0x20_000),
                (CTRL + LOGGER, LOG),
                (CTRL + LEVEL, 0),
                (LOG + OWNER, CTRL),
                (LOG + STATS, 0x16_000),
                (CTRL + GAME_MODE, 0x29_000),
                (0x16_000 + ROWS, 0x17_000),
                (0x11_000 + STATIC_FIELDS, 0x18_000),
                (ENTRIES, 0x1a_000),
                (ENTRIES + 8, 0x1c_000),
                (ENTRIES + 16, 0x1b_000),
                (ENTRIES + 24, 0),
                (0x1c_000 + DAMAGE, 0x1d_000),
            ];
            for (field, ptr) in links {
                s.u64(field, ptr);
            }
            for (object, class, name, namespace) in [
                (LOG, 0x21_000, "BattleLogger", "Torappu.Battle"),
                (0x16_000, 0x22_000, "BattleStats", ""),
                (0x17_000, 0x23_000, "ListDict`2", "Torappu"),
                (
                    0x19_000,
                    0x2a_000,
                    "KeyValuePair`2[]",
                    "System.Collections.Generic",
                ),
                (0x1c_000, 0x24_000, "CharAdvancedStats", ""),
                (0x1d_000, 0x25_000, "List`1", "System.Collections.Generic"),
                (0x29_000, 0x27_000, "AutoChessGameMode", ""),
            ] {
                s.class(class, name, namespace);
                s.u64(object, class);
            }
            s.class(0x26_000, "String", "System");
            for (object, key) in [(0x1a_000, "char_example"), (0x1b_000, "token_example")] {
                s.u64(object, 0x26_000);
                s.u32(object + 16, key.len() as u32);
                for (i, unit) in key.encode_utf16().enumerate() {
                    s.put(object + 20 + 2 * i as u64, &unit.to_le_bytes());
                }
            }
            s.list(0x17_000, 0x19_000, 2);
            s.list(0x1d_000, 0x1e_000, 6);
            for (i, value) in [f32::NAN, 15.5, 31.0, 7.0, 1234.0, 9.0]
                .into_iter()
                .enumerate()
            {
                s.u32(VALUES + 4 * i as u64, value.to_bits());
            }
            s.clock(60, 2 * SECOND + SECOND / 2);
            s.u32(CTRL + STATE, 2);
            s.garrison();
            s.board();
            s
        }

        fn dictionary(&mut self, dict: u64, array: u64, key: u32, value: u64) {
            self.put(dict + 0x18, &[0; 24]);
            self.u64(dict + 0x18, array);
            self.u32(dict + 0x20, 1);
            self.u64(array + ARRAY_LENGTH, 1);
            self.put(array + ARRAY_DATA, &[0; 24]);
            self.u32(array + ARRAY_DATA + 8, key);
            self.u64(array + ARRAY_DATA + 16, value);
        }

        fn garrison(&mut self) {
            let auto = "Torappu.Battle.AutoChess";
            let data = "Torappu.Battle.DataCenter";
            for (object, name, ns) in [
                (0x70_000, "SingletonHost", ""),
                (0x71_000, "Dictionary`2", "System.Collections.Generic"),
                (0x72_000, "Entry[]", ""),
                (0x73_000, "AutoChessGameManager", auto),
                (0x74_000, "AutoChessGameStatus", auto),
                (0x75_000, "AutoChessGameStateModel", ""),
                (MACHINE, "AutoChessGameStateMachine", ""),
                (ACTIVE, "AutoChessGameState", ""),
                (CENTER, "AutoChessDataCenter", data),
                (OBSERVER, "AutoChessObModel", auto),
                (0x7a_000, "AutoChessMapAreaManager", auto),
                (AREAS, "ListDict`2", "Torappu"),
                (0x7c_000, "KeyValuePair`2[]", "System.Collections.Generic"),
                (0x7d_000, "AutoChessBattleStatusDataModel", auto),
                (0x7e_000, "Dictionary`2", "System.Collections.Generic"),
                (0x7f_000, "Entry[]", ""),
                (0x80_000, "SelfBattleRoundStatus", ""),
                (0x81_000, "AutoChessDataIndexer", data),
                (0x82_000, "ListDict`2", "Torappu"),
                (0x83_000, "KeyValuePair`2[]", "System.Collections.Generic"),
                (CARD, "ChessInst", auto),
                (0x85_000, "ChessInst", auto),
            ] {
                let class = object + 0x20_000;
                self.class(class, name, ns);
                self.u64(object, class);
            }
            for (at, value) in [
                (CTRL + 0x2e8, 0x70_000),
                (0x70_010, 0x71_000),
                (0x73_038, 0x74_000),
                (0x74_010, 0x75_000),
                (0x75_018, MACHINE),
                (MACHINE + 0x60, ACTIVE),
                (0x73_040, CENTER),
                (CENTER + 0x118, OBSERVER),
                (0x73_070, 0x7a_000),
                (0x7a_068, AREAS),
                (CENTER + 0xf0, 0x7d_000),
                (0x7d_020, 0x7e_000),
                (CENTER + 0x128, 0x81_000),
                (0x81_0c0, 0x82_000),
            ] {
                self.u64(at, value);
            }
            self.dictionary(0x71_000, 0x72_000, 0, 0x73_000);
            self.dictionary(0x7e_000, 0x7f_000, SEAT, 0x80_000);
            self.put(FINISHED, &[0]);
            self.put(ACTIVE + 0x10, &[0]);
            self.u32(CENTER + 0x38, SEAT);
            self.u32(CENTER + 0x3c, 11);
            self.u32(OBSERVER + 0x18, SEAT);
            self.u32(OBSERVER + 0x1c, SEAT);
            self.u32(OBSERVER + 0x20, 0);
            self.u32(OBSERVER + 0x24, SEAT);
            self.list(AREAS, 0x7c_000, 1);
            self.u32(AREA - 4, SEAT);
            self.list(0x82_000, 0x83_000, 2);
            for (i, chess, seat, unit) in [(0, CARD, SEAT, LOCAL), (1, 0x85_000, 2, OTHER)] {
                let row = 0x83_000 + ARRAY_DATA + 16 * i;
                let uid = 40 + i as u32;
                self.u64(row, u64::from(uid));
                self.u64(row + 8, chess);
                self.u32(chess + 0x30, seat);
                self.u32(chess + 0x40, 1);
                self.u32(chess + 0x44, uid);
                self.u64(chess + 0x50, unit);
                self.u32(unit + 0x548, uid);
            }
            // A seat number need not equal its assigned side.
            self.combat(4, 25, 1);
        }

        fn phase(&mut self, state: u32, sub: u32) {
            self.u32(MACHINE + 0x5c, state);
            self.u32(ACTIVE + 0x14, state);
            self.u32(ACTIVE + 0x18, sub);
        }

        fn combat(&mut self, state: u32, area: u32, side: u32) {
            self.phase(state, 3);
            self.u32(AREA, area);
            self.u32(CTRL + PLAYER_SIDE, side);
            self.u32(CARD + 0x40, side);
            self.u32(LOCAL + UNIT_SIDE, side);
        }

        /// A 2×3 map whose cells hold tile indices 0 to 5, and three units: a trap, this
        /// player's operator on the high-ground tile 4 (row 1, column 1), and the other player's.
        fn board(&mut self) {
            for (object, class, name, namespace) in [
                (MAPD, 0x51_000, "MapData", "Torappu"),
                (GRID, 0x53_000, "Int16[,]", "System"),
                (TILES, 0x56_000, "TileData[]", "Torappu"),
                (0x57_400, 0x58_000, "TileData", "Torappu"),
                (MGR, 0x5a_000, "UnitManager", "Torappu.Battle"),
                (CHARS, 0x5c_000, "UnorderedArray`1", "Torappu"),
                (ITEMS, 0x5e_000, "Unit[]", "Torappu.Battle"),
                (0x60_000, 0x64_000, "Trap", "Torappu.Battle"),
                (LOCAL, 0x65_000, "Character", "Torappu.Battle"),
                (0x66_000, 0x67_000, "Tile", "Torappu.Battle"),
            ] {
                self.class(class, name, namespace);
                self.u64(object, class);
            }
            self.u64(OTHER, 0x65_000);
            let level = "Activities/ACT3AUTOCHESS/level_act3autochess_m01";
            self.u64(0x68_000, 0x26_000);
            self.u32(0x68_000 + 16, level.len() as u32);
            for (i, unit) in level.encode_utf16().enumerate() {
                self.put(0x68_000 + 20 + 2 * i as u64, &unit.to_le_bytes());
            }
            for (field, value) in [
                (CTRL + LEVEL_ID, 0x68_000),
                (CTRL + MAP_DATA, MAPD),
                (MAPD + MAP_GRID, GRID),
                (MAPD + MAP_TILES, TILES),
                (GRID + ARRAY_BOUNDS, 0x54_000),
                (0x54_000, 2),
                (0x54_008, 0),
                (0x54_010, 3),
                (0x54_018, 0),
                (GRID + ARRAY_LENGTH, 6),
                (TILES + ARRAY_LENGTH, 6),
                (CTRL + UNIT_MANAGER, MGR),
                (MGR + CHARACTERS, CHARS),
                (CHARS + UNIT_ITEMS, ITEMS),
                (ITEMS + ARRAY_LENGTH, 8),
                (ITEMS + ARRAY_DATA, 0x60_000),
                (ITEMS + ARRAY_DATA + 8, LOCAL),
                (ITEMS + ARRAY_DATA + 16, OTHER),
                (LOCAL + UNIT_ID, 0x1a_000),
                (LOCAL + ROOT_TILE, 0x66_000),
                (0x66_000 + TILE_DATA, 0x57_400),
            ] {
                self.u64(field, value);
            }
            for index in 0..6u16 {
                let at = u64::from(index);
                self.put(GRID + ARRAY_DATA + 2 * at, &index.to_le_bytes());
                self.u64(TILES + ARRAY_DATA + 8 * at, 0x57_000 + 0x100 * at);
            }
            self.u32(0x57_400 + HEIGHT_TYPE, 1);
            self.u32(CHARS + UNIT_COUNT, 3);
            // Even a teammate with the same side, operator and tile is not our unit.
            self.u32(OTHER + UNIT_SIDE, 1);
            self.u64(OTHER + UNIT_ID, 0x1a_000);
            self.u64(OTHER + ROOT_TILE, 0x66_000);
        }

        fn camera(&mut self, controller: u64) {
            self.class(0xc0_000, "CameraController", "Torappu.Battle");
            self.class(0xc1_000, "SingletonMonoBehaviour`1", "Torappu");
            self.class(0xc4_000, "Camera", "UnityEngine");
            for (at, value) in [
                (IMAGE.base + CAMERA_RVA, 0xc0_000),
                (0xc0_000 + CLASS_PARENT, 0xc1_000),
                (0xc1_000 + STATIC_FIELDS, 0xc2_000),
                (0xc2_000, controller),
                (controller, 0xc0_000),
                (controller + ACTIVE_CAMERA, 0xc5_000),
                (0xc5_000, 0xc4_000),
                (0xc5_000 + NATIVE, 0xc6_000),
            ] {
                self.u64(at, value);
            }
            for (i, v) in [
                -22.4_f32,
                -19.51,
                -9.26,
                -0.258_819,
                0.0,
                0.0,
                0.965_925_9,
                40.0,
            ]
            .into_iter()
            .enumerate()
            {
                self.u32(controller + CAMERA_POSE + i as u64 * 4, v.to_bits());
            }
        }

        fn put(&mut self, address: u64, bytes: &[u8]) {
            self.bytes.extend(
                bytes
                    .iter()
                    .enumerate()
                    .map(|(i, &byte)| (address + i as u64, byte)),
            );
        }

        fn u64(&mut self, address: u64, value: u64) {
            self.put(address, &value.to_le_bytes());
            if self.classes.contains(&value) {
                self.objects.insert(address);
            }
        }

        fn u32(&mut self, address: u64, value: u32) {
            self.put(address, &value.to_le_bytes());
        }

        fn class(&mut self, class: u64, name: &str, namespace: &str) {
            self.classes.insert(class);
            for (offset, text) in [(16, name), (24, namespace)] {
                let at = self.name_offset;
                self.name_offset += 64;
                self.u64(class + offset, at);
                let mut metadata_slot = [0; 64];
                metadata_slot[..text.len()].copy_from_slice(text.as_bytes());
                self.put(at, &metadata_slot);
            }
        }

        fn list(&mut self, object: u64, items: u64, count: u32) {
            self.u64(object + LIST_HEAD, items);
            self.u32(object + LIST_HEAD + 8, count);
            self.u32(object + LIST_HEAD + 12, 0);
            self.u64(items + ARRAY_LENGTH, u64::from(count));
            // The backing array is an allocation with a header, whatever its element class.
            self.objects.insert(items);
        }

        fn clock(&mut self, frame: u32, time: i64) {
            self.u32(CLOCK_AT, frame);
            self.u64(CLOCK_AT + 4, time as u64);
        }
    }

    impl Memory for Scene {
        fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
            for (i, byte) in bytes.iter_mut().enumerate() {
                let at = address + i as u64;
                *byte = match self.bytes.get(&at) {
                    Some(&byte) => byte,
                    None if self
                        .objects
                        .range(..=at)
                        .next_back()
                        .is_some_and(|start| at - start < OBJECT_SPAN) =>
                    {
                        0
                    }
                    None => return Err(invalid("fixture read outside populated bytes")),
                };
            }
            Ok(())
        }
    }

    fn live(decoder: &mut Decoder, memory: &impl Memory) -> Frame {
        let Snapshot::Live(frame) = decoder.sample(memory, IMAGE).unwrap() else {
            panic!("expected a verified local frame");
        };
        frame
    }

    #[test]
    fn wrong_pair_arrays_reject_ownership_or_counters_but_only_hide_optional_tiles() {
        for (name, namespace) in [
            ("Entry[]", "System.Collections.Generic"),
            ("KeyValuePair`2[]", "Torappu"),
        ] {
            for array in [0x7c_000, 0x19_000, 0x83_000] {
                let mut scene = Scene::new();
                scene.class(0xb0_000, name, namespace);
                scene.u64(array, 0xb0_000);
                let mut decoder = Decoder::default();
                if array == 0x83_000 {
                    let frame = live(&mut decoder, &scene);
                    assert_eq!(frame.operators["char_example"].physical, 15.5);
                    assert!(frame.board.is_none());
                } else {
                    assert!(matches!(
                        decoder.sample(&scene, IMAGE),
                        Err(error) if error.kind() == io::ErrorKind::InvalidData
                    ));
                }
            }
        }
    }

    #[test]
    fn reads_damage_and_healing_only_for_character_keys() {
        let frame = live(&mut Decoder::default(), &Scene::new());
        assert_eq!(
            (frame.frame, frame.game_seconds, frame.ended),
            (60, 2.5, false)
        );
        assert_eq!(
            frame.operators,
            BTreeMap::from([(
                "char_example".into(),
                OperatorDamage {
                    physical: 15.5,
                    arts: 31.0,
                    true_damage: 7.0,
                    elemental: 9.0,
                    healing: 1234.0,
                }
            )])
        );
    }

    #[test]
    fn skips_damage_in_other_game_modes() {
        let mut scene = Scene::new();
        scene.class(0x28_000, "OtherGameMode", "");
        scene.u64(0x29_000, 0x28_000);
        let mut decoder = Decoder::default();
        assert!(matches!(
            decoder.sample(&scene, IMAGE).unwrap(),
            Snapshot::Waiting
        ));
        scene.u64(0x29_000, 0x27_000);
        assert_eq!(live(&mut decoder, &scene).round_marker, 1);
    }

    #[test]
    fn terminal_and_round_transitions() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let initial = live(&mut decoder, &scene);
        scene.u32(CTRL + STATE, 3);
        scene.clock(61, 3 * SECOND);
        let terminal = live(&mut decoder, &scene);
        assert!(terminal.ended);
        assert_eq!(terminal.round_marker, initial.round_marker);
        assert_eq!(terminal.operators, initial.operators);
        scene.u32(CTRL + STATE, 2);
        scene.clock(62, 2 * SECOND);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            initial.round_marker + 1
        );
        scene.clock(1, 3 * SECOND);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            initial.round_marker + 2
        );
        scene.u64(CTRL + NATIVE, 0x40_000);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            initial.round_marker + 3
        );
        // Type metadata never returns to its lazy token once set: only a new reader sees it.
        scene.u64(ROOT, LAZY_ROOT);
        assert!(matches!(
            Decoder::default().sample(&scene, IMAGE).unwrap(),
            Snapshot::Waiting
        ));
        scene.u64(ROOT, 0x11_000);
        scene.u64(0x13_000, 0);
        assert!(matches!(
            decoder.sample(&scene, IMAGE).unwrap(),
            Snapshot::Waiting
        ));
        // The slot still names a replaced controller's memory, now holding another object.
        scene.u64(0x13_000, LOG);
        assert!(matches!(
            decoder.sample(&scene, IMAGE).unwrap(),
            Snapshot::Waiting
        ));
        scene.u64(0x13_000, CTRL);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            initial.round_marker + 4
        );
    }

    #[test]
    fn ignores_stale_rows_in_events_preparation_and_battle_transitions() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let first = live(&mut decoder, &scene);
        // A table may still contain the previous battle's rows. Do not even decode it.
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        for (states, expected) in [
            (&[0, 1][..], Phase::Loading),
            (&[2, 3], Phase::Preparing),
            (&[7, 8], Phase::Settling),
            (&[100, 101], Phase::Waiting),
            (&[102, 103, 104], Phase::Restarting),
        ] {
            for &state in states {
                scene.phase(state, 3);
                assert!(
                    matches!(decoder.sample(&scene, IMAGE), Ok(Snapshot::State(p)) if p == expected)
                );
            }
        }
        scene.combat(5, 30, 2);
        for sub in [0, 1, 2] {
            scene.phase(5, sub);
            assert!(matches!(
                decoder.sample(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Starting))
            ));
        }
        scene.phase(5, 4);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Settling))
        ));
        scene.u32(VALUES + 4, 33.0f32.to_bits());
        scene.combat(5, 30, 2);
        let joint = live(&mut decoder, &scene);
        assert_eq!(joint.round_marker, first.round_marker + 1);
        assert_eq!(joint.operators["char_example"].physical, 33.0);
    }

    #[test]
    fn a_new_type_splits_even_when_the_clock_does_not_restart_but_a_hud_round_alone_does_not() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let normal = live(&mut decoder, &scene);
        scene.phase(9, 0);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Paused))
        ));
        scene.combat(4, 25, 1);
        assert_eq!(live(&mut decoder, &scene).round_marker, normal.round_marker);
        scene.combat(5, 29, 1);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            normal.round_marker + 1
        );
        scene.combat(6, 34, 4);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            normal.round_marker + 2
        );
        // The HUD round advancing while the battle, its clock and its counters go on is the
        // round finishing, not a new engagement; a reset table or clock is.
        scene.u32(CENTER + 0x3c, 12);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            normal.round_marker + 2
        );
        scene.u32(CENTER + 0x3c, 13);
        scene.u32(VALUES + 4, 1f32.to_bits());
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            normal.round_marker + 3
        );
        scene.u32(CENTER + 0x3c, 15);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            normal.round_marker + 4
        );
    }

    #[test]
    fn a_battle_keeps_its_group_when_the_hud_round_advances_as_it_ends() {
        enum Advance {
            Before,
            With,
            After,
        }
        for (kind, area, flag) in [(4, 25, FINISHED), (5, 29, ACTIVE + 0x10)] {
            for advance in [Advance::Before, Advance::With, Advance::After] {
                let mut scene = Scene::new();
                scene.combat(kind, area, 1);
                let mut decoder = Decoder::default();
                scene.u32(0x17_000 + LIST_HEAD + 8, 0);
                live(&mut decoder, &scene);
                scene.u32(0x17_000 + LIST_HEAD + 8, 2);
                let battle = live(&mut decoder, &scene);
                assert!(!battle.estimated);
                scene.clock(61, 3 * SECOND);
                // The round counter moves on before, with or after the completion shows.
                match advance {
                    Advance::Before => {
                        scene.u32(CENTER + 0x3c, 12);
                        let last = live(&mut decoder, &scene);
                        assert_eq!(last.round_marker, battle.round_marker);
                        assert!(!last.estimated && !last.ended);
                    }
                    Advance::With => scene.u32(CENTER + 0x3c, 12),
                    // An ended group is settled; its table is not read under the new round.
                    Advance::After => {
                        scene.put(flag, &[1]);
                        let end = live(&mut decoder, &scene);
                        assert!(end.ended && !end.estimated);
                        assert_eq!(end.round_marker, battle.round_marker);
                        scene.u32(CENTER + 0x3c, 12);
                        assert!(matches!(
                            decoder.sample(&scene, IMAGE),
                            Ok(Snapshot::State(Phase::Settling))
                        ));
                        continue;
                    }
                }
                scene.put(flag, &[1]);
                let end = live(&mut decoder, &scene);
                assert!(end.ended && !end.estimated);
                assert_eq!(end.round_marker, battle.round_marker);
                assert_eq!(end.operators, battle.operators);
            }
        }
    }

    #[test]
    fn only_continuing_counters_can_finish_a_battle_across_a_hud_change() {
        for (hud, damage, accepted) in [(12, 1f32, false), (12, 99., true), (11, 1., true)] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            let first = live(&mut decoder, &scene);
            scene.u32(CENTER + 0x3c, hud);
            scene.put(FINISHED, &[1]);
            scene.clock(61, 3 * SECOND);
            scene.u32(0x1d_000 + LIST_HEAD + 12, 1);
            scene.u32(VALUES + 4, damage.to_bits());
            if accepted {
                let end = live(&mut decoder, &scene);
                assert!(end.ended);
                assert_eq!(end.round_marker, first.round_marker);
                assert_eq!(end.operators["char_example"].physical, f64::from(damage));
            } else {
                for _ in 0..2 {
                    assert!(matches!(
                        decoder.sample(&scene, IMAGE),
                        Ok(Snapshot::State(Phase::Settling))
                    ));
                }
            }
        }
    }

    #[test]
    fn a_correction_follows_the_hud_of_an_empty_end_without_changing_groups() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let mut history = crate::record::RoundHistory::default();
        let first = live(&mut decoder, &scene);
        let marker = first.round_marker;
        history.observe(first).unwrap();
        scene.u32(CENTER + 0x3c, 12);
        scene.put(FINISHED, &[1]);
        scene.clock(61, 3 * SECOND);
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        let carried = history.observe(live(&mut decoder, &scene)).unwrap();
        assert!(carried.frame.ended && carried.counters_carried_forward);
        assert_eq!(carried.frame.operators["char_example"].physical, 15.5);
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        scene.u32(VALUES + 4, 1f32.to_bits());
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Settling))
        ));
        // Only the first confirmed measurement under HUD 12 must continue HUD 11.
        for damage in [99f32, 1.] {
            scene.u32(VALUES + 4, damage.to_bits());
            let corrected = history.observe(live(&mut decoder, &scene)).unwrap();
            assert!(corrected.frame.ended && !corrected.counters_carried_forward);
            assert_eq!(corrected.frame.round_marker, marker);
            assert_eq!(
                corrected.frame.operators["char_example"].physical,
                f64::from(damage)
            );
        }
    }

    #[test]
    fn an_ended_battle_whose_round_moves_on_during_a_read_skips_it() {
        /// Once the counters are read, the HUD round has advanced.
        struct Advancing<'a>(&'a Scene, Cell<bool>);
        impl Memory for Advancing<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.0.read(address, bytes)?;
                if covers(address, bytes, VALUES) {
                    self.1.set(true);
                }
                if self.1.get() {
                    patch(address, bytes, CENTER + 0x3c, &12u32.to_le_bytes());
                }
                Ok(())
            }
        }
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        live(&mut decoder, &scene);
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        live(&mut decoder, &scene);
        scene.put(FINISHED, &[1]);
        let end = live(&mut decoder, &scene);
        assert!(end.ended && !end.estimated);
        decoder.plan = FetchPlan::default();
        assert!(matches!(
            decoder.sample(&Advancing(&scene, Cell::new(false)), IMAGE),
            Ok(Snapshot::Skipped)
        ));
        // Settlement corrections of the same round stay in its group, not estimated.
        scene.u32(VALUES + 4, 20f32.to_bits());
        let corrected = live(&mut decoder, &scene);
        assert!(corrected.ended && !corrected.estimated);
        assert_eq!(corrected.round_marker, end.round_marker);
    }

    #[test]
    fn a_tick_during_placement_keeps_the_frame_of_its_counters_and_a_rewind_does_not() {
        /// The clock moves once the counters' recheck has read it, the second clock read.
        struct Ticking<'a> {
            scene: &'a Scene,
            frame: u32,
            clock_reads: Cell<u32>,
        }
        impl Memory for Ticking<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if self.clock_reads.get() >= 2 {
                    patch(address, bytes, CLOCK_AT, &self.frame.to_le_bytes());
                }
                if covers(address, bytes, CLOCK_AT) {
                    self.clock_reads.set(self.clock_reads.get() + 1);
                }
                Ok(())
            }
        }
        let scene = Scene::new();
        let mut decoder = Decoder::default();
        let ticking = |frame| Ticking {
            scene: &scene,
            frame,
            clock_reads: Cell::new(0),
        };
        let Ok(Snapshot::Live(frame)) = decoder.sample_stats(&ticking(61), IMAGE) else {
            panic!("expected the frame of the counters' tick");
        };
        assert_eq!(frame.frame, 60);
        assert_eq!(frame.board.unwrap().units.len(), 1);
        assert!(decoder.camera_target().is_some());
        assert!(matches!(
            decoder.sample_stats(&ticking(59), IMAGE),
            Ok(Snapshot::Interrupted(_))
        ));
        assert!(decoder.camera_target().is_none());
    }

    #[test]
    fn the_game_moving_on_during_a_status_only_poll_skips_it() {
        /// Once the state machine is read, `at` reads as `value`.
        struct MovingOn<'a> {
            scene: &'a Scene,
            at: u64,
            value: u32,
            seen: Cell<bool>,
        }
        impl Memory for MovingOn<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if self.seen.get() {
                    patch(address, bytes, self.at, &self.value.to_le_bytes());
                }
                if covers(address, bytes, MACHINE + 0x5c) {
                    self.seen.set(true);
                }
                Ok(())
            }
        }
        let mut scene = Scene::new();
        scene.phase(2, 0);
        scene.u32(CTRL + STATE, 1);
        // The battle state advances, the side is assigned, or the garrison state changes.
        for (at, value) in [
            (CTRL + STATE, 2),
            (CTRL + PLAYER_SIDE, 2),
            (MACHINE + 0x5c, 9),
        ] {
            let mut decoder = Decoder::default();
            let moving = MovingOn {
                scene: &scene,
                at,
                value,
                seen: Cell::new(false),
            };
            assert!(
                matches!(decoder.sample_stats(&moving, IMAGE), Ok(Snapshot::Skipped)),
                "{at:x}"
            );
            assert!(matches!(
                decoder.sample_stats(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Preparing))
            ));
        }
    }

    #[test]
    fn a_joint_defense_does_not_start_on_the_table_its_battle_ended_with() {
        for begin in [false, true] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            scene.u32(0x17_000 + LIST_HEAD + 8, 0);
            live(&mut decoder, &scene);
            scene.u32(0x17_000 + LIST_HEAD + 8, 2);
            let battle = live(&mut decoder, &scene);
            scene.put(FINISHED, &[1]);
            let ended = live(&mut decoder, &scene);
            assert!(ended.ended && !ended.estimated);
            assert_eq!(ended.round_marker, battle.round_marker);

            // The first MAIN can arrive directly, or after a BEGIN with the same stale table.
            scene.put(FINISHED, &[0]);
            scene.combat(5, 29, 1);
            scene.clock(90, 3 * SECOND);
            if begin {
                scene.phase(5, 2);
                assert!(matches!(
                    decoder.sample(&scene, IMAGE),
                    Ok(Snapshot::State(Phase::Starting))
                ));
                scene.phase(5, 3);
            }
            for _ in 0..2 {
                assert!(matches!(
                    decoder.sample(&scene, IMAGE),
                    Ok(Snapshot::State(Phase::Starting))
                ));
            }
            scene.u32(0x17_000 + LIST_HEAD + 8, 0);
            let cleared = live(&mut decoder, &scene);
            assert!(cleared.operators.is_empty());
            scene.u32(0x17_000 + LIST_HEAD + 8, 2);
            scene.u32(VALUES + 4, 1f32.to_bits());
            let defense = live(&mut decoder, &scene);
            assert_eq!(defense.round_marker, battle.round_marker + 1);
            assert!(!defense.estimated);
        }

        // Counters that moved on are a battle in progress, as before.
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        live(&mut decoder, &scene);
        scene.put(FINISHED, &[1]);
        live(&mut decoder, &scene);
        scene.put(FINISHED, &[0]);
        scene.combat(5, 29, 1);
        scene.u32(VALUES + 4, 9999f32.to_bits());
        assert!(live(&mut decoder, &scene).estimated);
    }

    #[test]
    fn accepts_all_mapped_sides_and_places_only_verified_local_cards() {
        for (kind, area, side) in [
            (4, 25, 1),
            (4, 26, 2),
            (4, 27, 3),
            (4, 28, 4),
            (5, 29, 1),
            (5, 30, 2),
            (6, 31, 1),
            (6, 32, 2),
            (6, 33, 3),
            (6, 34, 4),
        ] {
            let mut scene = Scene::new();
            scene.combat(kind, area, side);
            let frame = live(&mut Decoder::default(), &scene);
            assert_eq!(frame.board.unwrap().units.len(), 1);
            assert_eq!(frame.operators["char_example"].healing, 1234.0);
        }
    }

    #[test]
    fn a_warm_fetch_never_reads_the_previous_table_without_a_local_view() {
        struct Guarded(Scene);
        impl Memory for Guarded {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                for at in [LOG, ENTRIES, 0x1d_000 + LIST_HEAD, VALUES + 4] {
                    assert!(!covers(address, bytes, at), "read {at:x} before ownership");
                }
                self.0.read(address, bytes)
            }
        }
        for (field, value, expected) in [
            (OBSERVER + 0x1c, 2, Phase::Spectating),
            (OBSERVER + 0x24, 2, Phase::Uncertain),
            (CTRL + PLAYER_SIDE, 0, Phase::Uncertain),
            (AREA, 26, Phase::Uncertain),
        ] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            live(&mut decoder, &scene);
            scene.u32(field, value);
            assert!(matches!(
                decoder.sample_stats(&Guarded(scene), IMAGE),
                Ok(Snapshot::State(phase)) if phase == expected
            ));
        }
    }

    #[test]
    fn spectating_never_reads_counters_and_resuming_with_mixed_rows_is_estimated() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        assert!(live(&mut decoder, &scene).operators.is_empty());
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        let first = live(&mut decoder, &scene);
        assert!(!first.estimated);
        scene.u32(OBSERVER + 0x1c, 2);
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Spectating))
        ));
        scene.u32(OBSERVER + 0x1c, SEAT);
        scene.u32(VALUES + 4, 999.0f32.to_bits());
        let resumed = live(&mut decoder, &scene);
        assert_eq!(resumed.round_marker, first.round_marker);
        assert!(resumed.estimated);
        assert_eq!(resumed.operators["char_example"].physical, 999.0);
        assert_eq!(resumed.board.unwrap().units.len(), 1);
        scene.combat(5, 30, 2);
        scene.u32(OBSERVER + 0x1c, 2);
        scene.u32(AREAS + LIST_HEAD + 8, 0);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Spectating))
        ));
        scene.u32(CENTER + 0x3c, 12);
        scene.u32(OBSERVER + 0x1c, SEAT);
        scene.u32(AREAS + LIST_HEAD + 8, 1);
        scene.combat(4, 27, 3);
        scene.u32(VALUES + 4, 5.0f32.to_bits());
        let next = live(&mut decoder, &scene);
        assert_eq!(next.round_marker, first.round_marker + 1);
        assert_eq!(next.operators["char_example"].physical, 5.0);
    }

    #[test]
    fn spectating_a_new_engagement_without_preparation_cannot_settle_the_old_one() {
        for (field, value, phase) in [
            (OBSERVER + 0x1c, 2, Phase::Spectating),
            (OBSERVER + 0x24, 2, Phase::Uncertain),
            (CTRL + PLAYER_SIDE, 0, Phase::Uncertain),
        ] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            let first = live(&mut decoder, &scene);
            assert!(!first.ended);
            scene.u32(CENTER + 0x3c, 12);
            scene.u32(field, value);
            scene.u32(VALUES + 4, f32::NAN.to_bits());
            assert!(matches!(
                decoder.sample(&scene, IMAGE),
                Ok(Snapshot::State(actual)) if actual == phase
            ));
            for state in [7, 8] {
                scene.phase(state, 0);
                assert!(matches!(
                    decoder.sample(&scene, IMAGE),
                    Ok(Snapshot::State(Phase::Settling))
                ));
            }
        }
    }

    #[test]
    fn an_uncertain_side_can_resume_the_same_engagement() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let first = live(&mut decoder, &scene);
        scene.u32(CTRL + PLAYER_SIDE, 0);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Uncertain))
        ));
        scene.u32(CTRL + PLAYER_SIDE, 1);
        scene.u32(VALUES + 4, 42.0f32.to_bits());
        let resumed = live(&mut decoder, &scene);
        assert_eq!(resumed.round_marker, first.round_marker);
        assert_eq!(resumed.operators["char_example"].physical, 42.0);
        assert!(resumed.estimated);
    }

    #[test]
    fn rising_team_totals_cannot_hide_a_reset_or_a_replaced_operator() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let count = 0x17_000 + LIST_HEAD + 8;
        scene.u32(count, 0);
        let baseline = live(&mut decoder, &scene);
        scene.u32(count, 2);
        let second = 0x89_000 + ARRAY_DATA;
        scene.u64(ENTRIES + 24, 0x87_000);
        scene.u64(0x87_000, 0x24_000);
        scene.u64(0x87_000 + DAMAGE, 0x88_000);
        scene.u64(0x88_000, 0x25_000);
        scene.list(0x88_000, 0x89_000, 6);
        scene.put(second, &[0; 24]);
        scene.u32(0x1b_000 + 16, 6);
        for (index, unit) in "char_b".encode_utf16().enumerate() {
            scene.put(0x1b_000 + 20 + 2 * index as u64, &unit.to_le_bytes());
        }
        scene.u32(VALUES + 4, 100f32.to_bits());
        scene.u32(second + 4, 1f32.to_bits());
        let first = live(&mut decoder, &scene);
        assert_eq!(first.round_marker, baseline.round_marker);
        assert!(!first.estimated);

        scene.clock(90, 3 * SECOND);
        scene.u32(VALUES + 4, 10f32.to_bits());
        scene.u32(second + 4, 110f32.to_bits());
        let reset = live(&mut decoder, &scene);
        assert_eq!(reset.round_marker, first.round_marker + 1);
        assert!(reset.estimated);
        assert_eq!(reset.operators["char_b"].physical, 110.0);

        scene.u32(VALUES + 16, 10f32.to_bits());
        scene.u32(second + 16, 1500f32.to_bits());
        let healing = live(&mut decoder, &scene);
        assert_eq!(healing.round_marker, reset.round_marker + 1);
        // Replacing a row modifies the list: strings are immutable.
        scene.put(0x1b_000 + 30, &u16::from(b'c').to_le_bytes());
        scene.u32(0x17_000 + LIST_HEAD + 12, 1);
        let replaced = live(&mut decoder, &scene);
        assert_eq!(replaced.round_marker, healing.round_marker + 1);
        assert!(replaced.operators.contains_key("char_c"));

        scene.put(FINISHED, &[1]);
        scene.u32(second + 4, 5f32.to_bits());
        let correction = live(&mut decoder, &scene);
        assert!(correction.ended);
        assert_eq!(correction.round_marker, replaced.round_marker);
        assert_eq!(correction.operators["char_c"].physical, 5.0);
    }

    #[test]
    fn mid_battle_attach_gaps_and_a_reused_table_need_a_clean_baseline() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let joined = live(&mut decoder, &scene);
        assert!(joined.estimated);
        assert!(live(&mut Decoder::default(), &scene).estimated);
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        let reset = live(&mut decoder, &scene);
        assert_eq!(reset.round_marker, joined.round_marker + 1);
        assert!(reset.operators.is_empty() && !reset.estimated);
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        let clean = live(&mut decoder, &scene);
        assert_eq!(clean.round_marker, reset.round_marker);
        assert!(!clean.estimated);
        scene.clock(202, 7 * SECOND);
        let gap = live(&mut decoder, &scene);
        assert!(gap.estimated);
        assert_eq!(gap.round_marker, clean.round_marker);
        scene.u32(VALUES + 4, 1.0f32.to_bits());
        let lower = live(&mut decoder, &scene);
        assert_eq!(lower.round_marker, gap.round_marker + 1);
        assert!(lower.estimated);
        scene.phase(104, 0);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Restarting))
        ));
        scene.combat(4, 25, 1);
        let restarted = live(&mut decoder, &scene);
        assert_eq!(restarted.round_marker, lower.round_marker + 1);
        assert!(restarted.estimated);
    }

    #[test]
    fn missing_rows_are_not_a_clean_baseline_and_failed_reads_break_continuity() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        scene.u64(0x16_000 + ROWS, 0);
        let missing = live(&mut decoder, &scene);
        assert!(missing.operators.is_empty() && missing.estimated);
        scene.u64(0x16_000 + ROWS, 0x17_000);
        assert!(live(&mut decoder, &scene).estimated);
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        let clean = live(&mut decoder, &scene);
        assert!(!clean.estimated);
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        assert_eq!(
            decoder.sample(&scene, IMAGE).err().unwrap().kind(),
            ErrorKind::InvalidData
        );
        scene.u32(VALUES + 4, 8.0f32.to_bits());
        let resumed = live(&mut decoder, &scene);
        assert!(resumed.estimated);
        assert_eq!(resumed.round_marker, clean.round_marker);
    }

    #[test]
    fn local_help_and_boss_settle_on_their_own_state_and_can_correct_a_lost_side() {
        for (kind, area, side) in [(5, 30, 2), (6, 34, 4)] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            let mut history = crate::record::RoundHistory::default();
            scene.put(FINISHED, &[1]); // The ordinary round has already finished.
            scene.combat(kind, area, side);
            scene.phase(kind, 2);
            assert!(matches!(
                decoder.sample(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Starting))
            ));
            scene.phase(kind, 3);
            let first = live(&mut decoder, &scene);
            assert!(!first.ended);
            let marker = first.round_marker;
            history.observe(first).unwrap();
            scene.put(ACTIVE + 0x10, &[1]);
            scene.u32(CTRL + PLAYER_SIDE, 0);
            scene.u32(VALUES + 4, f32::NAN.to_bits());
            let end = history.observe(live(&mut decoder, &scene)).unwrap();
            assert!(end.frame.ended && end.counters_carried_forward && end.frame.board.is_none());
            assert_eq!(end.frame.round_marker, marker);
            assert_eq!(end.frame.operators["char_example"].physical, 15.5);
            scene.phase(kind, 4);
            scene.u32(CTRL + PLAYER_SIDE, side);
            scene.u32(VALUES + 4, 21.0f32.to_bits());
            let final_row = history.observe(live(&mut decoder, &scene)).unwrap();
            assert!(!final_row.counters_carried_forward);
            assert_eq!(final_row.frame.round_marker, marker);
            assert_eq!(final_row.frame.operators["char_example"].physical, 21.0);
            assert!(matches!(
                Decoder::default().sample(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Settling))
            ));
        }
    }

    #[test]
    fn losing_exclusive_ownership_at_settlement_only_qualifies_the_correction() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let mut history = crate::record::RoundHistory::default();
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        assert!(live(&mut decoder, &scene).operators.is_empty());
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        let first = live(&mut decoder, &scene);
        assert!(!first.estimated);
        let marker = first.round_marker;
        history.observe(first).unwrap();

        scene.put(FINISHED, &[1]);
        scene.list(AREAS, 0x7c_000, 2);
        scene.u32(AREA + 4, 1);
        scene.u32(AREA + 8, 25);
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        let carried = history.observe(live(&mut decoder, &scene)).unwrap();
        assert!(carried.frame.ended && carried.counters_carried_forward);
        assert!(!carried.frame.estimated);
        assert_eq!(carried.frame.operators["char_example"].physical, 15.5);

        scene.list(AREAS, 0x7c_000, 1);
        scene.u32(VALUES + 4, 42.0f32.to_bits());
        let corrected = history.observe(live(&mut decoder, &scene)).unwrap();
        assert!(corrected.frame.ended && corrected.frame.estimated);
        assert!(!corrected.counters_carried_forward);
        assert_eq!(corrected.frame.round_marker, marker);
        assert_eq!(corrected.frame.operators["char_example"].physical, 42.0);
    }

    #[test]
    fn explicit_settlement_after_clock_teardown_closes_only_the_known_group() {
        for (state, sub) in [(4, 4), (7, 3), (8, 3)] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            let mut history = crate::record::RoundHistory::default();
            let first = live(&mut decoder, &scene);
            history.observe(first.clone()).unwrap();
            scene.phase(state, sub);
            scene.clock(0, 0);
            scene.u32(VALUES + 4, f32::NAN.to_bits());
            let saved = history.observe(live(&mut decoder, &scene)).unwrap();
            assert!(saved.frame.ended && saved.counters_carried_forward);
            assert_eq!(saved.frame.operators, first.operators);
            assert_eq!(saved.frame.game_seconds, first.game_seconds);
            assert_eq!(saved.frame.round_marker, first.round_marker);
            assert_eq!(saved.frame.estimated, first.estimated);
            assert!(saved.frame.board.is_none());
            assert!(history.observe(live(&mut decoder, &scene)).is_none());
            assert!(matches!(
                Decoder::default().sample(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Settling))
            ));
            scene.u64(CTRL + NATIVE, 0x40_000);
            assert!(matches!(
                decoder.sample(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Settling))
            ));
        }
    }

    #[test]
    fn a_known_end_can_lose_the_entire_logger_and_still_recover() {
        for (at, original) in [(CTRL + LOGGER, LOG), (LOG + STATS, 0x16_000)] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            let mut history = crate::record::RoundHistory::default();
            let first = live(&mut decoder, &scene);
            history.observe(first).unwrap();
            scene.u64(at, 0);
            scene.put(FINISHED, &[1]);
            let end = history.observe(live(&mut decoder, &scene)).unwrap();
            assert!(end.counters_carried_forward && end.frame.estimated);
            scene.u64(at, original);
            scene.u32(VALUES + 4, 12.0f32.to_bits());
            let corrected = history.observe(live(&mut decoder, &scene)).unwrap();
            assert_eq!(corrected.frame.operators["char_example"].physical, 12.0);
            assert!(!corrected.counters_carried_forward);
        }
    }

    #[test]
    fn missing_counters_cannot_hide_a_switch_to_another_player() {
        for (at, original) in [
            (CTRL + LOGGER, LOG),
            (LOG + STATS, 0x16_000),
            (0x16_000 + ROWS, 0x17_000),
        ] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            let first = live(&mut decoder, &scene);
            scene.u64(at, 0);
            scene.u32(OBSERVER + 0x1c, 2);
            assert!(matches!(
                decoder.sample(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Spectating))
            ));
            scene.u64(at, original);
            scene.u32(OBSERVER + 0x1c, SEAT);
            scene.u32(VALUES + 4, 999.0f32.to_bits());
            let resumed = live(&mut decoder, &scene);
            assert!(resumed.estimated);
            assert_eq!(resumed.round_marker, first.round_marker);
            scene.u32(CENTER + 0x3c, 12);
            scene.u32(VALUES + 4, 3.0f32.to_bits());
            let next = live(&mut decoder, &scene);
            assert_eq!(next.round_marker, first.round_marker + 1);
            assert_eq!(next.operators["char_example"].physical, 3.0);
        }
    }

    #[test]
    fn a_missing_table_preserves_the_round_through_settlement_and_correction() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let mut history = crate::record::RoundHistory::default();
        let first = live(&mut decoder, &scene);
        let marker = first.round_marker;
        history.observe(first).unwrap();
        scene.u64(0x16_000 + ROWS, 0);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::Waiting)
        ));
        scene.put(FINISHED, &[1]);
        let end = history.observe(live(&mut decoder, &scene)).unwrap();
        assert!(end.frame.ended && end.counters_carried_forward);
        assert_eq!(end.frame.round_marker, marker);
        assert_eq!(end.frame.operators["char_example"].physical, 15.5);
        scene.u64(0x16_000 + ROWS, 0x17_000);
        scene.u32(VALUES + 4, 28.0f32.to_bits());
        let corrected = history.observe(live(&mut decoder, &scene)).unwrap();
        assert!(!corrected.counters_carried_forward);
        assert_eq!(corrected.frame.round_marker, marker);
        assert_eq!(corrected.frame.operators["char_example"].physical, 28.0);
    }

    #[test]
    fn rejects_elimination_missing_participation_and_ambiguous_side() {
        for (at, value, expected) in [
            (OBSERVER + 0x20, 2, Phase::Spectating),
            (OBSERVER + 0x24, 2, Phase::Uncertain),
            (AREA - 4, 2, Phase::Uncertain),
            (0x7f_000 + ARRAY_DATA + 8, 2, Phase::Uncertain),
            (CTRL + PLAYER_SIDE, 2, Phase::Uncertain),
            (CTRL + PLAYER_SIDE, 0, Phase::Uncertain),
        ] {
            let mut scene = Scene::new();
            scene.u32(at, value);
            scene.u32(VALUES + 4, f32::NAN.to_bits());
            assert!(matches!(
                Decoder::default().sample(&scene, IMAGE),
                Ok(Snapshot::State(phase)) if phase == expected
            ));
        }
    }

    #[test]
    fn joint_defense_requires_exclusive_ownership_of_the_logged_side() {
        let mut scene = Scene::new();
        scene.combat(5, 30, 2);
        scene.list(AREAS, 0x7c_000, 2);
        scene.u32(AREA + 4, 1);
        scene.u32(AREA + 8, 30);
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        assert!(matches!(
            Decoder::default().sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Uncertain))
        ));
        scene.u32(AREA + 8, 29);
        scene.u32(VALUES + 4, 10.0f32.to_bits());
        assert_eq!(
            live(&mut Decoder::default(), &scene).operators["char_example"].physical,
            10.0
        );
    }

    #[test]
    fn ends_only_the_known_local_battle_and_preserves_settlement_corrections() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let mut history = crate::record::RoundHistory::default();
        let first = live(&mut decoder, &scene);
        let marker = first.round_marker;
        history.observe(first).unwrap();
        scene.put(FINISHED, &[1]);
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        let end = live(&mut decoder, &scene);
        assert!(end.ended && end.board.is_none());
        let saved = history.observe(end).unwrap();
        assert!(saved.counters_carried_forward);
        assert_eq!(saved.frame.operators["char_example"].physical, 15.5);
        scene.phase(4, 4);
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        scene.u32(VALUES + 4, 22.0f32.to_bits());
        let corrected = history.observe(live(&mut decoder, &scene)).unwrap();
        assert_eq!(corrected.frame.round_marker, marker);
        assert_eq!(corrected.frame.operators["char_example"].physical, 22.0);
        assert!(!corrected.counters_carried_forward);
        scene.u32(CTRL + PLAYER_SIDE, 0);
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        assert!(history.observe(live(&mut decoder, &scene)).is_none());
        scene.u32(CTRL + PLAYER_SIDE, 1);
        scene.u32(CENTER + 0x3c, 12);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Settling))
        ));
    }

    #[test]
    fn invalid_garrison_objects_indices_and_states_are_not_preparation() {
        for (at, value) in [
            (CTRL + PLAYER_SIDE, 5),
            (CTRL + PLAYER_SIDE, u32::MAX),
            (MACHINE + 0x5c, 42),
            (ACTIVE + 0x18, 5),
            (ACTIVE + 0x10, 2),
            (ACTIVE + 0x14, 5),
            (OBSERVER + 0x18, 2),
            (CENTER + 0x38, 0),
            (OBSERVER + 0x1c, 0),
            (AREA, 34),
            (0x71_020, 97),
            (0x7e_020, 17),
            (AREAS + LIST_HEAD + 8, 17),
        ] {
            let mut scene = Scene::new();
            scene.u32(at, value);
            assert!(
                matches!(Decoder::default().sample(&scene, IMAGE), Err(e) if e.kind()==ErrorKind::InvalidData),
                "{at:x}"
            );
        }
        let mut scene = Scene::new();
        scene.u64(OBSERVER, 0x65_000);
        assert!(
            matches!(Decoder::default().sample(&scene, IMAGE), Err(e) if e.kind()==ErrorKind::InvalidData)
        );
    }

    #[test]
    fn places_only_this_players_deployed_operators_and_only_during_battles() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let first = live(&mut decoder, &scene);
        assert_eq!(first.local_seat, Some(SEAT));
        assert!(first.instances.is_empty());
        assert_eq!(
            first.board,
            Some(Board {
                level: "Activities/ACT3AUTOCHESS/level_act3autochess_m01".into(),
                width: 3,
                height: 2,
                units: vec![UnitTile {
                    key: "char_example".into(),
                    col: 1,
                    row: 1,
                    height: 1,
                    card_uid: Some(40),
                    player_index: Some(SEAT),
                }],
                camera: None,
            })
        );
        // A unit past the live count has left the field, though it still names its tile.
        scene.u32(CHARS + UNIT_COUNT, 1);
        assert_eq!(live(&mut decoder, &scene).board.unwrap().units, []);
        scene.u32(CHARS + UNIT_COUNT, 3);
        scene.u32(LOCAL + 0x548, 41);
        assert!(live(&mut decoder, &scene).board.unwrap().units.is_empty());
        scene.u32(LOCAL + 0x548, 40);
        scene.u32(CARD + 0x30, 2);
        assert!(live(&mut decoder, &scene).board.unwrap().units.is_empty());
        scene.u64(CENTER + 0x128, 0);
        let sample = live(&mut decoder, &scene);
        assert!(sample.board.is_none());
        assert_eq!(sample.operators.len(), 1);
    }

    fn stats_target(decoder: &mut Decoder, scene: &impl Memory) -> Arc<CameraTarget> {
        assert!(matches!(
            decoder.sample_stats(scene, IMAGE),
            Ok(Snapshot::Live(_))
        ));
        decoder.camera_target().expect("nonempty local placement")
    }

    #[test]
    fn camera_follows_movement_between_statistics_ticks_without_replacing_the_target() {
        let mut scene = Scene::new();
        scene.camera(VIEW);
        let mut decoder = Decoder::default();
        let Snapshot::Live(frame) = decoder.sample_stats(&scene, IMAGE).unwrap() else {
            panic!("expected statistics frame");
        };
        let board = frame.board.unwrap();
        assert!(board.camera.is_none());
        let target = decoder.camera_target().unwrap();
        assert_eq!(target.round_marker(), frame.round_marker);
        assert_eq!(
            target.board_key(),
            board_key(&board.level, 3, 2, [("char_example", 1, 1, 1)].into_iter())
        );
        assert_eq!(
            target.read(&scene, IMAGE).unwrap().unwrap().position[0],
            -22.4
        );
        // The FOV and position can change while statistics are blocked or at a lower rate.
        scene.clock(90, 4 * SECOND);
        scene.u32(VIEW + CAMERA_POSE, 12.5f32.to_bits());
        scene.u32(VIEW + CAMERA_POSE + 28, 55.0f32.to_bits());
        let pose = target.read(&scene, IMAGE).unwrap().unwrap();
        assert_eq!((pose.position[0], pose.vertical_fov), (12.5, 55.0));
        assert!(Arc::ptr_eq(&stats_target(&mut decoder, &scene), &target));

        // Same engagement, but a genuinely different placement gets its own key.
        scene.u64(LOCAL + ROOT_TILE, 0x66_100);
        scene.u64(0x66_100, 0x67_000);
        scene.u64(0x66_100 + TILE_DATA, 0x57_100);
        scene.u64(0x57_100, 0x58_000);
        scene.u32(0x57_100 + HEIGHT_TYPE, 0);
        // The camera reader leaves the formation to statistics, which replace the target.
        let moved = stats_target(&mut decoder, &scene);
        assert!(target.read(&scene, IMAGE).is_err());
        assert_ne!(moved.board_key(), target.board_key());
        assert_eq!(moved.round_marker(), target.round_marker());
        scene.clock(89, 4 * SECOND);
        assert!(moved.read(&scene, IMAGE).is_err());
    }

    #[test]
    fn unchanged_formation_rejects_rewinds_since_either_readers_latest_tick() {
        let mut scene = Scene::new();
        scene.camera(VIEW);
        let mut decoder = Decoder::default();
        let target = stats_target(&mut decoder, &scene);
        scene.clock(90, 4 * SECOND);
        assert!(Arc::ptr_eq(&stats_target(&mut decoder, &scene), &target));
        for (frame, time) in [(89, 4 * SECOND), (90, 4 * SECOND - 1)] {
            scene.clock(frame, time);
            assert!(target.read(&scene, IMAGE).is_err());
        }

        // Even with statistics blocked, a successful probe advances the floor.
        scene.clock(100, 5 * SECOND);
        assert!(target.read(&scene, IMAGE).unwrap().is_some());
        // An already in-flight statistics tick must not lower it.
        scene.clock(95, 4 * SECOND);
        assert!(Arc::ptr_eq(&stats_target(&mut decoder, &scene), &target));
        for (frame, time) in [(99, 5 * SECOND), (100, 5 * SECOND - 1)] {
            scene.clock(frame, time);
            assert!(target.read(&scene, IMAGE).is_err());
        }
        scene.clock(101, 5 * SECOND);
        assert!(target.read(&scene, IMAGE).unwrap().is_some());
    }

    // Interleave a statistics sample after the camera has passed its first clock check.
    struct DuringPose<'a, F> {
        scene: &'a Scene,
        action: Cell<Option<F>>,
    }

    impl<F: FnOnce()> Memory for DuringPose<'_, F> {
        fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.scene.read(address, bytes)?;
            if covers(address, bytes, VIEW + CAMERA_POSE)
                && let Some(action) = self.action.take()
            {
                action();
            }
            Ok(())
        }
    }

    fn assert_camera_floor_survives(interrupt: impl Fn(&mut Decoder, &mut Scene)) {
        let mut ahead = Scene::new();
        ahead.camera(VIEW);
        ahead.clock(200, 9 * SECOND);

        // Independent recoveries: neither a later clock nor a new group can be inferred
        // from the other case's statistics.
        for (frame, time) in [(99, 5 * SECOND), (100, 4 * SECOND)] {
            let mut scene = Scene::new();
            scene.camera(VIEW);
            scene.clock(90, 3 * SECOND);
            let mut decoder = Decoder::default();
            let original = stats_target(&mut decoder, &scene);
            scene.clock(100, 5 * SECOND);
            assert!(original.read(&scene, IMAGE).unwrap().is_some());
            scene.clock(95, 4 * SECOND);
            assert!(original.read(&scene, IMAGE).is_err());

            // An in-flight read of 200/9 must neither publish nor raise the recovered floor.
            let pending = DuringPose {
                scene: &ahead,
                action: Cell::new(Some(|| {
                    interrupt(&mut decoder, &mut scene);
                    assert!(decoder.camera_target().is_none());
                    scene.clock(frame, time);
                    stats_target(&mut decoder, &scene);
                })),
            };
            assert!(original.read(&pending, IMAGE).is_err());
            let recovered = decoder.camera_target().unwrap();
            assert!(!Arc::ptr_eq(&original, &recovered));
            assert_eq!(original.round_marker(), recovered.round_marker());
            assert_eq!(original.board_key(), recovered.board_key());
            assert!(recovered.read(&scene, IMAGE).is_err());

            scene.clock(101, 5 * SECOND);
            assert!(original.read(&scene, IMAGE).is_err());
            assert!(recovered.read(&scene, IMAGE).unwrap().is_some());

            scene.u32(CENTER + 0x3c, 12);
            scene.clock(10, SECOND);
            let next = stats_target(&mut decoder, &scene);
            assert_ne!(next.round_marker(), recovered.round_marker());
            assert!(next.read(&scene, IMAGE).unwrap().is_some());
            assert!(recovered.read(&scene, IMAGE).is_err());
        }
    }

    #[test]
    fn camera_floor_survives_invalid_statistics() {
        assert_camera_floor_survives(|decoder, scene| {
            scene.u32(VALUES + 4, f32::NAN.to_bits());
            assert!(
                matches!(decoder.sample_stats(scene, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData)
            );
            scene.u32(VALUES + 4, 15.5f32.to_bits());
        });
    }

    #[test]
    fn a_camera_target_rejects_a_changed_battle_or_view_and_statistics_revoke_the_rest() {
        let mut scene = Scene::new();
        scene.camera(VIEW);
        let target = stats_target(&mut Decoder::default(), &scene);
        for (at, original, changed) in [
            (OBSERVER + 0x1c, SEAT, 2), // spectating
            (OBSERVER + 0x24, SEAT, 2), // cached view belongs to another seat
            (MACHINE + 0x5c, 4, 9),     // paused
            (MACHINE + 0x5c, 4, 7),     // settling
            (ACTIVE + 0x18, 3, 4),      // end of this battle
            (CTRL + PLAYER_SIDE, 1, 2),
        ] {
            scene.u32(at, changed);
            assert!(target.read(&scene, IMAGE).is_err(), "{at:x}");
            scene.u32(at, original);
        }
        scene.u64(CTRL + NATIVE, 0);
        assert!(target.read(&scene, IMAGE).is_err());
        scene.u64(CTRL + NATIVE, 0x20_000);
        for (frame, time) in [(59, 3 * SECOND), (61, SECOND)] {
            scene.clock(frame, time);
            assert!(target.read(&scene, IMAGE).is_err());
        }
        scene.clock(60, 2 * SECOND + SECOND / 2);
        assert!(target.read(&scene, IMAGE).unwrap().is_some());

        // Ownership, the map and the formation are verified by the next statistics poll,
        // which revokes or replaces the target it verified before.
        let revoked = |scene: &mut Scene, change: &dyn Fn(&mut Scene)| {
            let mut decoder = Decoder::default();
            let target = stats_target(&mut decoder, scene);
            let original = scene.bytes.clone();
            change(scene);
            let _ = decoder.sample_stats(scene, IMAGE);
            let current = decoder.camera_target();
            scene.bytes = original;
            current.is_none_or(|current| !Arc::ptr_eq(&current, &target))
                && target.read(scene, IMAGE).is_err()
        };
        for (at, changed) in [
            (CENTER + 0x38, 2),
            (CENTER + 0x3c, 12),
            (AREA - 4, 2),           // local seat no longer owns this side
            (CARD + 0x30, 2),        // deployed operator belongs to someone else
            (LOCAL + 0x548, 41),     // stale card association
            (CHARS + UNIT_COUNT, 1), // gone from the live slots
            (0x57_400 + HEIGHT_TYPE, 0),
        ] {
            assert!(revoked(&mut scene, &|s| s.u32(at, changed)), "{at:x}");
        }
        for at in [
            CTRL + MAP_DATA,
            CTRL + LEVEL_ID,
            MAPD + MAP_GRID,
            MAPD + MAP_TILES,
            GRID + ARRAY_LENGTH,
            TILES + ARRAY_LENGTH,
            TILES + ARRAY_DATA + 8 * 4,
            LOG + OWNER,
            LOCAL + ROOT_TILE,
        ] {
            assert!(revoked(&mut scene, &|s| s.u64(at, 0)), "{at:x}");
        }
        assert!(revoked(&mut scene, &|s| s.put(FINISHED, &[1])));
    }

    /// Replaces one field starting with the second pose read or the following guard reads.
    struct AfterPose<'a> {
        scene: &'a Scene,
        at: u64,
        value: u32,
        seen: Cell<bool>,
    }

    impl Memory for AfterPose<'_> {
        fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.scene.read(address, bytes)?;
            if self.seen.get() {
                patch(address, bytes, self.at, &self.value.to_le_bytes());
            }
            if covers(address, bytes, VIEW + CAMERA_POSE) {
                self.seen.set(true);
            }
            Ok(())
        }
    }

    #[test]
    fn camera_rechecks_even_after_a_pose_failure_and_accepts_only_forward_clock_races() {
        let mut scene = Scene::new();
        scene.camera(VIEW);
        let mut decoder = Decoder::default();
        let target = stats_target(&mut decoder, &scene);
        scene.clock(100, 5 * SECOND);
        for (at, value, valid) in [
            (CLOCK_AT, 99, false), // newer than the statistics anchor, but a rewind during the read
            (OBSERVER + 0x18, 2, false),
            (MACHINE + 0x5c, 9, false),
            (CTRL + PLAYER_SIDE, 2, false),
            (CLOCK_AT, 101, true),
        ] {
            let race = AfterPose {
                scene: &scene,
                at,
                value,
                seen: Cell::new(false),
            };
            let result = target.read(&race, IMAGE);
            if valid {
                assert_eq!(result.unwrap().unwrap().vertical_fov, 40.0);
            } else {
                assert!(result.is_err(), "{at:x}");
            }
        }
        assert!(target.read(&scene, IMAGE).is_err()); // final check already saw frame 101
        scene.clock(101, 5 * SECOND);
        scene.u32(OBSERVER + 0x18, 2);
        let restored = AfterPose {
            scene: &scene,
            at: OBSERVER + 0x18,
            value: SEAT,
            seen: Cell::new(false),
        };
        assert!(target.read(&restored, IMAGE).is_err());
        scene.u32(OBSERVER + 0x18, SEAT);
        scene.u32(VIEW + CAMERA_POSE + 28, f32::NAN.to_bits());
        let race = AfterPose {
            scene: &scene,
            at: OBSERVER + 0x18,
            value: 2,
            seen: Cell::new(false),
        };
        // A statistics tick must not touch the camera at all, even if a read could switch view.
        assert!(Arc::ptr_eq(&stats_target(&mut decoder, &race), &target));
        assert!(!race.seen.get());
        assert!(target.read(&race, IMAGE).is_err());
    }

    #[test]
    fn failed_statistics_and_empty_or_ended_boards_revoke_a_previously_live_target() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        stats_target(&mut decoder, &scene);
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        assert!(decoder.sample_stats(&scene, IMAGE).is_err());
        assert!(decoder.camera_target().is_none());
        scene.u32(VALUES + 4, 16.0f32.to_bits());
        stats_target(&mut decoder, &scene);
        scene.u32(CHARS + UNIT_COUNT, 1);
        assert!(matches!(
            decoder.sample_stats(&scene, IMAGE),
            Ok(Snapshot::Live(frame)) if frame.board.as_ref().is_some_and(|b| b.units.is_empty())
        ));
        assert!(decoder.camera_target().is_none());
        scene.u32(CHARS + UNIT_COUNT, 3);
        stats_target(&mut decoder, &scene);
        scene.u64(0x16_000 + ROWS, 0);
        assert!(matches!(
            decoder.sample_stats(&scene, IMAGE),
            Ok(Snapshot::Waiting)
        ));
        assert!(decoder.camera_target().is_none());
        scene.u64(0x16_000 + ROWS, 0x17_000);
        stats_target(&mut decoder, &scene);
        scene.put(FINISHED, &[1]);
        assert!(
            matches!(decoder.sample_stats(&scene, IMAGE), Ok(Snapshot::Live(frame)) if frame.ended)
        );
        assert!(decoder.camera_target().is_none());
    }

    #[test]
    fn camera_races_and_invalid_poses_preserve_verified_tiles_and_counters() {
        struct MovingCamera<'a>(&'a Scene, Cell<bool>);
        impl Memory for MovingCamera<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.0.read(address, bytes)?;
                if covers(address, bytes, VIEW + CAMERA_POSE) && self.1.replace(true) {
                    *byte_at(address, bytes, VIEW + CAMERA_POSE).unwrap() ^= 1;
                }
                Ok(())
            }
        }
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let without = live(&mut decoder, &scene);
        // Standalone inline snapshots and the dedicated camera reader are separate sessions.
        let target = stats_target(&mut Decoder::default(), &scene);
        assert_eq!(target.read(&scene, IMAGE).unwrap(), None);
        scene.camera(VIEW);
        let mut still = live(&mut decoder, &scene);
        let pose = still.board.as_mut().unwrap().camera.take().unwrap();
        assert_eq!(pose.position, [-22.4, -19.51, -9.26]);
        assert_eq!(pose.vertical_fov, 40.0);
        assert_eq!(still, without);
        let moving = MovingCamera(&scene, Cell::new(false));
        assert_eq!(target.read(&moving, IMAGE).unwrap(), None);
        moving.1.set(false);
        assert_eq!(live(&mut decoder, &moving), without);
        for at in [VIEW, 0xc5_000, 0xc5_000 + NATIVE] {
            let race = AfterPose {
                scene: &scene,
                at,
                value: 0,
                seen: Cell::new(false),
            };
            assert_eq!(target.read(&race, IMAGE).unwrap(), None);
        }
        for (slot, invalid) in [(0, f32::NAN), (6, 0.0), (7, 180.0)] {
            let mut bad = Scene::new();
            bad.camera(VIEW);
            bad.u32(VIEW + CAMERA_POSE + slot * 4, invalid.to_bits());
            assert_eq!(target.read(&bad, IMAGE).unwrap(), None);
            assert_eq!(live(&mut decoder, &bad), without);
        }
    }

    /// From the second read of the live slots on, the local unit's slot names another object:
    /// the unit moved after the slots were first read.
    struct Moving<'a, M> {
        scene: &'a M,
        reads: Cell<u32>,
    }

    impl<M: Memory> Memory for Moving<'_, M> {
        fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.scene.read(address, bytes)?;
            if covers(address, bytes, ITEMS + ARRAY_DATA) {
                self.reads.set(self.reads.get() + 1);
                if self.reads.get() >= 2 {
                    *byte_at(address, bytes, ITEMS + ARRAY_DATA + 8).unwrap() ^= 8;
                }
            }
            Ok(())
        }
    }

    #[test]
    fn a_board_moving_mid_read_skips_the_poll_and_a_tile_is_never_guessed() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        live(&mut decoder, &scene);
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        let moving = Moving {
            scene: &scene,
            reads: Cell::new(0),
        };
        assert!(matches!(
            decoder.sample(&moving, IMAGE),
            Ok(Snapshot::Skipped)
        ));
        assert!(!live(&mut decoder, &scene).estimated);
        let target = stats_target(&mut decoder, &scene);
        // Two cells naming the operator's tile leave its place unknown: the next poll
        // leaves the unit out and revokes the target.
        scene.put(GRID + ARRAY_DATA, &4u16.to_le_bytes());
        let Snapshot::Live(frame) = decoder.sample_stats(&scene, IMAGE).unwrap() else {
            panic!("expected live statistics");
        };
        assert_eq!(frame.board.unwrap().units, []);
        assert!(target.read(&scene, IMAGE).is_err());
    }

    #[test]
    fn switching_view_during_placement_keeps_only_the_already_validated_counters() {
        /// The view switches once the counters' recheck has read the clock, the second clock
        /// read of a poll: placement follows.
        struct Switch {
            scene: Scene,
            clock_reads: Cell<u32>,
        }
        impl Memory for Switch {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if covers(address, bytes, CLOCK_AT) {
                    self.clock_reads.set(self.clock_reads.get() + 1);
                }
                if self.clock_reads.get() >= 2 {
                    patch(address, bytes, OBSERVER + 0x1c, &[2]);
                }
                Ok(())
            }
        }
        enum Placement {
            Stable,
            Moved,
            Unnamed,
        }
        for (confirmed, placement) in [
            (true, Placement::Stable),
            (false, Placement::Stable),
            (false, Placement::Moved),
            (false, Placement::Unnamed),
        ] {
            let mut switch = Switch {
                scene: Scene::new(),
                clock_reads: Cell::new(0),
            };
            let mut decoder = Decoder::default();
            switch.scene.clock(240, 10 * SECOND);
            if confirmed {
                switch.scene.u32(0x17_000 + LIST_HEAD + 8, 0);
                live(&mut decoder, &switch.scene);
                switch.scene.u32(0x17_000 + LIST_HEAD + 8, 2);
            }
            switch.scene.u32(VALUES + 4, 100f32.to_bits());
            // The race follows the order of first reads, which a fetched plan would reorder.
            decoder.plan = FetchPlan::default();
            let first = match placement {
                Placement::Stable => decoder.sample_stats(&switch, IMAGE),
                Placement::Moved => decoder.sample_stats(
                    &Moving {
                        scene: &switch,
                        reads: Cell::new(0),
                    },
                    IMAGE,
                ),
                Placement::Unnamed => {
                    switch.scene.u64(CTRL + LEVEL_ID, 0);
                    let first = decoder.sample_stats(&switch, IMAGE);
                    switch.scene.u64(CTRL + LEVEL_ID, 0x68_000);
                    first
                }
            };
            assert!(decoder.camera_target().is_none());
            switch.scene.clock(264, 11 * SECOND);
            switch.scene.u32(VALUES + 4, 300f32.to_bits());
            let resumed = decoder.sample_stats(&switch.scene, IMAGE);
            assert!(decoder.camera_target().is_some());
            let messages = crate::worker::classify(first)
                .unwrap()
                .chain(crate::worker::classify(resumed).unwrap());
            let mut events = Vec::new();
            let mut rows = Vec::new();
            let _ = crate::Stream::new(1)
                .dispatch(
                    messages.map(Ok),
                    |e| {
                        events.push((e.sequence, e.phase));
                        Ok(())
                    },
                    |item| {
                        let crate::Publication::Snapshot(_, sequence, observation) = item else {
                            unreachable!()
                        };
                        let frame = &observation.frame;
                        rows.push((
                            sequence,
                            frame.operators["char_example"].physical,
                            frame.estimated,
                            frame.board.is_some(),
                        ));
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(
                events,
                [
                    (1, Phase::Capturing),
                    (2, Phase::Uncertain),
                    (3, Phase::Capturing)
                ]
            );
            assert_eq!(rows, [(1, 100., !confirmed, false), (3, 300., true, true)]);
        }
    }

    #[test]
    fn fetched_fields_serve_only_first_reads_and_rechecks_see_later_changes() {
        /// Reads after the first `after` see a spectated seat.
        struct Later<'a> {
            scene: &'a Scene,
            after: u64,
            reads: Cell<u64>,
        }
        impl Memory for Later<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                self.reads.set(self.reads.get() + 1);
                if self.reads.get() > self.after {
                    patch(address, bytes, OBSERVER + 0x1c, &[2]);
                }
                Ok(())
            }
        }
        let scene = Scene::new();
        let mut decoder = Decoder::default();
        live(&mut decoder, &scene);
        let fetched = decoder.plan.view.len() as u64;
        assert!(fetched > 0);
        // The change follows the view fetch, so only the recheck sees the new seat.
        let later = Later {
            scene: &scene,
            after: fetched,
            reads: Cell::new(0),
        };
        assert!(matches!(
            decoder.sample(&later, IMAGE),
            Err(error) if error.kind() == ErrorKind::InvalidData
        ));
        // A fetch that sees the change is a consistent observation of it.
        let early = Later {
            scene: &scene,
            after: 0,
            reads: Cell::new(0),
        };
        assert!(matches!(
            decoder.sample(&early, IMAGE),
            Ok(Snapshot::State(Phase::Spectating))
        ));
        assert!(live(&mut decoder, &scene).estimated);
    }

    #[test]
    fn a_verified_class_does_not_vouch_for_another_type() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        live(&mut decoder, &scene);
        // The statistics object now claims the String class verified for the operator keys.
        scene.u64(0x16_000, 0x26_000);
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Err(error) if error.kind() == ErrorKind::InvalidData
        ));
    }

    #[test]
    fn rejects_duplicates_wrong_owner_and_bad_damage() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        scene.u64(ENTRIES + 16, 0x1a_000);
        assert!(
            matches!(decoder.sample(&scene, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData && error.to_string().contains("duplicate"))
        );
        scene.u64(ENTRIES + 16, 0x1b_000);
        scene.u64(LOG + OWNER, 0x29_000);
        assert!(
            matches!(decoder.sample(&scene, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData && error.to_string().contains("owner"))
        );
        scene.u64(LOG + OWNER, CTRL);
        for slot in [1, 4] {
            scene.u32(VALUES + 4 * slot, f32::NAN.to_bits());
            assert!(
                matches!(decoder.sample(&scene, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData && error.to_string().contains("counter"))
            );
            scene.u32(VALUES + 4 * slot, 0);
        }
    }

    #[test]
    fn rejects_object_changes_during_counter_read() {
        struct Racing<'a> {
            scene: &'a Scene,
            change: u64,
            after_damage: Cell<bool>,
        }
        impl Memory for Racing<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if covers(address, bytes, VALUES) {
                    self.after_damage.set(true);
                }
                if self.after_damage.get() {
                    if self.change == OBSERVER + 0x18 {
                        patch(address, bytes, OBSERVER + 0x1c, &[2]);
                    } else if let Some(byte) = byte_at(address, bytes, self.change) {
                        *byte ^= 1;
                    }
                }
                Ok(())
            }
        }
        let scene = Scene::new();
        let mut decoder = Decoder::default();
        let initial = live(&mut decoder, &scene).round_marker;
        for change in [
            CTRL + LOGGER,
            LOG + STATS,
            0x16_000 + ROWS,
            CTRL + GAME_MODE,
            CTRL + PLAYER_SIDE,
            CENTER + 0x3c,
            MACHINE + 0x60,
            ACTIVE + 0x18,
            OBSERVER + 0x18,
            AREA - 4,
        ] {
            let racing = Racing {
                scene: &scene,
                change,
                after_damage: Cell::new(false),
            };
            // The race follows the order of first reads, which a fetched plan would reorder.
            decoder.plan = FetchPlan::default();
            assert!(
                matches!(decoder.sample(&racing, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData)
            );
            assert!(live(&mut decoder, &scene).estimated);
            assert_eq!(live(&mut decoder, &scene).round_marker, initial);
        }

        // The battle ending during the read is not a failed read: the poll is skipped, and
        // the next one reads the end of the same group without marking it estimated.
        for flag in [ACTIVE + 0x10, FINISHED] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            scene.u32(0x17_000 + LIST_HEAD + 8, 0);
            live(&mut decoder, &scene);
            scene.u32(0x17_000 + LIST_HEAD + 8, 2);
            let round = live(&mut decoder, &scene).round_marker;
            let racing = Racing {
                scene: &scene,
                change: flag,
                after_damage: Cell::new(false),
            };
            decoder.plan = FetchPlan::default();
            assert!(matches!(
                decoder.sample(&racing, IMAGE),
                Ok(Snapshot::Skipped)
            ));
            scene.put(flag, &[1]);
            let end = live(&mut decoder, &scene);
            assert!(end.ended && !end.estimated);
            assert_eq!(end.round_marker, round);
        }
    }

    #[test]
    fn a_tick_after_reading_damage_never_publishes_an_old_value_as_a_new_settlement()
    -> io::Result<()> {
        use std::{
            cell::RefCell,
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };

        struct Finishing {
            scene: RefCell<Scene>,
            physical: u64,
        }
        impl Memory for Finishing {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                let mut scene = self.scene.borrow_mut();
                scene.read(address, bytes)?;
                if covers(address, bytes, self.physical) {
                    scene.u32(0x1d_000 + LIST_HEAD + 12, 1);
                    scene.clock(61, 3 * SECOND);
                    scene.u32(self.physical, 99f32.to_bits());
                    scene.put(FINISHED, &[1]);
                }
                Ok(())
            }
        }

        for array in [0x10_000, 0x1e_000] {
            for clear in [false, true] {
                let mut scene = Scene::new();
                let mut values = [0; 24];
                scene.read(VALUES, &mut values)?;
                scene.list(0x1d_000, array, 6);
                scene.put(array + ARRAY_DATA, &values);
                let mut decoder = Decoder::default();
                scene.u32(0x17_000 + LIST_HEAD + 8, 0);
                let empty = decoder.sample_stats(&scene, IMAGE);
                scene.u32(0x17_000 + LIST_HEAD + 8, 2);
                let initial = decoder.sample_stats(&scene, IMAGE);
                let race = Finishing {
                    scene: RefCell::new(scene),
                    physical: array + ARRAY_DATA + 4,
                };
                let changed = decoder.sample_stats(&race, IMAGE);
                let mut scene = race.scene.into_inner();
                if clear {
                    scene.u32(0x17_000 + LIST_HEAD + 8, 0);
                }
                let end = decoder.sample_stats(&scene, IMAGE);
                let dir = std::env::temp_dir().join(format!(
                    "adc-tick-{}-{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let mut recorder = crate::Recorder::new(dir.clone())?;
                let mut stream = crate::Stream::new(1);
                let mut wire = Vec::new();
                recorder.apply(crate::Publication::Recording(true), None)?;
                for sample in [empty, initial, changed, end] {
                    let _ = stream.dispatch(
                        crate::worker::classify(sample)?.map(Ok),
                        |_| Ok(()),
                        |item| recorder.apply(item, Some(&mut wire)),
                    )?;
                }
                drop(recorder);
                let archived = fs::read(fs::read_dir(&dir)?.next().unwrap()?.path())?;
                fs::remove_dir_all(dir)?;
                assert_eq!(wire, archived);
                let rows = serde_json::Deserializer::from_slice(&wire)
                    .into_iter::<serde_json::Value>()
                    .collect::<Result<Vec<_>, _>>()?;
                assert_eq!(rows.len(), 2, "{rows:?}");
                assert_eq!(rows[0]["frame"], 60);
                assert_eq!(rows[0]["operators"]["char_example"]["physical"], 15.5);
                assert_eq!(rows[1]["frame"], 61);
                assert_eq!(rows[1]["ended"], true);
                assert_eq!(rows[1]["estimated"], false);
                assert_eq!(rows[1]["counters_carried_forward"], clear);
                assert_eq!(
                    rows[1]["operators"]["char_example"]["physical"],
                    if clear { 15.5 } else { 99. }
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_concurrent_update_during_a_read_skips_it_without_interrupting_the_round() {
        /// After the read of `trigger`, every read of `at` sees `value` at byte `index`.
        struct Concurrent<'a> {
            scene: &'a Scene,
            trigger: u64,
            at: u64,
            index: usize,
            value: u8,
            seen: Cell<bool>,
        }
        impl Memory for Concurrent<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if self.seen.get() {
                    patch(address, bytes, self.at + self.index as u64, &[self.value]);
                }
                if covers(address, bytes, self.trigger) {
                    self.seen.set(true);
                }
                Ok(())
            }
        }
        fn update(scene: &Scene, trigger: u64, at: u64, index: usize, value: u8) -> Concurrent<'_> {
            Concurrent {
                scene,
                trigger,
                at,
                index,
                value,
                seen: Cell::new(false),
            }
        }

        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        let initial = live(&mut decoder, &scene).round_marker;
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        let target = stats_target(&mut decoder, &scene);
        for (trigger, at, index) in [
            // The battle clock moves from frame 60 to 61 once this poll has read it.
            (CLOCK_AT, CLOCK_AT, 0),
            // The version of the damage list, the counter rows and the garrison singletons.
            (VALUES, 0x1d_000 + LIST_HEAD, 12),
            (VALUES, 0x17_000 + LIST_HEAD, 12),
            (0x72_000 + ARRAY_DATA, 0x71_000 + 0x18, 20),
        ] {
            let skipped = decoder.sample_stats(&update(&scene, trigger, at, index, 61), IMAGE);
            assert!(matches!(skipped, Ok(Snapshot::Skipped)));
            assert_eq!(crate::worker::classify(skipped).unwrap().count(), 0);
            assert!(Arc::ptr_eq(&decoder.camera_target().unwrap(), &target));
            let Snapshot::Live(frame) = decoder.sample_stats(&scene, IMAGE).unwrap() else {
                panic!("expected live statistics");
            };
            assert!(!frame.estimated);
            assert_eq!(frame.round_marker, initial);
        }
        // A tick after reading the values cannot relabel them with the next frame.
        assert!(matches!(
            decoder.sample_stats(&update(&scene, VALUES, CLOCK_AT, 0, 61), IMAGE),
            Ok(Snapshot::Skipped)
        ));
        // A rewind is still a discontinuity.
        assert!(matches!(
            decoder.sample_stats(&update(&scene, CLOCK_AT, CLOCK_AT, 0, 59), IMAGE),
            Err(error) if error.kind() == ErrorKind::InvalidData
        ));
        assert!(decoder.camera_target().is_none());
        assert!(live(&mut decoder, &scene).estimated);

        // A status-only poll is not a failed read either.
        scene.phase(2, 0);
        assert!(matches!(
            decoder.sample(&update(&scene, CLOCK_AT, CLOCK_AT, 0, 61), IMAGE),
            Ok(Snapshot::Skipped)
        ));
        assert!(matches!(
            decoder.sample(&scene, IMAGE),
            Ok(Snapshot::State(Phase::Preparing))
        ));
    }

    #[test]
    fn a_row_failing_after_an_earlier_counter_list_changed_is_a_torn_read() {
        /// Once the first operator's counters are read, the next row's key is no longer a
        /// string; with `rebuilt`, the first operator's damage list also changes version.
        struct Rebuilding<'a> {
            scene: &'a Scene,
            rebuilt: bool,
            seen: Cell<bool>,
        }
        impl Memory for Rebuilding<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if covers(address, bytes, VALUES) {
                    self.seen.set(true);
                }
                if self.seen.get() {
                    patch(address, bytes, 0x1b_000, &[0; 8]);
                    if self.rebuilt {
                        patch(address, bytes, 0x1d_000 + LIST_HEAD + 12, &[61]);
                    }
                }
                Ok(())
            }
        }

        let scene = Scene::new();
        for (rebuilt, torn) in [(true, true), (false, false)] {
            let mut decoder = Decoder::default();
            let result = decoder.sample_stats(
                &Rebuilding {
                    scene: &scene,
                    rebuilt,
                    seen: Cell::new(false),
                },
                IMAGE,
            );
            if torn {
                assert!(matches!(result, Ok(Snapshot::Skipped)));
            } else {
                // Unchanged counters leave the key malformed.
                assert!(matches!(result, Err(error) if error.kind() == ErrorKind::InvalidData));
            }
        }
    }

    #[test]
    fn a_deployed_token_is_left_off_the_board_without_hiding_operators() {
        const TOKEN: u64 = 0x63_000;
        const TOKEN_CARD: u64 = 0x86_000;
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let expected = live(&mut decoder, &scene).board.unwrap().units;
        assert_eq!(expected.len(), 1);
        // A token derives from `Character`, and this seat's card deployed it.
        scene.class(0x6b_000, "Token", "Torappu.Battle");
        scene.u64(0x6b_000 + CLASS_PARENT, 0x65_000);
        scene.u64(TOKEN, 0x6b_000);
        scene.u32(TOKEN + UNIT_SIDE, 1);
        scene.u64(TOKEN + UNIT_ID, 0x1b_000);
        scene.u64(TOKEN + ROOT_TILE, 0x66_000);
        scene.u32(TOKEN + 0x548, 42);
        scene.u64(TOKEN_CARD, CARD + 0x20_000);
        scene.u32(TOKEN_CARD + 0x30, SEAT);
        scene.u32(TOKEN_CARD + 0x40, 1);
        scene.u32(TOKEN_CARD + 0x44, 42);
        scene.u64(TOKEN_CARD + 0x50, TOKEN);
        scene.list(0x82_000, 0x83_000, 3);
        scene.u64(0x83_000 + ARRAY_DATA + 32, 42);
        scene.u64(0x83_000 + ARRAY_DATA + 40, TOKEN_CARD);
        scene.u64(ITEMS + ARRAY_DATA + 24, TOKEN);
        scene.u32(CHARS + UNIT_COUNT, 4);
        assert_eq!(live(&mut decoder, &scene).board.unwrap().units, expected);
    }

    #[test]
    fn a_battle_before_its_garrison_manager_is_registered_is_loading() {
        let mut scene = Scene::new();
        scene.class(0x6f_000, "OtherSingleton", "Torappu");
        scene.u64(0x6e_000, 0x6f_000);
        let mut decoder = Decoder::default();
        for (count, value) in [(0, 0x73_000), (1, 0x6e_000)] {
            scene.u32(0x71_000 + 0x20, count);
            scene.u64(0x72_000 + ARRAY_DATA + 16, value);
            assert!(matches!(
                decoder.sample_stats(&scene, IMAGE),
                Ok(Snapshot::State(Phase::Loading))
            ));
        }
        scene.u64(0x72_000 + ARRAY_DATA + 16, 0x73_000);
        live(&mut decoder, &scene);
    }

    #[test]
    fn the_garrison_manager_is_found_wherever_it_moves_in_the_singleton_store() {
        const OTHER_SINGLETON: u64 = 0x6e_000;
        // Holds the manager's class but lies past the store's count: never a candidate.
        const STALE_MANAGER: u64 = 0x6d_000;
        let mut scene = Scene::new();
        scene.class(0x6f_000, "OtherSingleton", "Torappu");
        scene.u64(OTHER_SINGLETON, 0x6f_000);
        scene.u64(STALE_MANAGER, 0x73_000 + 0x20_000);
        scene.u64(0x72_000 + ARRAY_LENGTH, 2);
        let mut decoder = Decoder::default();
        for (rows, count) in [
            ([OTHER_SINGLETON, 0x73_000], 2),
            ([0x73_000, OTHER_SINGLETON], 2),
            ([OTHER_SINGLETON, 0x73_000], 2),
            ([0x73_000, STALE_MANAGER], 1),
        ] {
            scene.u32(0x71_000 + 0x20, count);
            for (slot, value) in rows.into_iter().enumerate() {
                let row = 0x72_000 + ARRAY_DATA + 24 * slot as u64;
                scene.put(row, &[0; 24]);
                scene.u64(row + 16, value);
            }
            live(&mut decoder, &scene);
        }
    }

    #[test]
    fn validates_module_range_before_read_and_propagates_permission_error() {
        struct Denied;
        impl Memory for Denied {
            fn read(&self, _: u64, _: &mut [u8]) -> io::Result<()> {
                Err(ErrorKind::PermissionDenied.into())
            }
        }
        let mut decoder = Decoder::default();
        let short = Image {
            size: ROOT_RVA + 7,
            ..IMAGE
        };
        assert!(
            matches!(decoder.sample(&Denied, short), Err(error) if error.kind() == ErrorKind::InvalidData)
        );
        assert!(
            matches!(decoder.sample(&Denied, IMAGE), Err(error) if error.kind() == ErrorKind::PermissionDenied)
        );
    }
}
