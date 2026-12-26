//! Garrison Protocol state and ownership, Windows PC 2.8.01. The controller's side is
//! assigned from a map area, not from the local player's seat.
use super::{
    ARRAY_DATA, ARRAY_LENGTH, Battle, MAX_UNITS, Memory, ROOT_TILE, Reader, Record, UNIT_ID,
    UNIT_SIDE, field32, field64, invalid, pointer, require, word32, word64,
};
use crate::protocol::Phase;
use std::io;

const AUTO: &str = "Torappu.Battle.AutoChess";
const DATA: &str = "Torappu.Battle.DataCenter";
const HOST: u64 = 0x2e8;
const STORE: u64 = 0x10;
const GAME_STATUS: u64 = 0x38;
const STATE_MODEL: u64 = 0x10;
const MACHINE: u64 = 0x18;
const STATE_ID: u64 = 0x5c;
const CURRENT_STATE: u64 = 0x60;
const STATE_FINISHED: u64 = 0x10;
const STATE: u64 = 0x14;
const SUB_STATE: u64 = 0x18;
const CENTER: u64 = 0x40;
const SELF_INDEX: u64 = 0x38;
const ROUND: u64 = 0x3c;
const OBSERVER: u64 = 0x118;
const OBSERVER_INDICES: u64 = 0x18;
const MAP_AREAS: u64 = 0x70;
const PLAYER_AREAS: u64 = 0x68;
const BATTLE_STATUS: u64 = 0xf0;
const SELF_ROUNDS: u64 = 0x20;
const FINISHED: u64 = 0x14;
const INDEXER: u64 = 0x128;
const CARDS: u64 = 0xc0;
const PLAYER_INDEX: u64 = 0x30;
const CHESS_SIDE: u64 = 0x40;
const CARD_UID: u64 = 0x44;
const CHARACTER: u64 = 0x50;
const CHARACTER_CARD: u64 = 0x548;
/// `ChessInst` and `Character` up to their last field read here, each taken in one read.
const CHESS_FIELDS: usize = CHARACTER as usize + 8;
pub(super) const UNIT_FIELDS: usize = CHARACTER_CARD as usize + 4;
/// The fields (offset, length) that bind a card to its seat, side and character, and a
/// character to its side, key, tile and card. Other character fields animate.
const CARD_BINDING: [(u64, usize); 4] =
    [(0, 8), (PLAYER_INDEX, 4), (CHESS_SIDE, 8), (CHARACTER, 8)];
const UNIT_BINDING: [(u64, usize); 5] = [
    (0, 8),
    (UNIT_SIDE, 4),
    (UNIT_ID, 8),
    (ROOT_TILE, 8),
    (CHARACTER_CARD, 4),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    Help,
    Boss,
}

impl Kind {
    /// MapAreaType -> PlayerSide. Help and boss battles reassign the areas.
    fn side(self, area: u32) -> Option<u32> {
        match (self, area) {
            (Self::Normal, 25..=28) => Some(area - 24),
            (Self::Help, 29..=30) => Some(area - 28),
            (Self::Boss, 31..=34) => Some(area - 30),
            _ => None,
        }
    }
}

/// A normal battle and its subsequent joint defense have the same HUD round.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Engagement {
    center: u64,
    round: u32,
    kind: Kind,
    pub(super) seat: u32,
}

impl Engagement {
    /// Whether this is `last` itself, or `last` as its round finishes: the HUD round advances
    /// within a few ticks of the last battle's completion, before or after it shows, while the
    /// battle and its clock go on. The caller still requires the same controller, a forward
    /// clock and continuing counters, which the next round's battle does not have.
    pub(super) fn continues(self, last: Self) -> bool {
        self == last
            || Self {
                round: last.round.wrapping_add(1),
                ..last
            } == self
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum View {
    State(Phase),
    /// The engagement is known even though its counters cannot be attributed to us.
    Suspended(Phase, Engagement),
    /// The local battle ended, but its side or participation record is already gone.
    Finished(Engagement),
    Local(Local),
}

impl View {
    /// Whether this is `earlier`'s local battle, complete: it ended between the two
    /// derivations, or its completion moved on (its side released, or the HUD round advanced).
    /// Still the same engagement of the same seat, so nothing was misattributed.
    pub(super) fn ends(&self, earlier: &View) -> bool {
        let before = match earlier {
            View::Local(local) => local.id,
            View::Finished(id) => *id,
            _ => return false,
        };
        match self {
            View::Finished(id) => id.continues(before),
            View::Local(after) => after.ended && after.id.continues(before),
            _ => false,
        }
    }
}

/// The reference chain and ownership evidence for one local view.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Local {
    pub id: Engagement,
    pub ended: bool,
    manager: u64,
    status: u64,
    model: u64,
    machine: u64,
    state: u64,
    sub: u32,
    observer: u64,
    indices: [u8; 16],
    areas: u64,
    players: u64,
    finish: Option<(u64, u64, u64, bool)>,
}

impl<M: Memory> Reader<'_, M> {
    fn number(&self, object: u64, offset: u64) -> io::Result<u32> {
        Ok(word32(&self.bytes::<4>(object, offset)?))
    }

