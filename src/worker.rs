use std::{io, thread, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    battle::{Decoder, Snapshot},
    protocol::Phase,
    record::Frame,
    windows::{self, Game, Target},
};

const POLL_INTERVAL: Duration = Duration::from_millis(500);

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
) -> io::Result<()> {
    let mut game = None;
    let mut decoder = Decoder::default();
    loop {
        match windows::discover() {
            Ok(Target::Game(pid)) if pid == game_pid => {}
            Ok(_) => return send(&Message::Stopped),
            Err(error) => return send(&Message::failure("discover_process", error)),
        }

        let message = match &game {
            Some(game) => match sample(game, &mut decoder) {
                Ok(message) => message,
                Err(error) => return send(&Message::failure("sample_frame", error)),
            },
            None => {
                game = match Game::attach(game_pid) {
                    Ok(game) => game,
                    Err(failure) => return send(&Message::failure(failure.stage, failure.error)),
                };
                Message::Waiting
            }
        };
        send(&message)?;
        thread::sleep(POLL_INTERVAL);
    }
}

pub(crate) fn sample(game: &Game, decoder: &mut Decoder) -> io::Result<Message> {
    classify(decoder.sample(game, game.image()))
}

fn classify(snapshot: io::Result<Snapshot>) -> io::Result<Message> {
    match snapshot {
        Ok(Snapshot::Waiting) => Ok(Message::Waiting),
        Ok(Snapshot::State(phase)) => Ok(Message::State(phase)),
        Ok(Snapshot::Live(frame)) => Ok(Message::Frame(frame)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) || matches!(error.raw_os_error(), Some(299 | 487 | 998)) =>
        {
            Ok(Message::InvalidFrame)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_waiting_is_distinct_from_unstable_reads() {
        assert!(matches!(
            classify(Ok(Snapshot::Waiting)),
            Ok(Message::Waiting)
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
                classify(Ok(Snapshot::State(phase))),
                Ok(Message::State(state)) if state == phase
            ));
        }
        for error in [
            io::ErrorKind::InvalidData.into(),
            io::ErrorKind::UnexpectedEof.into(),
            io::Error::from_raw_os_error(299),
            io::Error::from_raw_os_error(487),
            io::Error::from_raw_os_error(998),
        ] {
            assert!(matches!(classify(Err(error)), Ok(Message::InvalidFrame)));
        }
    }

    #[test]
    fn fatal_read_error_keeps_its_status() {
        let error = classify(Err(io::Error::from_raw_os_error(5))).unwrap_err();
        assert!(matches!(
            Message::failure("sample", error),
            Message::Failure { stage, os_error: Some(5), .. } if stage == "sample"
        ));
        let error = classify(Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported layout",
        )))
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
}
