use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, btree_map::Entry};
use std::io::{self, ErrorKind};

use crate::record::{Frame, OperatorDamage};

const ROOT_RVA: u64 = 147_274_440;
const LAZY_ROOT: u64 = 0x2000_0001 | (45_929 << 1);
const ADDRESS_MIN: u64 = 0x1_0000;
const ADDRESS_LIMIT: u64 = 0x7fff_ffff_ffff;
const CLASS_PARENT: u64 = 88;
const STATIC_FIELDS: u64 = 184;
const NATIVE: u64 = 16;
/// `BattleController.<playerSide>k__BackingField`: 1 while a garrison protocol battle runs, 0
/// during preparation and events. The clock restarts for both, so it is what tells them apart.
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

pub(crate) trait Memory {
    fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()>;
}

#[derive(Clone, Copy)]
pub(crate) struct Image {
    pub base: u64,
    pub size: u64,
}

pub(crate) enum Snapshot {
    Waiting,
    Live(Frame, Phase),
}

/// Garrison protocol alternates battles with preparation, which includes events between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Phase {
    Preparation,
    Battle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    controller: u64,
    native: u64,
    logger: u64,
    stats: u64,
    level: u64,
    mode: u64,
}

#[derive(Default)]
pub(crate) struct Decoder {
    last: Option<(Identity, u32, i64)>,
    round: u64,
}

impl Decoder {
    pub(crate) fn sample<M: Memory>(&mut self, memory: &M, image: Image) -> io::Result<Snapshot> {
        require(
            pointer(image.base)
                && image.size >= ROOT_RVA + 8
                && image.size <= ADDRESS_LIMIT - image.base,
            "battle root outside module",
        )?;
        let reader = Reader(memory);
        let Some(battle) = reader.battle(image.base + ROOT_RVA)? else {
            self.last = None;
            return Ok(Snapshot::Waiting);
        };
        let operators = reader.operators(&battle)?;
        let (identity, frame, time) = (battle.identity, battle.frame(), battle.time());
        if self.last.is_none_or(|(previous, last_frame, last_time)| {
            identity != previous || frame < last_frame || time < last_time
        }) {
            self.round = self
                .round
                .checked_add(1)
                .ok_or_else(|| invalid("round marker overflow"))?;
        }
        self.last = Some((identity, frame, time));
        let phase = if battle.side == 1 {
            Phase::Battle
        } else {
            Phase::Preparation
        };
        Ok(Snapshot::Live(
            Frame {
                round_marker: self.round,
                frame,
                game_seconds: time as f64 / SECOND as f64,
                ended: battle.state == 3,
                operators,
            },
            phase,
        ))
    }
}