    fn flag(&self, object: u64, offset: u64) -> io::Result<bool> {
        match self.bytes::<1>(object, offset)? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(invalid("invalid completion flag")),
        }
    }

    fn child(
        &self,
        object: u64,
        offset: u64,
        name: &'static str,
        ns: &'static str,
    ) -> io::Result<u64> {
        let value = self.ptr(object, offset)?;
        self.object(value, name, ns)?;
        Ok(value)
    }

    /// Both dictionaries have 24-byte entries: hash, next, padded key and object reference.
    /// Negative hashes mark free slots. Do not follow values belonging to other seats.
    /// `first` is a slot to try before scanning from the start. Returns the matching value and
    /// its slot; the head and the matching entry join `held`.
    fn dictionary_value(
        &self,
        dict: u64,
        limit: u32,
        first: Option<u64>,
        held: &mut Vec<Record>,
        mut matches: impl FnMut(u32, u64) -> io::Result<bool>,
    ) -> io::Result<Option<(u64, u64)>> {
        self.object(dict, "Dictionary`2", "System.Collections.Generic")?;
        let head = self.bytes::<24>(dict, 0x18)?;
        let entries = word64(&head);
        let count = word32(&head[8..]);
        require(count <= limit, "invalid dictionary size")?;
        if count == 0 {
            return Ok(None);
        }
        self.object(entries, "Entry[]", "")?;
        require(
            u64::from(count) <= self.ptr(entries, ARRAY_LENGTH)?,
            "short dictionary array",
        )?;
        let count = u64::from(count);
        let mut found = None;
        for i in first
            .filter(|&slot| slot < count)
            .into_iter()
            .chain(0..count)
        {
            let offset = ARRAY_DATA + 24 * i;
            let row = self.bytes::<24>(entries, offset)?;
            let value = word64(&row[16..]);
            if word32(&row) as i32 >= 0 && matches(word32(&row[8..]), value)? {
                held.push(Record {
                    address: entries + offset,
                    bytes: row.to_vec(),
                });
                found = Some((value, i));
                break;
            }
        }
        held.push(Record {
            address: dict + 0x18,
            bytes: head.to_vec(),
        });
        Ok(found)
    }

    fn local_finished(
        &self,
        center: u64,
        seat: u32,
        held: &mut Vec<Record>,
    ) -> io::Result<Option<(u64, u64, u64, bool)>> {
        // m_roundStatus follows the viewed player. Look up our own ordinary round instead.
        let status = self.child(
            center,
            BATTLE_STATUS,
            "AutoChessBattleStatusDataModel",
            AUTO,
        )?;
        let rounds = self.ptr(status, SELF_ROUNDS)?;
        let Some((round, _)) =
            self.dictionary_value(rounds, 16, None, held, |key, _| Ok(key == seat))?
        else {
            return Ok(None);
        };
        self.object(round, "SelfBattleRoundStatus", "")?;
        Ok(Some((status, rounds, round, self.flag(round, FINISHED)?)))
    }

    /// The logger filters by side, then aggregates by operator key. If two seats share
    /// that side the rows cannot be attributed, even when the view is local.
    fn owns_side(
        &self,
        players: u64,
        seat: u32,
        kind: Kind,
        side: u32,
        held: &mut Vec<Record>,
    ) -> io::Result<bool> {
        let (list, pairs) = self.pair_list(players, 16, 8)?;
        let mut local = None;
        let mut shared = false;
        for pair in pairs.chunks_exact(8) {
            let assigned = kind.side(word32(&pair[4..]));
            if word32(pair) == seat {
                require(local.is_none(), "duplicate local seat")?;
                require(assigned.is_some(), "invalid battle area")?;
                local = assigned;
            } else if assigned == Some(side) {
                shared = true;
            }
        }
        list.hold(players, &[], held);
        Ok(!shared && local == Some(side))
    }

    /// The collections the view was read through join `held`, to be compared again once the
    /// view is no longer relied on: a changed collection makes the derivation a torn read.
    pub(super) fn phase(&self, battle: &Battle, held: &mut Vec<Record>) -> io::Result<View> {
        let host = self.child(battle.identity.controller, HOST, "SingletonHost", "")?;
        let store = self.ptr(host, STORE)?;
        // Only one garrison manager exists: trying the slot it held in the previous sample
        // first finds the same value as a scan from the start, without reading the classes of
        // the singletons before it.
        let hint = self.session.and_then(|session| session.manager_slot.get());
        let manager = self.dictionary_value(store, 96, hint, held, |_, value| {
            require(pointer(value), "invalid singleton")?;
            self.class_matches(self.ptr(value, 0)?, "AutoChessGameManager", AUTO)
        })?;
        // A new battle's controller can appear before the garrison manager is registered.
        let Some((manager, slot)) = manager else {
            return Ok(View::State(Phase::Loading));
        };
        if let Some(session) = self.session {
            session.manager_slot.set(Some(slot));
        }
        let status = self.child(manager, GAME_STATUS, "AutoChessGameStatus", AUTO)?;
        let model = self.child(status, STATE_MODEL, "AutoChessGameStateModel", "")?;
        let machine = self.child(model, MACHINE, "AutoChessGameStateMachine", "")?;
        let phase = self.number(machine, STATE_ID)?;
        let kind = match phase {
            4 => Kind::Normal,
            5 => Kind::Help,
            6 => Kind::Boss,
            0 | 1 => return Ok(View::State(Phase::Loading)),
            2 | 3 => return Ok(View::State(Phase::Preparing)),
            7 | 8 => return Ok(View::State(Phase::Settling)),
            9 => return Ok(View::State(Phase::Paused)),
            100 | 101 => return Ok(View::State(Phase::Waiting)),
            102..=104 => return Ok(View::State(Phase::Restarting)),
            _ => return Err(invalid("invalid garrison state")),
        };
        let state = self.ptr(machine, CURRENT_STATE)?;
        if state == 0 {
            return Ok(View::State(Phase::Starting));
        }
        self.object(state, "AutoChessGameState", "")?;
        require(
            self.number(state, STATE)? == phase,
            "garrison state changed",
        )?;
        let sub = self.number(state, SUB_STATE)?;
        require(sub <= 4, "invalid garrison substate")?;
        // NONE, PRELOAD and BEGIN can still expose the preceding battle's table.
        if sub < 3 || battle.state < 2 {
            return Ok(View::State(Phase::Starting));
        }
        let center = self.child(manager, CENTER, "AutoChessDataCenter", DATA)?;
        let seat = self.number(center, SELF_INDEX)?;
        let round = self.number(center, ROUND)?;
        require(
            seat as i32 > 0 && round as i32 >= 0,
            "invalid local seat or round",
        )?;
        let id = Engagement {
            center,
            round,
            kind,
            seat,
        };
        let observer = self.child(center, OBSERVER, "AutoChessObModel", AUTO)?;
        let indices = self.bytes::<16>(observer, OBSERVER_INDICES)?;
        let view = word32(&indices[4..]);
        let dead = word32(&indices[8..]) as i32;
        let cached = word32(&indices[12..]) as i32;
        require(
            word32(&indices) == seat && view as i32 > 0,
            "invalid observer indices",
        )?;
        if view != seat || dead > 0 {
            return Ok(View::Suspended(Phase::Spectating, id));
        }
        if cached > 0 && cached as u32 != seat {
            return Ok(View::Suspended(Phase::Uncertain, id));
        }

        // Only ordinary combat has a per-seat completion flag. Joint defense and
        // boss fights finish as a shared state; never reuse the preceding self round.
        let shared_end = sub == 4 || battle.state == 3 || self.flag(state, STATE_FINISHED)?;
        if shared_end && battle.side == 0 {
            return Ok(View::Finished(id));
        }
        let finish = match kind {
            Kind::Normal => self.local_finished(center, seat, held)?,
            Kind::Help | Kind::Boss => None,
        };
        let ended = shared_end || finish.is_some_and(|(_, _, _, done)| done);
        let unassigned = || {
            if ended {
                View::Finished(id)
            } else {
                View::Suspended(Phase::Uncertain, id)
            }
        };
        if battle.side == 0 || (kind == Kind::Normal && finish.is_none()) {
            return Ok(unassigned());
        }
        let areas = self.child(manager, MAP_AREAS, "AutoChessMapAreaManager", AUTO)?;
        let players = self.ptr(areas, PLAYER_AREAS)?;
        if !self.owns_side(players, seat, kind, battle.side, held)? {
            return Ok(unassigned());
        }
        Ok(View::Local(Local {
            id,
            ended,
            manager,
            status,
            model,
            machine,
            state,
            sub,
            observer,
            indices,
            areas,
            players,
            finish,
        }))
    }

    /// Whether the observer and the garrison state machine still show what verified `local`.
    /// Cheap enough for every camera read; statistics polls verify ownership itself.
    pub(super) fn same_view(&self, local: &Local) -> io::Result<bool> {
        let machine =
            self.bytes::<{ (CURRENT_STATE - STATE_ID) as usize + 8 }>(local.machine, STATE_ID)?;
        if field64(&machine, CURRENT_STATE - STATE_ID) != local.state {
            return Ok(false);
        }
        let state = self.bytes::<{ (SUB_STATE - STATE) as usize + 4 }>(local.state, STATE)?;
        Ok(word32(&machine) == word32(&state)
            && field32(&state, SUB_STATE - STATE) == local.sub
            && self.ptr(local.id.center, OBSERVER)? == local.observer
            && self.bytes::<16>(local.observer, OBSERVER_INDICES)? == local.indices)
    }

    /// A stale card can still point at a character. Require the live slot, owning seat,
    /// card key and both directions of the card/character association to agree.
    /// `place` receives the character's fields. The card rows and each placed card's and
    /// character's binding join `held`, which `place` may extend; the card index's references
    /// join `sources`.
    pub(super) fn local_units(
        &self,
        local: &Local,
        side: u32,
        slots: &[u8],
        held: &mut Vec<Record>,
        sources: &mut Vec<Record>,
        mut place: impl FnMut(&[u8; UNIT_FIELDS], u32, u32, &mut Vec<Record>) -> io::Result<()>,
    ) -> io::Result<()> {
        let center = local.id.center;
        let indexer = self.child(center, INDEXER, "AutoChessDataIndexer", DATA)?;
        let cards = self.ptr(indexer, CARDS)?;
        let (list, rows) = self.pair_list(cards, MAX_UNITS as usize, 16)?;
        list.hold(cards, &rows, held);
        for row in rows.chunks_exact(16) {
            let chess = word64(&row[8..]);
            let card_fields = self.fields::<CHESS_FIELDS>(chess, "ChessInst", AUTO)?;
            if field32(&card_fields, PLAYER_INDEX) != local.id.seat {
                continue;
            }
            let unit = field64(&card_fields, CHARACTER);
            if unit == 0 || !slots.chunks_exact(8).any(|p| word64(p) == unit) {
                continue;
            }
            require(pointer(unit), "invalid managed object")?;
            let unit_fields = self.bytes::<UNIT_FIELDS>(unit, 0)?;
            // Tokens derive from `Character` and share its fields.
            require(
                self.derives(word64(&unit_fields), "Character", "Torappu.Battle")?,
                "unexpected managed type",
            )?;
            let card = word32(row);
            if field32(&card_fields, CARD_UID) != card
                || field32(&unit_fields, CHARACTER_CARD) != card
                || field32(&card_fields, CHESS_SIDE) != side
                || field32(&unit_fields, UNIT_SIDE) != side
            {
                continue;
            }
            place(&unit_fields, card, local.id.seat, held)?;
            held.extend(
                CARD_BINDING.map(|(offset, len)| Record::field(chess, &card_fields, offset, len)),
            );
            held.extend(
                UNIT_BINDING.map(|(offset, len)| Record::field(unit, &unit_fields, offset, len)),
            );
        }
        sources.push(Record::u64(center + INDEXER, indexer));
        sources.push(Record::u64(indexer + CARDS, cards));
        Ok(())
    }
}
