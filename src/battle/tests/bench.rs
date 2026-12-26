//! Offline read load and label stability for a garrison battle shaped like the live client:
//! eight deployed operators, token rows, other seats' cards, enemies, another singleton and a
//! 55 × 36 map. Each read costs 15 µs of simulated time (measured under Proton), and every
//! operator's damage list changes at each battle tick. The battle clock runs at about 30 Hz
//! (and 60 Hz at double speed), not phase-locked to the reader's timer. Statistics poll at
//! 20 Hz and the camera at 60 Hz, one after the other. Run with
//! `--ignored --exact battle::tests::bench::battle_read_load --nocapture`.
use super::*;

const OPERATORS: usize = 8;
const TOKENS: usize = 4;
const OTHER_CARDS: usize = 24;
const ENEMIES: usize = 24;
const SINGLETONS: usize = 1;
const MAP: (u64, u64) = (36, 55);
const BASE: u64 = 0x100_0000;
const START: u32 = 300;
const READ_NS: u64 = 15_000;
/// About 29.9 Hz: the game's tick drifts against the reader's 20 and 60 Hz timers.
const FRAME_NS: u64 = 33_467_000;
const STATS_HZ: u64 = 20;
const CAMERA_HZ: u64 = 60;
const SECONDS: u64 = 20;

struct Arena {
    scene: Scene,
    keys: Vec<String>,
    /// Per operator: the damage list's version field and its six counters.
    versions: Vec<u64>,
    values: Vec<u64>,
}

fn string(s: &mut Scene, object: u64, text: &str) {
    s.u64(object, 0x26_000);
    s.u32(object + 16, text.len() as u32);
    for (i, unit) in text.encode_utf16().enumerate() {
        s.put(object + 20 + 2 * i as u64, &unit.to_le_bytes());
    }
}

