use std::{io, thread};

use serde::{Deserialize, Serialize};

use crate::{
    battle::Snapshot,
    protocol::Phase,
    record::Frame,
    sampling::{self, CameraConfig, Sampler, Schedule},
    windows::{self, Game, Target},
};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Message {
    Recording(bool),
    Frame(Frame),
    State(Phase),
    Waiting,
    InvalidFrame,
    Stopped,
    Failure {
        stage: String,
        os_error: Option<i32>,
        detail: String,
    },
}

impl Message {
    fn failure(stage: &str, error: io::Error) -> Self {
        Self::Failure {
            stage: stage.into(),
            os_error: error.raw_os_error(),
            detail: error.to_string(),
        }
    }
}

pub(crate) fn serve(
    game_pid: u32,
    camera: Option<CameraConfig>,
    mut send: impl FnMut(&Message) -> io::Result<()>,
    mut control: impl FnMut() -> io::Result<Schedule>,
) -> io::Result<()> {
    let sampler = loop {
        let schedule = control()?;
        if schedule == Schedule::STOP {
            return send(&Message::Stopped);
        }
        match windows::discover() {
            Ok(Target::Game(pid)) if pid == game_pid => {}
            Ok(_) => return send(&Message::Stopped),
            Err(error) => return send(&Message::failure("discover_process", error)),
        }
        match Game::attach(game_pid) {
            Ok(Some(game)) => match Sampler::start(game_pid, game, schedule, camera) {
                Ok(sampler) => break sampler,
                Err(error) => return send(&Message::failure("start_sampler", error)),
            },
            Ok(None) => send(&Message::Waiting)?,
            Err(failure) => return send(&Message::failure(failure.stage, failure.error)),
        }
        thread::park_timeout(crate::protocol::interval(schedule.hz));
    };
    loop {
        sampler.configure(control()?);
        match sampler.next() {
            Ok(Some(message)) => {
                send(&message)?;
                if matches!(message, Message::Stopped) {
                    return Ok(());
                }
            }
            Ok(None) => thread::park_timeout(sampling::CONTROL_POLL),
            Err(error) => return send(&Message::failure("sample_frame", error)),
        }
    }
}

/// A failed placement recheck follows the validated counters in observation order.
/// Both transports must deliver the gap even if the next frame is already estimated.
/// A skipped read sends nothing: it is neither an observation nor a failure.
pub(crate) fn classify(
    snapshot: io::Result<Snapshot>,
) -> io::Result<impl Iterator<Item = Message>> {
    let mut after = None;
    let first = match snapshot {
        Ok(Snapshot::Skipped) => None,
        Ok(Snapshot::Waiting) => Some(Message::Waiting),
        Ok(Snapshot::State(phase)) => Some(Message::State(phase)),
        Ok(Snapshot::Live(frame)) => Some(Message::Frame(frame)),
        Ok(Snapshot::Interrupted(frame)) => {
            after = Some(Phase::Uncertain);
            Some(Message::Frame(frame))
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) || matches!(error.raw_os_error(), Some(299 | 487 | 998)) =>
        {
            Some(Message::InvalidFrame)
        }
        Err(error) => return Err(error),
    };
    Ok(first.into_iter().chain(after.map(Message::State)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_waiting_is_distinct_from_unstable_reads() {
        assert!(matches!(
            classify(Ok(Snapshot::Waiting)).unwrap().next(),
            Some(Message::Waiting)
        ));
        assert!(classify(Ok(Snapshot::Skipped)).unwrap().next().is_none());
        for phase in [
            Phase::Preparing,
            Phase::Starting,
            Phase::Spectating,
            Phase::Uncertain,
            Phase::Paused,
            Phase::Waiting,
            Phase::Restarting,
            Phase::Settling,
        ] {
            assert!(matches!(
                classify(Ok(Snapshot::State(phase))).unwrap().next(),
                Some(Message::State(state)) if state == phase
            ));
        }
        for error in [
            io::ErrorKind::InvalidData.into(),
            io::ErrorKind::UnexpectedEof.into(),
            io::Error::from_raw_os_error(299),
            io::Error::from_raw_os_error(487),
            io::Error::from_raw_os_error(998),
        ] {
            assert!(matches!(
                classify(Err(error)).unwrap().next(),
                Some(Message::InvalidFrame)
            ));
        }
    }

    #[test]
    fn fatal_read_error_keeps_its_status() {
        let error = classify(Err(io::Error::from_raw_os_error(5)))
            .err()
            .unwrap();
        assert!(matches!(
            Message::failure("sample", error),
            Message::Failure { stage, os_error: Some(5), .. } if stage == "sample"
        ));
        let error = classify(Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported layout",
        )))
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
}
