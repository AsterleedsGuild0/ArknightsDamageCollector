//! Ordered status events from the collector to its overlay. A snapshot and its event
//! share a sequence number. A subsequent interruption can occur within the same poll.
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 4;
/// Game time, not wall time: tolerate accelerated play but not long unobserved intervals.
pub const MAX_SAMPLE_GAP_SECONDS: f64 = 3.0;
pub const EVENT_PREFIX: &str = "adc-state ";
pub const OVERLAY_ENV: &str = "ARKNIGHTS_DAMAGE_OVERLAY_EVENTS";

pub const DEFAULT_SAMPLE_HZ: u32 = 50;
pub const MAX_HZ: u32 = 100;
// Overlay → collector stdin: a rate in Hz or a recording/lifetime command.
pub const RECORD_OFF: u8 = 0x80;
pub const RECORD_ON: u8 = 0x81;
pub const STOP: u8 = 0xff;

pub fn interval(hz: u32) -> std::time::Duration {
    std::time::Duration::from_secs_f64(1.0 / f64::from(hz))
}

/// World-space position, Unity (x, y, z, w) rotation and vertical field of view in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraPose {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub vertical_fov: f32,
}

impl CameraPose {
    pub fn valid(&self) -> bool {
        let norm: f32 = self.rotation.iter().map(|v| v * v).sum();
        self.position.iter().all(|v| v.is_finite())
            && (0.99..=1.01).contains(&norm)
            && (1.0..179.0).contains(&self.vertical_fov)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Preparing,
    Starting,
    Capturing,
    Settling,
    Spectating,
    Uncertain,
    Paused,
    Waiting,
    Restarting,
    Loading,
    Rechecking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub stream_id: u64,
    pub sequence: u64,
    /// Nonzero for a local frame, including its initial empty table and settlement.
    /// Zero for a phase without a frame, including PRELOAD and BEGIN.
    pub round_marker: u64,
    pub phase: Phase,
    pub estimated: bool,
}

impl Event {
    pub fn message(self) -> &'static str {
        match self.phase {
            Phase::Preparing => "Preparing for the next battle.",
            Phase::Starting => "Battle starting; waiting for operator counters.",
            Phase::Capturing => "Recording your battle.",
            Phase::Settling if self.round_marker == 0 => "Waiting for settlement.",
            Phase::Settling => "Your battle has ended; waiting for settlement.",
            Phase::Spectating => "Spectating; keeping your last totals.",
            Phase::Uncertain => "Cannot identify your battle area; waiting for a local view.",
            Phase::Paused => "Battle paused.",
            Phase::Waiting => "Waiting for the next phase.",
            Phase::Restarting => "Restarting the battle.",
            Phase::Loading => "Waiting for a battle with operator counters.",
            Phase::Rechecking => "No validated frame at this tick; nothing was written.",
        }
    }
}
