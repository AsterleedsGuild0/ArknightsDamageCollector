mod garrison;

use crate::protocol::{CameraPose, MAX_SAMPLE_GAP_SECONDS, Phase, board_key};
use garrison::{Engagement, Local, View};
use std::collections::{BTreeMap, btree_map::Entry};
use std::hash::{DefaultHasher, Hash, Hasher};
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
const MAP_HASH_CHUNK: usize = 16 * 1024;
const MAX_LEVEL: usize = 160;
/// `CameraController` TypeInfo, active Unity camera and cached render pose.
const CAMERA_RVA: u64 = 0x8cffe50;
const ACTIVE_CAMERA: u64 = 0x18;
const CAMERA_POSE: u64 = 0xd8;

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

#[derive(Clone, Copy, PartialEq, Eq)]
struct MapSource {
    level_id: u64,
    map: u64,
    grid: u64,
    tiles: u64,
    size: (u64, u64),
    tile_count: u64,
    layout: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Deployments {
    manager: u64,
    characters: u64,
    items: u64,
    placed: u32,
    bindings: u64,
}

struct Placement {
    board: Board,
    map: MapSource,
    deployments: Deployments,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CameraScope {
    root: u64,
    identity: Identity,
    statics: u64,
    side: u32,
    local: Local,
    counters: CounterSource,
    map: MapSource,
    deployments: Deployments,
    round: u64,
    key: u64,
}

/// A nonempty placement verified by statistics. Contains no pose and owns no memory handle.
pub(crate) struct CameraTarget {
    scope: CameraScope,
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
        let reader = Reader(memory);
        let battle = reader
            .battle(root)?
            .ok_or_else(|| invalid("camera battle unavailable"))?;
        let (frame, time) = self
            .floor
            .lock()
            .unwrap()
            .ok_or_else(|| invalid("camera target revoked"))?;
        require(
            battle.identity == scope.identity
                && battle.statics == scope.statics
                && battle.side == scope.side
                && battle.frame() >= frame
                && battle.time() >= time,
            "camera battle changed",
        )?;
        let controller = battle.identity.controller;
        let check_view = || {
            require(
                reader.phase(&battle)? == View::Local(scope.local)
                    && reader.counter_source(controller)? == Some(scope.counters),
                "camera ownership changed",
            )?;
            reader.check_map(controller, scope.map)
        };
        // Check the local bindings without reading a damage row or locating any tile on the
        // grid. Recheck even after a failed pose: the fixed fallback also requires ownership.
        let check_deployments = || {
            require(
                reader.deployments(&battle, &scope.local, |_, _, _| {})? == scope.deployments,
                "camera deployments changed",
            )
        };
        check_view()?;
        check_deployments()?;
        let pose = reader.camera(image).ok();
        check_deployments()?;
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
    id: Engagement,
    identity: Identity,
    side: u32,
    source: Option<CounterSource>,
    frame: u32,
    time: i64,
    sampled: Instant,
    ended: bool,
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
        let result = self.read(memory, image, inline_camera, &mut verified);
        self.update_target(verified);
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
                floor: Mutex::new(Some(floor)),
            }));
        }
    }

    /// A later SETTLE may have no engagement ID. Forget a superseded group as soon
    /// as we see the new engagement, even if we only ever spectate it.
    fn interrupt(&mut self, battle: &Battle, id: Option<Engagement>) {
        self.interrupted = true;
        if self.tracking.as_ref().is_some_and(|last| {
            last.identity != battle.identity || id.is_some_and(|id| id != last.id)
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
        last.ended = true;
        Snapshot::Live(Frame {
            round_marker: self.round,
            frame: last.frame,
            game_seconds: last.time as f64 / SECOND as f64,
            ended: true,
            estimated: last.estimated,
            operators: BTreeMap::new(),
            board: None,
        })
    }

    fn read(
        &mut self,
        memory: &impl Memory,
        image: Image,
        inline_camera: bool,
        verified: &mut Option<(CameraScope, u32, i64)>,
    ) -> io::Result<Snapshot> {
        let reader = Reader(memory);
        let Some(battle) = reader.battle(image.battle_root()?)? else {
            self.tracking = None;
            return Ok(Snapshot::Waiting);
        };
        let view = reader.phase(&battle)?;
        let same_tick = || {
            require(reader.phase(&battle)? == view, "garrison view changed")?;
            reader.same_tick(&battle)
        };
        let recheck_view = || require(same_tick()?, "battle clock advanced");
        let (id, ended) = match &view {
            View::State(phase) => {
                recheck_view()?;
                match phase {
                    Phase::Settling => return Ok(self.settle(&battle, None)),
                    Phase::Paused => {}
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
            last.id == id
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
        if !ended && previous.is_some_and(|last| last.ended) {
            recheck_view()?;
            return Ok(Snapshot::State(Phase::Settling));
        }

        // A vanished side at END is evidence for carry-forward only. Do not follow
        // a logger which may already be filtering for a different player.
        let source = match view {
            View::Local(_) => reader.counter_source(battle.identity.controller)?,
            _ => None,
        };
        let recheck = || {
            if matches!(view, View::Local(_)) {
                require(
                    reader.counter_source(battle.identity.controller)? == source,
                    "counter source changed",
                )?;
            }
            same_tick()
        };
        let table = source.filter(|s| s.rows != 0);
        let operators = match table {
            Some(s) if !ended || previous.is_some_and(|last| last.source == Some(s)) => {
                reader.operators(s.rows)?
            }
            _ => BTreeMap::new(),
        };
        require(recheck()?, "battle clock advanced")?;
        if ended && operators.is_empty() {
            // Carry the original quality, but a later correction spans the lost side.
            if matches!(view, View::Finished(_)) {
                self.interrupted = true;
            }
            let last = self
                .tracking
                .as_mut()
                .expect("settlement requires a known battle");
            last.ended = true;
            return Ok(Snapshot::Live(Frame {
                round_marker: self.round,
                frame,
                game_seconds: time as f64 / SECOND as f64,
                ended: true,
                estimated: last.estimated,
                operators,
                board: None,
            }));
        }
        if table.is_none() && previous.is_some() {
            self.interrupted = true;
            return Ok(Snapshot::Waiting);
        }

        let previous = previous.filter(|last| {
            ended || (last.source.is_none_or(|s| Some(s) == table) && last.continues(&operators))
        });
        let continuing = previous.is_some();
        if !continuing {
            self.round = self
                .round
                .checked_add(1)
                .ok_or_else(|| invalid("round marker overflow"))?;
        }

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
        self.interrupted = false;
        // The frame moves to the recorder. Reuse the decoder's keys between polls.
        let mut counters = BTreeMap::new();
        if !ended {
            if continuing && let Some(last) = self.tracking.take() {
                counters = last.counters;
            }
            for (key, value) in &operators {
                if let Some(old) = counters.get_mut(key) {
                    old.clone_from(value);
                } else {
                    counters.insert(key.clone(), value.clone());
                }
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
            ended,
            estimated,
            counters,
        });
        // The counters already passed a strict recheck. A later tick only makes the
        // tiles stale; losing ownership also breaks the interval after this frame.
        let board = if let (View::Local(local), Some(counters)) = (&view, table)
            && !ended
            && !operators.is_empty()
        {
            // An unavailable board can coincide with a view switch.
            let mut placement = reader.board(&battle, local).ok().flatten();
            if inline_camera
                && let Some(placement) = &mut placement
                && !placement.board.units.is_empty()
            {
                placement.board.camera = reader.camera(image).ok();
            }
            let placement =
                placement.filter(|p| reader.check_map(battle.identity.controller, p.map).is_ok());
            match recheck() {
                Ok(true) => placement.map(
                    |Placement {
                         board,
                         map,
                         deployments,
                     }| {
                        if !inline_camera && !board.units.is_empty() {
                            let scope = CameraScope {
                                root: battle.root,
                                identity: battle.identity,
                                statics: battle.statics,
                                side: battle.side,
                                local: *local,
                                counters,
                                map,
                                deployments,
                                round: self.round,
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
                    },
                ),
                Ok(false) => None,
                Err(_) => {
                    self.interrupted = true;
                    None
                }
            }
        } else {
            None
        };
        let frame = Frame {
            round_marker: self.round,
            frame,
            game_seconds: time as f64 / SECOND as f64,
            ended,
            estimated,
            operators,
            board,
        };
        Ok(if self.interrupted {
            Snapshot::Interrupted(frame)
        } else {
            Snapshot::Live(frame)
        })
    }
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
    count: usize,
    capacity: u64,
}

struct Reader<'a, M>(&'a M);

impl<M: Memory> Reader<'_, M> {
    fn battle(&self, root: u64) -> io::Result<Option<Battle>> {
        let class = self.ptr(root, 0)?;
        if class == LAZY_ROOT {
            return Ok(None);
        }
        self.class(class, "BattleController", "Torappu.Battle")?;
        let parent = self.ptr(class, CLASS_PARENT)?;
        self.class(parent, "SingletonMonoBehaviour`1", "Torappu")?;
        let singleton = self.ptr(parent, STATIC_FIELDS)?;
        if singleton == 0 {
            return Ok(None);
        }
        require(pointer(singleton), "invalid singleton storage")?;
        let controller = self.ptr(singleton, 0)?;
        if controller == 0 {
            return Ok(None);
        }
        require(pointer(controller), "invalid controller")?;
        require(
            self.ptr(controller, 0)? == class,
            "controller class differs from root",
        )?;
        let mode = self.ptr(controller, GAME_MODE)?;
        if mode == 0 {
            return Ok(None);
        }
        require(pointer(mode), "invalid game mode")?;
        let mode_class = self.ptr(mode, 0)?;
        if !self.class_matches(mode_class, "AutoChessGameMode", "")? {
            return Ok(None);
        }
        let native = self.ptr(controller, NATIVE)?;
        if native == 0 {
            return Ok(None);
        }
        require(pointer(native), "invalid native controller")?;
        let level = self.ptr(controller, LEVEL)?;
        require(level == 0 || pointer(level), "invalid level pointer")?;
        let statics = self.ptr(class, STATIC_FIELDS)?;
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
            tick: self.bytes(statics, CLOCK)?,
            state: word32(&self.bytes::<4>(controller, STATE)?),
            side: word32(&self.bytes::<4>(controller, PLAYER_SIDE)?),
        };
        require(
            battle.state <= 3
                && battle.side <= 4
                && (0..MAX_SECONDS * SECOND).contains(&battle.time()),
            "invalid battle clock, state or side",
        )?;
        Ok(Some(battle))
    }

    fn counter_source(&self, controller: u64) -> io::Result<Option<CounterSource>> {
        let logger = self.ptr(controller, LOGGER)?;
        if logger == 0 {
            return Ok(None);
        }
        self.object(logger, "BattleLogger", "Torappu.Battle")?;
        require(
            self.ptr(logger, OWNER)? == controller,
            "battle logger has a different owner",
        )?;
        let stats = self.ptr(logger, STATS)?;
        if stats == 0 {
            return Ok(None);
        }
        self.object(stats, "BattleStats", "")?;
        Ok(Some(CounterSource {
            logger,
            stats,
            rows: self.ptr(stats, ROWS)?,
        }))
    }

    fn operators(&self, rows: u64) -> io::Result<BTreeMap<String, OperatorDamage>> {
        self.object(rows, "ListDict`2", "Torappu")?;
        let list = self.pair_list(rows, MAX_ROWS)?;
        let mut entries = [0; MAX_ROWS * ROW_SIZE];
        let entries = &mut entries[..list.count * ROW_SIZE];
        if !entries.is_empty() {
            self.read(list.items, ARRAY_DATA, entries)?;
        }
        let mut operators = BTreeMap::new();
        let mut text = [0; MAX_KEY * 2];
        for entry in entries.chunks_exact(ROW_SIZE) {
            if let Some(key) = self.operator_key(word64(entry), &mut text)? {
                match operators.entry(key.to_owned()) {
                    Entry::Vacant(slot) => {
                        slot.insert(self.damage(word64(&entry[8..]))?);
                    }
                    Entry::Occupied(_) => return Err(invalid("duplicate operator key")),
                }
            }
        }
        if !entries.is_empty() {
            let mut current = [0; MAX_ROWS * ROW_SIZE];
            let current = &mut current[..entries.len()];
            self.read(list.items, ARRAY_DATA, current)?;
            require(current == entries, "operator rows changed while reading")?;
        }
        self.same_list(rows, &list)?;
        Ok(operators)
    }

    /// Only a forward clock change can return `Ok(false)`; a rewind or a different
    /// controller, state or side is a discontinuity even during optional placement.
    fn same_tick(&self, battle: &Battle) -> io::Result<bool> {
        Ok(self.checked_clock(battle)? == (battle.frame(), battle.time()))
    }

    fn checked_clock(&self, battle: &Battle) -> io::Result<(u32, i64)> {
        let Identity {
            controller,
            native,
            level,
            mode,
        } = battle.identity;
        require(
            self.ptr(battle.root, 0)? == battle.class
                && self.ptr(battle.class, CLASS_PARENT)? == battle.parent
                && self.ptr(battle.parent, STATIC_FIELDS)? == battle.singleton
                && self.ptr(battle.singleton, 0)? == controller
                && self.ptr(controller, 0)? == battle.class
                && self.ptr(controller, GAME_MODE)? == mode
                && self.ptr(mode, 0)? == battle.mode_class
                && self.ptr(controller, NATIVE)? == native
                && self.ptr(controller, LEVEL)? == level
                && self.ptr(battle.class, STATIC_FIELDS)? == battle.statics
                && word32(&self.bytes::<4>(controller, STATE)?) == battle.state
                && word32(&self.bytes::<4>(controller, PLAYER_SIDE)?) == battle.side,
            "battle changed while reading",
        )?;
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
    /// is named.
    fn board(&self, battle: &Battle, local: &Local) -> io::Result<Option<Placement>> {
        let controller = battle.identity.controller;
        let level_id = self.ptr(controller, LEVEL_ID)?;
        if level_id == 0 {
            return Ok(None);
        }
        let level = self
            .ascii(level_id, b"_#.-/", &mut [0; MAX_LEVEL * 2])?
            .to_owned();
        let map = self.ptr(controller, MAP_DATA)?;
        self.object(map, "MapData", "Torappu")?;
        let grid = self.ptr(map, MAP_GRID)?;
        self.object(grid, "Int16[,]", "System")?;
        let (rows, cols) = self.grid_size(grid)?;
        let mut cells = vec![0; (2 * rows * cols) as usize];
        self.read(grid, ARRAY_DATA, &mut cells)?;
        let tiles = self.ptr(map, MAP_TILES)?;
        self.object(tiles, "TileData[]", "Torappu")?;
        let tile_count = self.ptr(tiles, ARRAY_LENGTH)?;
        require(
            (1..=MAX_MAP_SIDE * MAX_MAP_SIDE).contains(&tile_count),
            "invalid map tiles",
        )?;
        let mut tile_data = vec![0; (8 * tile_count) as usize];
        self.read(tiles, ARRAY_DATA, &mut tile_data)?;
        let mut units = Vec::new();
        let deployments = self.deployments(battle, local, |key, data, height| {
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
                });
            }
        })?;
        let mut layout = DefaultHasher::new();
        for chunk in cells
            .chunks(MAP_HASH_CHUNK)
            .chain(tile_data.chunks(MAP_HASH_CHUNK))
        {
            layout.write(chunk);
        }
        let map = MapSource {
            level_id,
            map,
            grid,
            tiles,
            size: (rows, cols),
            tile_count,
            layout: layout.finish(),
        };
        units.sort_by(|a, b| (&a.key, a.row, a.col).cmp(&(&b.key, b.row, b.col)));
        Ok(Some(Placement {
            board: Board {
                level,
                width: cols as u32,
                height: rows as u32,
                units,
                camera: None,
            },
            map,
            deployments,
        }))
    }

    fn grid_size(&self, grid: u64) -> io::Result<(u64, u64)> {
        let bounds = self.bytes::<32>(self.ptr(grid, ARRAY_BOUNDS)?, 0)?;
        let (rows, cols) = (word64(&bounds), word64(&bounds[16..]));
        require(
            word32(&bounds[8..]) == 0
                && word32(&bounds[24..]) == 0
                && (1..=MAX_MAP_SIDE).contains(&rows)
                && (1..=MAX_MAP_SIDE).contains(&cols)
                && self.ptr(grid, ARRAY_LENGTH)? == rows * cols,
            "invalid map grid",
        )?;
        Ok((rows, cols))
    }

    fn check_map(&self, controller: u64, map: MapSource) -> io::Result<()> {
        let check_source = || {
            require(
                self.ptr(controller, LEVEL_ID)? == map.level_id
                    && self.ptr(controller, MAP_DATA)? == map.map
                    && self.ptr(map.map, MAP_GRID)? == map.grid
                    && self.ptr(map.map, MAP_TILES)? == map.tiles
                    && self.grid_size(map.grid)? == map.size
                    && self.ptr(map.tiles, ARRAY_LENGTH)? == map.tile_count,
                "map changed while reading",
            )
        };
        check_source()?;
        // The same arrays can acquire different indices or tile references in place.
        // Compare the bytes used for placement, without reconstructing or retaining a grid.
        let mut layout = DefaultHasher::new();
        let mut buffer = [0; MAP_HASH_CHUNK];
        let (rows, cols) = map.size;
        for (array, length) in [
            (map.grid, (2 * rows * cols) as usize),
            (map.tiles, (8 * map.tile_count) as usize),
        ] {
            for offset in (0..length).step_by(MAP_HASH_CHUNK) {
                let chunk = &mut buffer[..(length - offset).min(MAP_HASH_CHUNK)];
                self.read(array, ARRAY_DATA + offset as u64, chunk)?;
                layout.write(chunk);
            }
        }
        require(layout.finish() == map.layout, "map layout changed")?;
        check_source()
    }

    fn deployments(
        &self,
        battle: &Battle,
        local: &Local,
        mut place: impl FnMut(&str, u64, u32),
    ) -> io::Result<Deployments> {
        let controller = battle.identity.controller;
        let manager = self.ptr(controller, UNIT_MANAGER)?;
        self.object(manager, "UnitManager", "Torappu.Battle")?;
        let characters = self.ptr(manager, CHARACTERS)?;
        self.object(characters, "UnorderedArray`1", "Torappu")?;
        let items = self.ptr(characters, UNIT_ITEMS)?;
        self.object(items, "Unit[]", "Torappu.Battle")?;
        // Slots past the count keep units that left the field, still pointing at their tiles.
        let count = u64::from(word32(&self.bytes::<4>(characters, UNIT_COUNT)?));
        require(
            count <= self.ptr(items, ARRAY_LENGTH)? && count <= MAX_UNITS,
            "invalid unit count",
        )?;
        let mut slots = [0; 8 * MAX_UNITS as usize];
        let slots = &mut slots[..(8 * count) as usize];
        self.read(items, ARRAY_DATA, slots)?;
        let mut placed = 0;
        let mut bindings = 0u64;
        let mut text = [0; MAX_KEY * 2];
        self.local_units(local, battle.side, slots, |unit| {
            let id = self.ptr(unit, UNIT_ID)?;
            let Some(key) = self.operator_key(id, &mut text)? else {
                return Ok(());
            };
            let tile = self.ptr(unit, ROOT_TILE)?;
            if tile == 0 {
                return Ok(());
            }
            self.object(tile, "Tile", "Torappu.Battle")?;
            let data = self.ptr(tile, TILE_DATA)?;
            self.object(data, "TileData", "Torappu")?;
            let height = word32(&self.bytes::<4>(data, HEIGHT_TYPE)?);
            require(height <= 8, "invalid tile height")?;
            place(key, data, height);
            require(
                self.ptr(unit, UNIT_ID)? == id
                    && self.ptr(unit, ROOT_TILE)? == tile
                    && self.ptr(tile, TILE_DATA)? == data,
                "unit placement changed",
            )?;
            // The card table may reorder without changing the deployed local units.
            let mut hash = DefaultHasher::new();
            (unit, key, tile, data, height).hash(&mut hash);
            placed += 1;
            bindings = bindings.wrapping_add(hash.finish());
            Ok(())
        })?;
        let mut again = [0; 8 * MAX_UNITS as usize];
        let again = &mut again[..slots.len()];
        self.read(items, ARRAY_DATA, again)?;
        require(
            again == slots
                && self.ptr(controller, UNIT_MANAGER)? == manager
                && self.ptr(manager, CHARACTERS)? == characters
                && self.ptr(characters, UNIT_ITEMS)? == items
                && u64::from(word32(&self.bytes::<4>(characters, UNIT_COUNT)?)) == count,
            "units changed while reading",
        )?;
        Ok(Deployments {
            manager,
            characters,
            items,
            placed,
            bindings,
        })
    }

    fn camera(&self, image: Image) -> io::Result<CameraPose> {
        require(image.size >= CAMERA_RVA + 8, "camera root outside module")?;
        let class = self.ptr(image.base, CAMERA_RVA)?;
        self.class(class, "CameraController", "Torappu.Battle")?;
        let parent = self.ptr(class, CLASS_PARENT)?;
        self.class(parent, "SingletonMonoBehaviour`1", "Torappu")?;
        let statics = self.ptr(parent, STATIC_FIELDS)?;
        require(pointer(statics), "invalid camera singleton storage")?;
        let controller = self.ptr(statics, 0)?;
        require(
            pointer(controller) && self.ptr(controller, 0)? == class,
            "camera controller differs from root",
        )?;
        let camera = self.ptr(controller, ACTIVE_CAMERA)?;
        require(pointer(camera), "invalid active camera")?;
        let camera_class = self.ptr(camera, 0)?;
        self.class(camera_class, "Camera", "UnityEngine")?;
        let native = self.ptr(camera, NATIVE)?;
        require(pointer(native), "invalid native camera")?;
        let bytes = self.bytes::<32>(controller, CAMERA_POSE)?;
        require(
            self.bytes::<32>(controller, CAMERA_POSE)? == bytes
                && self.ptr(camera, NATIVE)? == native
                && self.ptr(camera, 0)? == camera_class
                && self.ptr(controller, ACTIVE_CAMERA)? == camera
                && self.ptr(controller, 0)? == class
                && self.ptr(statics, 0)? == controller
                && self.ptr(parent, STATIC_FIELDS)? == statics
                && self.ptr(class, CLASS_PARENT)? == parent
                && self.ptr(image.base, CAMERA_RVA)? == class,
            "camera changed while reading",
        )?;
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
        self.object(object, "String", "System")?;
        let length = word32(&self.bytes::<4>(object, 16)?) as usize;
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

    fn damage(&self, row: u64) -> io::Result<OperatorDamage> {
        self.object(row, "CharAdvancedStats", "")?;
        let types = self.ptr(row, DAMAGE)?;
        self.object(types, "List`1", "System.Collections.Generic")?;
        let list = self.list(types, 6)?;
        require(list.count == 6, "invalid damage counter count")?;
        let values = self.bytes::<24>(list.items, ARRAY_DATA)?;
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
        require(
            self.ptr(row, DAMAGE)? == types,
            "damage list changed while reading",
        )?;
        self.same_list(types, &list)?;
        Ok(damage)
    }

    fn pair_list(&self, object: u64, max: usize) -> io::Result<List> {
        let list = self.list(object, max)?;
        if list.items != 0 {
            self.object(list.items, "KeyValuePair`2[]", "System.Collections.Generic")?;
        }
        Ok(list)
    }

    fn list(&self, object: u64, max: usize) -> io::Result<List> {
        let head = self.bytes::<16>(object, LIST_HEAD)?;
        let items = word64(&head);
        let count = word32(&head[8..]) as usize;
        require(count <= max, "invalid list count")?;
        let capacity = if items == 0 && count == 0 {
            0
        } else {
            require(pointer(items), "invalid list backing array")?;
            self.ptr(items, ARRAY_LENGTH)?
        };
        require(
            (count as u64..=65_536).contains(&capacity),
            "invalid list backing capacity",
        )?;
        Ok(List {
            head,
            items,
            count,
            capacity,
        })
    }

    fn same_list(&self, object: u64, list: &List) -> io::Result<()> {
        require(
            self.bytes::<16>(object, LIST_HEAD)? == list.head
                && (list.items == 0 || self.ptr(list.items, ARRAY_LENGTH)? == list.capacity),
            "list changed while reading",
        )
    }

    fn object(&self, object: u64, name: &str, namespace: &str) -> io::Result<()> {
        require(pointer(object), "invalid managed object")?;
        self.class(self.ptr(object, 0)?, name, namespace)
    }

    fn class(&self, class: u64, name: &str, namespace: &str) -> io::Result<()> {
        require(
            self.class_matches(class, name, namespace)?,
            "unexpected managed type",
        )
    }

    fn class_matches(&self, class: u64, name: &str, namespace: &str) -> io::Result<bool> {
        require(pointer(class), "invalid managed class")?;
        let names = self.bytes::<16>(class, 16)?;
        for (address, expected) in [(word64(&names), name), (word64(&names[8..]), namespace)] {
            let mut text = [0; 64];
            let text = &mut text[..expected.len() + 1];
            self.read(address, 0, text)?;
            if !text.starts_with(expected.as_bytes()) || text[expected.len()] != 0 {
                return Ok(false);
            }
        }
        Ok(true)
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
        self.0.read(address, buffer)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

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

    #[derive(Default)]
    struct Scene {
        bytes: BTreeMap<u64, u8>,
        name_offset: u64,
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
        }

        fn u32(&mut self, address: u64, value: u32) {
            self.put(address, &value.to_le_bytes());
        }

        fn class(&mut self, class: u64, name: &str, namespace: &str) {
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
        }

        fn clock(&mut self, frame: u32, time: i64) {
            self.u32(CLOCK_AT, frame);
            self.u64(CLOCK_AT + 4, time as u64);
        }
    }

    impl Memory for Scene {
        fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
            for (i, byte) in bytes.iter_mut().enumerate() {
                *byte = *self
                    .bytes
                    .get(&(address + i as u64))
                    .ok_or_else(|| invalid("fixture read outside populated bytes"))?;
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
        scene.u64(ROOT, LAZY_ROOT);
        assert!(matches!(
            decoder.sample(&scene, IMAGE).unwrap(),
            Snapshot::Waiting
        ));
        scene.u64(ROOT, 0x11_000);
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
    fn a_new_type_or_hud_round_splits_even_when_the_clock_does_not_restart() {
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
        scene.u32(CENTER + 0x3c, 12);
        assert_eq!(
            live(&mut decoder, &scene).round_marker,
            normal.round_marker + 3
        );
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
        scene.put(0x1b_000 + 30, &u16::from(b'c').to_le_bytes());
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
        assert_eq!(
            live(&mut decoder, &scene).board,
            Some(Board {
                level: "Activities/ACT3AUTOCHESS/level_act3autochess_m01".into(),
                width: 3,
                height: 2,
                units: vec![UnitTile {
                    key: "char_example".into(),
                    col: 1,
                    row: 1,
                    height: 1,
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
        assert!(target.read(&scene, IMAGE).is_err());
        let moved = stats_target(&mut decoder, &scene);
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
            if address == VIEW + CAMERA_POSE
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
    fn camera_floor_survives_a_tick_during_placement() {
        assert_camera_floor_survives(|decoder, scene| {
            let advancing = AdvanceDuringPlacement {
                scene,
                placing: Cell::new(false),
            };
            let Snapshot::Live(frame) = decoder.sample_stats(&advancing, IMAGE).unwrap() else {
                panic!("expected verified counters without placement");
            };
            assert_eq!((frame.frame, frame.game_seconds), (95, 4.0));
            assert_eq!(frame.operators["char_example"].physical, 15.5);
            assert!(frame.board.is_none());
        });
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
    fn a_camera_target_rejects_changed_battle_view_map_and_deployment_ownership() {
        let mut scene = Scene::new();
        scene.camera(VIEW);
        let target = stats_target(&mut Decoder::default(), &scene);
        for (at, original, changed) in [
            (OBSERVER + 0x1c, SEAT, 2), // spectating
            (OBSERVER + 0x24, SEAT, 2), // cached view belongs to another seat
            (CENTER + 0x38, SEAT, 2),
            (CENTER + 0x3c, 11, 12),
            (MACHINE + 0x5c, 4, 9), // paused
            (MACHINE + 0x5c, 4, 7), // settling
            (ACTIVE + 0x18, 3, 4),  // end of this battle
            (CTRL + PLAYER_SIDE, 1, 2),
            (AREA - 4, SEAT, 2),        // local seat no longer owns this side
            (CARD + 0x30, SEAT, 2),     // deployed operator belongs to someone else
            (LOCAL + 0x548, 40, 41),    // stale card association
            (CHARS + UNIT_COUNT, 3, 1), // gone from the live slots
            (0x57_400 + HEIGHT_TYPE, 1, 0),
        ] {
            scene.u32(at, changed);
            assert!(target.read(&scene, IMAGE).is_err(), "{at:x}");
            scene.u32(at, original);
        }
        for (at, original) in [
            (CTRL + NATIVE, 0x20_000),
            (CTRL + MAP_DATA, MAPD),
            (CTRL + LEVEL_ID, 0x68_000),
            (MAPD + MAP_GRID, GRID),
            (MAPD + MAP_TILES, TILES),
            (GRID + ARRAY_LENGTH, 6),
            (TILES + ARRAY_LENGTH, 6),
            (TILES + ARRAY_DATA + 8 * 4, 0x57_400),
            (LOG + OWNER, CTRL),
            (LOCAL + ROOT_TILE, 0x66_000),
        ] {
            scene.u64(at, 0);
            assert!(target.read(&scene, IMAGE).is_err(), "{at:x}");
            scene.u64(at, original);
        }
        scene.put(FINISHED, &[1]);
        assert!(target.read(&scene, IMAGE).is_err());
        scene.put(FINISHED, &[0]);
        for (frame, time) in [(59, 3 * SECOND), (61, SECOND)] {
            scene.clock(frame, time);
            assert!(target.read(&scene, IMAGE).is_err());
        }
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
            if self.seen.get() && address == self.at {
                bytes[..4].copy_from_slice(&self.value.to_le_bytes());
            }
            if address == VIEW + CAMERA_POSE {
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
            (AREA - 4, 2, false),
            (CARD + 0x30, 2, false),
            (MACHINE + 0x5c, 9, false),
            (CTRL + MAP_DATA, 0, false),
            (GRID + ARRAY_DATA, (1 << 16) | 4, false),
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
        scene.u32(CARD + 0x30, 2);
        let restored = AfterPose {
            scene: &scene,
            at: CARD + 0x30,
            value: SEAT,
            seen: Cell::new(false),
        };
        assert!(target.read(&restored, IMAGE).is_err());
        scene.u32(CARD + 0x30, SEAT);
        scene.u32(VIEW + CAMERA_POSE + 28, f32::NAN.to_bits());
        let race = AfterPose {
            scene: &scene,
            at: AREA - 4,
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
                if address == VIEW + CAMERA_POSE && self.1.replace(true) {
                    bytes[0] ^= 1;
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

    struct Moving<'a, M> {
        scene: &'a M,
        reads: Cell<u32>,
    }

    impl<M: Memory> Memory for Moving<'_, M> {
        fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.scene.read(address, bytes)?;
            if address == ITEMS + ARRAY_DATA {
                self.reads.set(self.reads.get() + 1);
                if self.reads.get() == 2 {
                    bytes[8] ^= 8;
                }
            }
            Ok(())
        }
    }

    #[test]
    fn a_board_moving_mid_read_is_left_out_and_a_tile_is_never_guessed() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        scene.u32(0x17_000 + LIST_HEAD + 8, 0);
        live(&mut decoder, &scene);
        scene.u32(0x17_000 + LIST_HEAD + 8, 2);
        let moving = Moving {
            scene: &scene,
            reads: Cell::new(0),
        };
        let frame = live(&mut decoder, &moving);
        assert_eq!((frame.board, frame.operators.len()), (None, 1));
        assert!(!live(&mut decoder, &scene).estimated);
        let target = stats_target(&mut decoder, &scene);
        scene.camera(VIEW);
        // Two cells naming the operator's tile leave its place unknown even before statistics poll.
        scene.put(GRID + ARRAY_DATA, &4u16.to_le_bytes());
        assert!(target.read(&scene, IMAGE).is_err());
        assert_eq!(live(&mut decoder, &scene).board.unwrap().units, []);
    }

    struct AdvanceDuringPlacement<'a> {
        scene: &'a Scene,
        placing: Cell<bool>,
    }

    impl Memory for AdvanceDuringPlacement<'_> {
        fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.scene.read(address, bytes)?;
            if address == ITEMS + ARRAY_DATA {
                self.placing.set(true);
            }
            if address == CLOCK_AT && self.placing.get() {
                let advanced = word32(bytes) + 1;
                bytes[..4].copy_from_slice(&advanced.to_le_bytes());
            }
            Ok(())
        }
    }

    #[test]
    fn a_clock_tick_during_the_board_read_keeps_the_damage_frame_without_a_board() {
        for advance in [false, true] {
            let mut scene = Scene::new();
            let mut decoder = Decoder::default();
            scene.u32(0x17_000 + LIST_HEAD + 8, 0);
            live(&mut decoder, &scene);
            scene.u32(0x17_000 + LIST_HEAD + 8, 2);
            for (number, damage) in [(60, 100f32), (75, 110.), (90, 120.)] {
                scene.clock(number, i64::from(number) * SECOND / 24);
                scene.u32(VALUES + 4, damage.to_bits());
                let ticking = advance && number == 60;
                let sample = if ticking {
                    decoder.sample_stats(
                        &AdvanceDuringPlacement {
                            scene: &scene,
                            placing: Cell::new(false),
                        },
                        IMAGE,
                    )
                } else {
                    decoder.sample_stats(&scene, IMAGE)
                };
                let Snapshot::Live(frame) = sample.unwrap() else {
                    panic!("expected live statistics");
                };
                assert_eq!(frame.frame, number);
                assert_eq!(frame.board.is_none(), ticking);
                assert_eq!(decoder.camera_target().is_none(), ticking);
                assert_eq!(frame.operators["char_example"].physical, f64::from(damage));
                assert!(!frame.estimated);
            }
        }
    }

    #[test]
    fn switching_view_during_placement_keeps_only_the_already_validated_counters() {
        struct Switch {
            scene: Scene,
            placing: Cell<bool>,
        }
        impl Memory for Switch {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if address == CTRL + LEVEL_ID {
                    self.placing.set(true);
                }
                if address == OBSERVER + 0x18 && self.placing.get() {
                    bytes[4] = 2;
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
                placing: Cell::new(false),
            };
            let mut decoder = Decoder::default();
            switch.scene.clock(240, 10 * SECOND);
            if confirmed {
                switch.scene.u32(0x17_000 + LIST_HEAD + 8, 0);
                live(&mut decoder, &switch.scene);
                switch.scene.u32(0x17_000 + LIST_HEAD + 8, 2);
            }
            switch.scene.u32(VALUES + 4, 100f32.to_bits());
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
    fn rejects_clock_or_object_changes_during_counter_read() {
        struct Racing<'a> {
            scene: &'a Scene,
            change: u64,
            after_damage: Cell<bool>,
        }
        impl Memory for Racing<'_> {
            fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.scene.read(address, bytes)?;
                if address == VALUES {
                    self.after_damage.set(true);
                }
                if address == self.change && self.after_damage.get() {
                    if address == OBSERVER + 0x18 {
                        bytes[4] = 2;
                    } else {
                        bytes[0] ^= 1;
                    }
                }
                Ok(())
            }
        }
        let scene = Scene::new();
        let mut decoder = Decoder::default();
        let initial = live(&mut decoder, &scene).round_marker;
        for change in [
            CLOCK_AT,
            CTRL + LOGGER,
            LOG + STATS,
            0x16_000 + ROWS,
            CTRL + GAME_MODE,
            CTRL + PLAYER_SIDE,
            CENTER + 0x3c,
            MACHINE + 0x60,
            ACTIVE + 0x10,
            ACTIVE + 0x18,
            OBSERVER + 0x18,
            AREA - 4,
            FINISHED,
        ] {
            let racing = Racing {
                scene: &scene,
                change,
                after_damage: Cell::new(false),
            };
            assert!(
                matches!(decoder.sample(&racing, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData)
            );
            assert!(live(&mut decoder, &scene).estimated);
            assert_eq!(live(&mut decoder, &scene).round_marker, initial);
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
