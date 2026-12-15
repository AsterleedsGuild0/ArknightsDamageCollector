use std::{io, thread, time::Instant};

use serde::{Deserialize, Serialize};

use crate::{
    battle::{Decoder, Snapshot},
    protocol::{self, Phase},
    record::Frame,
    windows::{self, Game, Target},
};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Message {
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
    mut send: impl FnMut(&Message) -> io::Result<()>,
    mut rate: impl FnMut() -> io::Result<u32>,
) -> io::Result<()> {
    let mut game = None;
    let mut decoder = Decoder::default();
    loop {
        let started = Instant::now();
        let hz = rate()?;
        match windows::discover() {
            Ok(Target::Game(pid)) if pid == game_pid => {}
            Ok(_) => return send(&Message::Stopped),
            Err(error) => return send(&Message::failure("discover_process", error)),
        }

        if let Some(game) = &game {
            let messages = match sample(game, &mut decoder) {
                Ok(messages) => messages,
                Err(error) => return send(&Message::failure("sample_frame", error)),
            };
            for message in messages {
                send(&message)?;
            }
        } else {
            game = match Game::attach(game_pid) {
                Ok(game) => game,
                Err(failure) => return send(&Message::failure(failure.stage, failure.error)),
            };
            send(&Message::Waiting)?;
        }
        thread::sleep(protocol::interval(hz).saturating_sub(started.elapsed()));
    }
}

pub(crate) fn sample(
    game: &Game,
    decoder: &mut Decoder,
) -> io::Result<impl Iterator<Item = Message> + use<>> {
    classify(decoder.sample(game, game.image()))
}

/// A failed placement recheck follows the validated counters in observation order.
/// Both transports must deliver the gap even if the next frame is already estimated.
pub(crate) fn classify(
    snapshot: io::Result<Snapshot>,
) -> io::Result<impl Iterator<Item = Message>> {
    let mut after = None;
    let first = match snapshot {
        Ok(Snapshot::Waiting) => Message::Waiting,
        Ok(Snapshot::State(phase)) => Message::State(phase),
        Ok(Snapshot::Live(frame)) => Message::Frame(frame),
        Ok(Snapshot::Interrupted(frame)) => {
            after = Some(Phase::Uncertain);
            Message::Frame(frame)
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) || matches!(error.raw_os_error(), Some(299 | 487 | 998)) =>
        {
            Message::InvalidFrame
        }
        Err(error) => return Err(error),
    };
    Ok(std::iter::once(first).chain(after.map(Message::State)))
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