struct Battle {
    root: u64,
    class: u64,
    parent: u64,
    singleton: u64,
    identity: Identity,
    rows: u64,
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
        if !self.class_matches(self.ptr(mode, 0)?, "AutoChessGameMode", "")? {
            return Ok(None);
        }
        let native = self.ptr(controller, NATIVE)?;
        let logger = self.ptr(controller, LOGGER)?;
        require(native == 0 || pointer(native), "invalid native controller")?;
        if logger != 0 {
            self.object(logger, "BattleLogger", "Torappu.Battle")?;
            require(
                self.ptr(logger, OWNER)? == controller,
                "battle logger has a different owner",
            )?;
        }
        if native == 0 || logger == 0 {
            return Ok(None);
        }
        let stats = self.ptr(logger, STATS)?;
        if stats == 0 {
            return Ok(None);
        }
        self.object(stats, "BattleStats", "")?;
        let rows = self.ptr(stats, ROWS)?;
        if rows == 0 {
            return Ok(None);
        }
        self.object(rows, "ListDict`2", "Torappu")?;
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
                logger,
                stats,
                level,
                mode,
            },
            rows,
            statics,
            tick: self.bytes(statics, CLOCK)?,
            state: word32(&self.bytes::<4>(controller, STATE)?),
            side: word32(&self.bytes::<4>(controller, PLAYER_SIDE)?),
        };
        require(
            battle.state <= 3
                && battle.side <= 1
                && (0..MAX_SECONDS * SECOND).contains(&battle.time()),
            "invalid battle clock, state or side",
        )?;
        Ok(Some(battle))
    }

    fn operators(&self, battle: &Battle) -> io::Result<BTreeMap<String, OperatorDamage>> {
        let list = self.list(battle.rows, MAX_ROWS)?;
        let mut entries = [0; MAX_ROWS * ROW_SIZE];
        let entries = &mut entries[..list.count * ROW_SIZE];
        if !entries.is_empty() {
            self.read(list.items, ARRAY_DATA, entries)?;
        }
        let mut operators = BTreeMap::new();
        for entry in entries.chunks_exact(ROW_SIZE) {
            if let Some(key) = self.operator_key(word64(entry))? {
                match operators.entry(key) {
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
        self.same_list(battle.rows, &list)?;
        let Identity {
            controller,
            native,
            logger,
            stats,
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
                && self.ptr(controller, NATIVE)? == native
                && self.ptr(controller, LOGGER)? == logger
                && self.ptr(logger, OWNER)? == controller
                && self.ptr(logger, STATS)? == stats
                && self.ptr(controller, LEVEL)? == level
                && self.ptr(stats, ROWS)? == battle.rows
                && self.ptr(battle.class, STATIC_FIELDS)? == battle.statics
                && word32(&self.bytes::<4>(controller, STATE)?) == battle.state
                && word32(&self.bytes::<4>(controller, PLAYER_SIDE)?) == battle.side
                && self.bytes::<12>(battle.statics, CLOCK)? == battle.tick,
            "battle changed while reading",
        )?;
        Ok(operators)
    }

    fn operator_key(&self, object: u64) -> io::Result<Option<String>> {
        self.object(object, "String", "System")?;
        let length = word32(&self.bytes::<4>(object, 16)?) as usize;
        require(
            (1..=MAX_KEY).contains(&length),
            "invalid operator key length",
        )?;
        let mut utf16 = [0; MAX_KEY * 2];
        self.read(object, 20, &mut utf16[..2 * length])?;
        let mut ascii = [0; MAX_KEY];
        for (unit, byte) in utf16[..2 * length].chunks_exact(2).zip(&mut ascii) {
            require(
                unit[1] == 0 && (unit[0].is_ascii_alphanumeric() || b"_#.-".contains(&unit[0])),
                "invalid operator key",
            )?;
            *byte = unit[0];
        }
        let ascii = &ascii[..length];
        Ok(ascii
            .starts_with(b"char_")
            .then(|| String::from_utf8(ascii.to_vec()).expect("validated ASCII")))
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
        // Slot 4 is healing; slot 0 is not one of the tracked damage types.
        let damage = OperatorDamage {
            physical: at(1)?,
            arts: at(2)?,
            true_damage: at(3)?,
            elemental: at(5)?,
        };
        require(
            self.ptr(row, DAMAGE)? == types,
            "damage list changed while reading",
        )?;
        self.same_list(types, &list)?;
        Ok(damage)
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
            let mut text = [0; 32];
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
        size: ROOT_RVA + 8,
    };
    const ROOT: u64 = IMAGE.base + ROOT_RVA;
    const CTRL: u64 = 0x14_000;
    const LOG: u64 = 0x15_000;
    const CLOCK_AT: u64 = 0x18_000 + CLOCK;
    const ENTRIES: u64 = 0x19_000 + ARRAY_DATA;
    const VALUES: u64 = 0x1e_000 + ARRAY_DATA;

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
            for (i, value) in [9999.0_f32, 15.5, 31.0, 7.0, 1234.0, 9.0]
                .into_iter()
                .enumerate()
            {
                s.u32(VALUES + 4 * i as u64, value.to_bits());
            }
            s.clock(60, 2 * SECOND + SECOND / 2);
            s.u32(CTRL + STATE, 1);
            s.u32(CTRL + PLAYER_SIDE, 1);
            s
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

    fn sample(decoder: &mut Decoder, memory: &impl Memory) -> (Frame, Phase) {
        match decoder.sample(memory, IMAGE).unwrap() {
            Snapshot::Live(frame, phase) => (frame, phase),
            Snapshot::Waiting => panic!("expected live battle"),
        }
    }

    fn live(decoder: &mut Decoder, memory: &impl Memory) -> Frame {
        sample(decoder, memory).0
    }

    #[test]
    fn reads_only_damage_for_character_keys() {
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
        scene.u32(CTRL + STATE, 1);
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
    fn tells_battle_from_preparation_by_player_side() {
        let mut scene = Scene::new();
        let mut decoder = Decoder::default();
        let (battle, phase) = sample(&mut decoder, &scene);
        assert_eq!(phase, Phase::Battle);
        scene.u32(CTRL + PLAYER_SIDE, 0);
        scene.clock(3, SECOND / 10);
        let (preparation, phase) = sample(&mut decoder, &scene);
        assert_eq!(phase, Phase::Preparation);
        assert_eq!(preparation.round_marker, battle.round_marker + 1);
        scene.u32(CTRL + PLAYER_SIDE, 2);
        assert!(
            matches!(decoder.sample(&scene, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData && error.to_string().contains("side"))
        );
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
        scene.u32(VALUES + 4, f32::NAN.to_bits());
        assert!(
            matches!(decoder.sample(&scene, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData && error.to_string().contains("counter"))
        );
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
                    bytes[1] ^= 1;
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
            CTRL + GAME_MODE,
            CTRL + PLAYER_SIDE,
        ] {
            let racing = Racing {
                scene: &scene,
                change,
                after_damage: Cell::new(false),
            };
            assert!(
                matches!(decoder.sample(&racing, IMAGE), Err(error) if error.kind() == ErrorKind::InvalidData && error.to_string().contains("battle changed"))
            );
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
            size: IMAGE.size - 1,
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