fn arena() -> Arena {
    let mut s = Scene::new();
    s.camera(VIEW);
    s.clock(START, i64::from(START) * SECOND / 30);
    let mut keys = Vec::new();
    let (mut versions, mut values) = (Vec::new(), Vec::new());

    // Counter rows: operators, then tokens, which the decoder skips by key.
    let rows = BASE;
    s.u64(rows, 0x2a_000);
    s.list(0x17_000, rows, (OPERATORS + TOKENS) as u32);
    for i in 0..OPERATORS + TOKENS {
        let at = 0x100 * i as u64;
        let row = rows + ARRAY_DATA + 16 * i as u64;
        let key = BASE + 0x1_0000 + at;
        s.u64(row, key);
        if i < OPERATORS {
            let name = format!("char_{:03}_bench", i);
            string(&mut s, key, &name);
            keys.push(name);
            let (stats, list, items) = (
                BASE + 0x2_0000 + at,
                BASE + 0x3_0000 + at,
                BASE + 0x4_0000 + at,
            );
            s.u64(stats, 0x24_000);
            s.u64(stats + DAMAGE, list);
            s.u64(list, 0x25_000);
            s.list(list, items, 6);
            s.put(items + ARRAY_DATA, &[0; 24]);
            s.u64(row + 8, stats);
            versions.push(list + LIST_HEAD + 12);
            values.push(items + ARRAY_DATA);
        } else {
            string(&mut s, key, &format!("token_{:03}_bench", i));
            s.u64(row + 8, 0);
        }
    }

    // Other singletons precede the garrison manager in the host's store.
    let entries = BASE + 0x5_0000;
    s.u64(entries, 0x92_000);
    s.u64(entries + ARRAY_LENGTH, (SINGLETONS + 1) as u64);
    s.put(0x71_000 + 0x18, &[0; 24]);
    s.u64(0x71_000 + 0x18, entries);
    s.u32(0x71_000 + 0x20, (SINGLETONS + 1) as u32);
    for i in 0..=SINGLETONS {
        let row = entries + ARRAY_DATA + 24 * i as u64;
        s.put(row, &[0; 24]);
        s.u32(row, i as u32);
        s.u32(row + 8, i as u32);
        let value = if i == SINGLETONS {
            0x73_000
        } else {
            let (object, class) = (
                BASE + 0x6_0000 + 0x100 * i as u64,
                BASE + 0x7_0000 + 0x100 * i as u64,
            );
            s.class(class, &format!("BenchSingleton{i}"), "Torappu");
            s.u64(object, class);
            object
        };
        s.u64(row + 16, value);
    }

    // A full-size map whose cell c holds tile index c.
    let (height, width) = MAP;
    let (map, grid, bounds, tiles) = (
        BASE + 0x10_0000,
        BASE + 0x11_0000,
        BASE + 0x10_8000,
        BASE + 0x12_0000,
    );
    let tile = |cell: u64| BASE + 0x20_0000 + 0x40 * cell;
    s.u64(map, 0x51_000);
    s.u64(grid, 0x53_000);
    s.u64(tiles, 0x56_000);
    s.u64(CTRL + MAP_DATA, map);
    s.u64(map + MAP_GRID, grid);
    s.u64(map + MAP_TILES, tiles);
    s.u64(grid + ARRAY_BOUNDS, bounds);
    s.u64(bounds, height);
    s.u64(bounds + 8, 0);
    s.u64(bounds + 16, width);
    s.u64(bounds + 24, 0);
    s.u64(grid + ARRAY_LENGTH, height * width);
    s.u64(tiles + ARRAY_LENGTH, height * width);
    for cell in 0..height * width {
        s.put(grid + ARRAY_DATA + 2 * cell, &(cell as u16).to_le_bytes());
        s.u64(tiles + ARRAY_DATA + 8 * cell, tile(cell));
    }

    // Live slots: a trap, enemies and this player's deployed operators.
    let local = |i: usize| BASE + 0x40_0000 + 0x1000 * i as u64;
    let enemy = |k: usize| BASE + 0x50_0000 + 0x1000 * k as u64;
    let mut slots = vec![0x60_000];
    slots.extend((0..ENEMIES / 2).map(enemy));
    slots.extend((0..OPERATORS).map(local));
    slots.extend((ENEMIES / 2..ENEMIES).map(enemy));
    let items = BASE + 0x30_0000;
    s.u64(items, 0x5e_000);
    s.u64(items + ARRAY_LENGTH, 256);
    s.u64(CHARS + UNIT_ITEMS, items);
    s.u32(CHARS + UNIT_COUNT, slots.len() as u32);
    for (n, unit) in slots.iter().enumerate() {
        s.u64(items + ARRAY_DATA + 8 * n as u64, *unit);
    }
    for k in 0..ENEMIES {
        s.u64(enemy(k), 0x65_000);
    }
    for (i, key) in keys.iter().enumerate() {
        let unit = local(i);
        let root = BASE + 0x31_0000 + 0x100 * i as u64;
        let cell = (28 + i as u64 / 7) * width + 38 + i as u64 % 7;
        s.u64(unit, 0x65_000);
        s.u32(unit + UNIT_SIDE, 1);
        s.u64(unit + UNIT_ID, BASE + 0x1_0000 + 0x100 * i as u64);
        s.u64(unit + ROOT_TILE, root);
        s.u64(root, 0x67_000);
        s.u64(root + TILE_DATA, tile(cell));
        s.u64(tile(cell), 0x58_000);
        s.u32(tile(cell) + HEIGHT_TYPE, (i % 2) as u32);
        assert!(key.starts_with("char_"));
    }

    // Cards of every seat; only this seat's cards name deployed characters.
    let cards = BASE + 0x60_0000;
    s.u64(cards, 0xa3_000);
    s.list(0x82_000, cards, (OPERATORS + OTHER_CARDS) as u32);
    let (mut mine, mut other) = (0, 0);
    for j in 0..OPERATORS + OTHER_CARDS {
        let chess = BASE + 0x61_0000 + 0x100 * j as u64;
        let uid = 100 + j as u32;
        let row = cards + ARRAY_DATA + 16 * j as u64;
        s.u64(row, u64::from(uid));
        s.u64(row + 8, chess);
        s.u64(chess, 0xa4_000);
        s.u32(chess + 0x44, uid);
        if j % 4 == 0 && mine < OPERATORS || other == OTHER_CARDS {
            s.u32(chess + 0x30, SEAT);
            s.u32(chess + 0x40, 1);
            s.u64(chess + 0x50, local(mine));
            s.u32(local(mine) + 0x548, uid);
            mine += 1;
        } else {
            s.u32(chess + 0x30, [1, 2, 4][other % 3]);
            s.u32(chess + 0x40, 2);
            s.u64(chess + 0x50, 0);
            other += 1;
        }
    }
    Arena {
        scene: s,
        keys,
        versions,
        values,
    }
}

/// Counters after `frame`: nondecreasing, and distinct per operator and slot.
fn damage(frame: u32, operator: usize) -> [f32; 6] {
    let f = (frame - START) as f32;
    let o = (operator + 1) as f32;
    [0.0, 10.0 * o * f, 3.0 * f, o, 2.0 * f, 0.5 * o]
}

/// The arena as the game updates it while a reader takes 15 µs per read.
struct Live<'a> {
    arena: &'a Arena,
    frame_ns: u64,
    now: Cell<u64>,
    reads: Cell<u64>,
}

impl Live<'_> {
    fn new(arena: &Arena, frame_ns: u64) -> Live<'_> {
        Live {
            arena,
            frame_ns,
            now: Cell::new(0),
            reads: Cell::new(0),
        }
    }

    fn frame(&self) -> u32 {
        START + (self.now.get() / self.frame_ns) as u32
    }
}

/// Overwrites the part of `bytes` (read at `address`) that overlaps `value` at `at`.
fn patch(address: u64, bytes: &mut [u8], at: u64, value: &[u8]) {
    let start = at.max(address);
    let end = (at + value.len() as u64).min(address + bytes.len() as u64);
    if start < end {
        bytes[(start - address) as usize..(end - address) as usize]
            .copy_from_slice(&value[(start - at) as usize..(end - at) as usize]);
    }
}

impl Memory for Live<'_> {
    fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
        self.arena.scene.read(address, bytes)?;
        self.reads.set(self.reads.get() + 1);
        self.now.set(self.now.get() + READ_NS);
        let frame = self.frame();
        let mut clock = [0; 12];
        clock[..4].copy_from_slice(&frame.to_le_bytes());
        clock[4..].copy_from_slice(&(i64::from(frame) * SECOND / 30).to_le_bytes());
        patch(address, bytes, CLOCK_AT, &clock);
        for (operator, (&version, &values)) in self
            .arena
            .versions
            .iter()
            .zip(&self.arena.values)
            .enumerate()
        {
            patch(address, bytes, version, &frame.to_le_bytes());
            let mut counters = [0; 24];
            for (slot, value) in damage(frame, operator).into_iter().enumerate() {
                counters[4 * slot..4 * slot + 4].copy_from_slice(&value.to_bits().to_le_bytes());
            }
            patch(address, bytes, values, &counters);
        }
        Ok(())
    }
}

#[derive(Default)]
struct Tally {
    calls: u64,
    reads: u64,
}

impl Tally {
    fn add(&mut self, reads: u64) {
        self.calls += 1;
        self.reads += reads;
    }

    fn mean(&self) -> f64 {
        self.reads as f64 / self.calls.max(1) as f64
    }
}

/// The first tick strictly after `now`, skipping missed ones.
fn next(due: u64, period: u64, now: u64) -> u64 {
    due + ((now.max(due) - due) / period + 1) * period
}

#[derive(Default)]
struct Report {
    stats: Tally,
    camera: Tally,
    frames: u64,
    skipped: u64,
    flashes: u64,
    estimated: u64,
    boardless: u64,
    ticks: u64,
    hidden: u64,
}

impl Report {
    fn pct(part: u64, whole: u64) -> f64 {
        100.0 * part as f64 / whole.max(1) as f64
    }
}

/// One battle from a clean baseline, with the game ticking every `frame_ns`.
fn simulate(arena: &mut Arena, frame_ns: u64) -> Report {
    // An observed empty table makes a clean baseline.
    let mut decoder = Decoder::default();
    let rows = (OPERATORS + TOKENS) as u32;
    arena.scene.u32(0x17_000 + LIST_HEAD + 8, 0);
    assert!(matches!(
        decoder.sample_stats(&arena.scene, IMAGE),
        Ok(Snapshot::Live(frame)) if frame.operators.is_empty()
    ));
    arena.scene.u32(0x17_000 + LIST_HEAD + 8, rows);

    let arena = &*arena;
    let live = Live::new(arena, frame_ns);
    let end = SECONDS * 1_000_000_000;
    let (stats_period, camera_period) = (1_000_000_000 / STATS_HZ, 1_000_000_000 / CAMERA_HZ);
    let (mut next_stats, mut next_camera) = (0, 0);
    let mut report = Report::default();
    let Report {
        stats,
        camera,
        frames,
        skipped,
        flashes,
        estimated,
        boardless,
        ticks,
        hidden,
    } = &mut report;
    let mut placed = false;
    let mut target: Option<Arc<CameraTarget>> = None;
    let mut pose = false;
    loop {
        let stats_due = next_stats <= next_camera;
        let due = next_stats.min(next_camera);
        if due >= end {
            break;
        }
        live.now.set(live.now.get().max(due));
        let before = live.reads.get();
        if stats_due {
            let snapshot = decoder.sample_stats(&live, IMAGE);
            stats.add(live.reads.get() - before);
            match snapshot {
                Ok(Snapshot::Skipped) => *skipped += 1,
                Ok(Snapshot::Live(frame)) => {
                    *frames += 1;
                    *estimated += u64::from(frame.estimated);
                    // Every accepted frame's counters belong to its own tick.
                    assert_eq!(frame.operators.len(), OPERATORS);
                    for (i, key) in arena.keys.iter().enumerate() {
                        let [_, physical, arts, true_damage, healing, elemental] =
                            damage(frame.frame, i).map(f64::from);
                        assert_eq!(
                            frame.operators[key],
                            OperatorDamage {
                                physical,
                                arts,
                                true_damage,
                                elemental,
                                healing,
                            },
                            "frame {} mixes ticks",
                            frame.frame
                        );
                    }
                    placed = frame.board.as_ref().is_some_and(|board| {
                        assert_eq!(board.units.len(), OPERATORS);
                        true
                    });
                    *boardless += u64::from(!placed);
                }
                // Rechecking and Uncertain flash the status line and hide the labels.
                _ => {
                    *flashes += 1;
                    placed = false;
                }
            }
            let current = decoder.camera_target();
            if current.as_ref().map(Arc::as_ptr) != target.as_ref().map(Arc::as_ptr) {
                target = current;
                pose = false;
            }
            next_stats = next(due, stats_period, live.now.get());
        } else {
            if let Some(target) = &target {
                match target.read(&live, IMAGE) {
                    Ok(_) => pose = true,
                    Err(error) if torn(&error) => {}
                    Err(_) => pose = false,
                }
                camera.add(live.reads.get() - before);
            }
            *ticks += 1;
            *hidden += u64::from(!(placed && pose));
            next_camera = next(due, camera_period, live.now.get());
        }
    }
    assert!(
        *frames > 0 && camera.calls > 0,
        "the battle was never sampled"
    );
    report
}

#[test]
#[ignore = "benchmark; run explicitly with --ignored --nocapture"]
fn battle_read_load() {
    let mut arena = arena();

    // A status-only poll during preparation.
    arena.scene.phase(2, 0);
    let idle = {
        let live = Live::new(&arena, FRAME_NS);
        let snapshot = Decoder::default().sample_stats(&live, IMAGE);
        assert!(matches!(snapshot, Ok(Snapshot::State(Phase::Preparing))));
        live.reads.get()
    };
    arena.scene.phase(4, 3);

    let normal = simulate(&mut arena, FRAME_NS);
    let double = simulate(&mut arena, FRAME_NS / 2);
    let load = normal.stats.mean() * STATS_HZ as f64 + normal.camera.mean() * CAMERA_HZ as f64;
    println!("METRIC battle_reads_per_s={load:.0}");
    println!("METRIC stats_reads={:.1}", normal.stats.mean());
    println!("METRIC camera_reads={:.1}", normal.camera.mean());
    println!("METRIC idle_reads_per_s={}", idle * STATS_HZ);
    for (suffix, report) in [("", &normal), ("_2x", &double)] {
        println!(
            "METRIC skipped_pct{suffix}={:.2}",
            Report::pct(report.skipped, report.stats.calls)
        );
        println!(
            "METRIC label_hidden_pct{suffix}={:.2}",
            Report::pct(report.hidden, report.ticks)
        );
        println!(
            "METRIC boardless_pct{suffix}={:.2}",
            Report::pct(report.boardless, report.frames)
        );
        println!("METRIC status_flashes{suffix}={}", report.flashes);
        println!("METRIC estimated_frames{suffix}={}", report.estimated);
    }
}
