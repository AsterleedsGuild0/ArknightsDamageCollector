//! One statistics producer per verified game, plus a latest-only camera reader for the overlay.
//! The consumer owns stream sequencing and all output. No game read runs under the target lock.
use crate::{
    battle::{self, Decoder},
    camera_link::Link,
    protocol::{self, CameraKey, CameraPose},
    windows::{self, Game, Target},
    worker::{self, Message},
};
use std::{
    io,
    os::windows::io::{AsRawHandle, OwnedHandle},
    ptr::null,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::{INFINITE, SetWaitableTimer, WaitForSingleObject};

pub(crate) const BATCH: usize = 8;
/// While attached, the game's exit is checked through its handle at every read; a second
/// client, which only a process snapshot reveals, is looked for this often.
const DISCOVERY: Duration = Duration::from_secs(1);
/// How long a failed read waits for the game to report its exit before the failure is fatal.
const EXIT_GRACE: Duration = Duration::from_secs(3);
const EXIT_POLL: Duration = Duration::from_millis(50);
// Bound the response time to a new frequency or Stop, even at one sample per second.
pub(crate) const CONTROL_POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CameraConfig {
    pub token: [u8; 16],
    pub stream_id: u64,
}

struct Clock {
    timer: Option<OwnedHandle>,
    deadline: Instant,
    hz: u32,
}

impl Clock {
    fn new() -> Self {
        Self {
            timer: protocol::frame_timer(),
            deadline: Instant::now(),
            hz: 0,
        }
    }

    fn due(&mut self, hz: u32) -> bool {
        let now = Instant::now();
        if self.hz != hz {
            self.hz = hz;
            self.deadline = now;
        }
        if now >= self.deadline {
            return true;
        }
        let wait = (self.deadline - now).min(CONTROL_POLL);
        if let Some(timer) = &self.timer {
            let due = -(wait.as_nanos().div_ceil(100) as i64);
            // SAFETY: The timer is private to this thread, the due time lives through the
            // call and no completion callback is registered.
            unsafe {
                if SetWaitableTimer(timer.as_raw_handle(), &due, 0, None, null(), 0) != 0 {
                    WaitForSingleObject(timer.as_raw_handle(), INFINITE);
                    return false;
                }
            }
        }
        thread::park_timeout(wait);
        false
    }

    fn advance(&mut self) {
        self.deadline =
            protocol::next_tick(self.deadline, protocol::interval(self.hz), Instant::now());
    }
}

struct Watch<T> {
    target: Option<Arc<T>>,
    revision: u64,
    closed: bool,
}

struct CameraReader<T> {
    state: Arc<Mutex<Watch<T>>>,
    link: Arc<Link>,
    thread: Option<JoinHandle<()>>,
}

impl<T: Send + Sync + 'static> CameraReader<T> {
    fn start(
        link: Link,
        read: impl Fn(&T) -> io::Result<(CameraKey, Option<CameraPose>)> + Send + 'static,
    ) -> io::Result<Self> {
        let state = Arc::new(Mutex::new(Watch {
            target: None,
            revision: 0,
            closed: false,
        }));
        let link = Arc::new(link);
        let watch = Arc::clone(&state);
        let output = Arc::clone(&link);
        let thread = thread::Builder::new()
            .name("camera".into())
            .spawn(move || {
                let mut clock = Clock::new();
                let mut active = None;
                loop {
                    let (target, revision) = {
                        let state = watch.lock().unwrap();
                        if state.closed {
                            return;
                        }
                        (state.target.clone(), state.revision)
                    };
                    let Some(target) = target else {
                        thread::park();
                        continue;
                    };
                    let Some(epoch) = output.enabled_epoch() else {
                        // The UI owns the switch in a different process. No target
                        // discovery or game reads while labels are disabled.
                        thread::park_timeout(Duration::from_millis(50));
                        continue;
                    };
                    if active != Some((revision, epoch)) {
                        active = Some((revision, epoch));
                        clock.deadline = Instant::now();
                    }
                    if !clock.due(output.hz()) {
                        continue;
                    }
                    let pose = read(&target);
                    // A switch away and back to an identical board also retires an in-flight read.
                    let state = watch.lock().unwrap();
                    if !state.closed && state.revision == revision {
                        match pose {
                            Ok((key, pose)) => output.publish(epoch, key, pose),
                            // Like a missed tick: the last pose expires on its own.
                            Err(error) if battle::torn(&error) => {}
                            Err(_) => output.invalidate(),
                        }
                    }
                    drop(state);
                    clock.advance();
                }
            })?;
        Ok(Self {
            state,
            link,
            thread: Some(thread),
        })
    }

    fn follow(&self, target: Option<Arc<T>>) {
        let mut state = self.state.lock().unwrap();
        if state.target.as_ref().map(Arc::as_ptr) != target.as_ref().map(Arc::as_ptr) {
            state.target = target;
            state.revision += 1;
            self.link.invalidate();
            self.thread.as_ref().unwrap().thread().unpark();
        }
    }
}

impl<T> Drop for CameraReader<T> {
    fn drop(&mut self) {
        self.state.lock().unwrap().closed = true;
        self.link.invalidate();
        let handle = self.thread.take().unwrap();
        handle.thread().unpark();
        let _ = handle.join();
    }
}

/// One atomic control word both locally and over the authenticated worker pipe.
/// Rates occupy the low seven bits (1..=100); 0xff remains the stop command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Schedule {
    pub hz: u32,
    pub recording: bool,
}

impl Schedule {
    pub const STOP: Self = Self {
        hz: 0,
        recording: false,
    };

    pub fn encode(self) -> u8 {
        if self.hz == 0 {
            protocol::STOP
        } else {
            self.hz as u8 | (u8::from(self.recording) << 7)
        }
    }

    pub fn decode(command: u8) -> Option<Self> {
        if command == protocol::STOP {
            return Some(Self::STOP);
        }
        let hz = u32::from(command & 0x7f);
        (1..=protocol::MAX_HZ).contains(&hz).then_some(Self {
            hz,
            recording: command & 0x80 != 0,
        })
    }
}

pub(crate) struct Sampler {
    receiver: Option<Receiver<io::Result<Message>>>,
    control: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl Sampler {
    pub fn start(
        pid: u32,
        game: Game,
        schedule: Schedule,
        camera: Option<CameraConfig>,
    ) -> io::Result<Self> {
        let game = Arc::new(game);
        let camera = if let Some(config) = camera {
            let reader = Arc::clone(&game);
            Some(CameraReader::start(
                Link::open(config.token)?,
                move |target: &crate::battle::CameraTarget| {
                    if !reader.running()? {
                        return Err(io::ErrorKind::NotConnected.into());
                    }
                    let key = CameraKey {
                        stream_id: config.stream_id,
                        round_marker: target.round_marker(),
                        board: target.board_key(),
                    };
                    Ok((key, target.read(&*reader, reader.image())?))
                },
            )?)
        } else {
            None
        };
        let mut decoder = Decoder::default();
        let mut discovered = Instant::now();
        Self::spawn(schedule, move || {
            if discovered.elapsed() >= DISCOVERY {
                match windows::discover() {
                    Ok(Target::Game(current)) if current == pid => discovered = Instant::now(),
                    Ok(_) => return Ok(None),
                    Err(error) => return Err(crate::stage("discover_process", error)),
                }
            }
            if !game
                .running()
                .map_err(|error| crate::stage("discover_process", error))?
            {
                return Ok(None);
            }
            let mut sample = || {
                if let Some(camera) = &camera {
                    let result = decoder.sample_stats(&*game, game.image());
                    camera.follow(decoder.camera_target());
                    result
                } else {
                    decoder.sample(&*game, game.image())
                }
            };
            // A torn read ended at a change the game just made, usually a tick of the battle
            // clock: reading again at once has almost the whole tick to itself, instead of
            // losing this poll.
            let snapshot = match sample() {
                Ok(crate::battle::Snapshot::Skipped) => sample(),
                snapshot => snapshot,
            };
            match worker::classify(snapshot) {
                // Reads of an exiting game fail (access denied under Wine) before its exit
                // code is set: such a failure is the game leaving, not a fault of the reader.
                Err(error) if Self::exited(&game) => {
                    drop(error);
                    Ok(None)
                }
                result => result.map(Some),
            }
        })
    }

    /// Whether the game exits within `EXIT_GRACE`, polled through the read handle.
    fn exited(game: &Game) -> bool {
        let deadline = Instant::now() + EXIT_GRACE;
        loop {
            if !matches!(game.running(), Ok(true)) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(EXIT_POLL);
        }
    }

    pub(super) fn spawn<I: Iterator<Item = Message>>(
        schedule: Schedule,
        mut sample: impl FnMut() -> io::Result<Option<I>> + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(BATCH);
        let control = Arc::new(AtomicU8::new(schedule.encode()));
        let setting = Arc::clone(&control);
        let consumer = thread::current();
        let thread = thread::Builder::new()
            .name("battle-stats".into())
            .spawn(move || {
                let send = |result| {
                    let sent = tx.send(result).is_ok();
                    consumer.unpark();
                    sent
                };
                let mut clock = Clock::new();
                let mut recording = None;
                loop {
                    let schedule = Schedule::decode(setting.load(Ordering::Acquire)).unwrap();
                    if schedule == Schedule::STOP {
                        break;
                    }
                    // The marker follows every result of the preceding sample, even if
                    // a bounded send or a pipe write stalled. Recheck after sending it.
                    if recording != Some(schedule.recording) {
                        if !send(Ok(Message::Recording(schedule.recording))) {
                            return;
                        }
                        recording = Some(schedule.recording);
                        continue;
                    }
                    if !clock.due(schedule.hz) {
                        continue;
                    }
                    match sample() {
                        Ok(Some(mut messages)) => {
                            if !messages.all(|message| send(Ok(message))) {
                                return;
                            }
                        }
                        Ok(None) => break,
                        Err(error) => {
                            send(Err(error));
                            return;
                        }
                    }
                    clock.advance();
                }
                drop(sample);
                send(Ok(Message::Stopped));
            })?;
        Ok(Self {
            receiver: Some(rx),
            control,
            thread: Some(thread),
        })
    }

    pub fn configure(&self, schedule: Schedule) {
        let command = schedule.encode();
        if self.control.swap(command, Ordering::AcqRel) != command {
            self.thread.as_ref().unwrap().thread().unpark();
        }
    }

    #[cfg(test)]
    pub(super) fn receive(&self) -> io::Result<Message> {
        self.receiver
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
    }

    pub fn next(&self) -> io::Result<Option<Message>> {
        match self.receiver.as_ref().unwrap().try_recv() {
            Ok(result) => result.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other("statistics worker disconnected"))
            }
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.configure(Schedule::STOP);
        // Free a producer blocked on a full queue before waiting for its camera and game handle.
        drop(self.receiver.take());
        let _ = self.thread.take().unwrap().join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Phase;

    const TIMEOUT: Duration = Duration::from_secs(3);

    fn key() -> CameraKey {
        CameraKey {
            stream_id: 9,
            round_marker: 3,
            board: 7,
        }
    }

    fn pose(x: f32) -> CameraPose {
        CameraPose {
            position: [x, 0., 0.],
            rotation: [0., 0., 0., 1.],
            vertical_fov: 45.,
        }
    }

    #[test]
    fn full_statistics_queue_neither_stalls_poses_nor_drops_the_last_transition() -> io::Result<()>
    {
        let (full, blocked) = mpsc::channel();
        let mut batch = Some((0..=BATCH).map(move |index| {
            if index == BATCH {
                full.send(()).unwrap();
                Message::State(Phase::Settling)
            } else {
                Message::Waiting
            }
        }));
        let sampler = Sampler::spawn(
            Schedule {
                hz: 50,
                recording: false,
            },
            move || Ok(batch.take()),
        )?;
        assert!(matches!(sampler.receive()?, Message::Recording(false)));
        blocked.recv_timeout(TIMEOUT).unwrap();

        let (token, view) = Link::create(60)?;
        let (report, seen) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let camera = CameraReader::start(Link::open(token)?, move |key| {
            // Hold the next read until the test has inspected the completed publication.
            report.send(()).unwrap();
            gate.recv_timeout(TIMEOUT).map_err(io::Error::other)?;
            Ok((*key, Some(pose(12.))))
        })?;
        camera.follow(Some(Arc::new(key())));
        seen.recv_timeout(TIMEOUT).unwrap();
        resume.send(()).unwrap();
        seen.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(view.latest(key()), Some(Some(pose(12.))));
        camera.follow(None);
        resume.send(()).unwrap();
        drop(camera);
        assert_eq!(view.latest(key()), None);

        sampler.configure(Schedule::STOP);
        for _ in 0..BATCH {
            assert!(matches!(sampler.receive()?, Message::Waiting));
        }
        assert!(matches!(
            sampler.receive()?,
            Message::State(Phase::Settling)
        ));
        assert!(matches!(sampler.receive()?, Message::Stopped));
        Ok(())
    }

    #[test]
    fn labels_gate_reads_and_retire_poses_even_across_a_fast_toggle() -> io::Result<()> {
        let (token, view) = Link::create(60)?;
        view.set_enabled(false);
        let (started, probes) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let camera = CameraReader::start(Link::open(token)?, move |key| {
            started.send(()).unwrap();
            let x = gate.recv_timeout(TIMEOUT).map_err(io::Error::other)?;
            Ok((*key, Some(pose(x))))
        })?;
        camera.follow(Some(Arc::new(key())));
        assert!(matches!(
            probes.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        view.set_enabled(true);
        probes.recv_timeout(TIMEOUT).unwrap();
        resume.send(1.).unwrap();
        probes.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(view.latest(key()), Some(Some(pose(1.))));
        view.set_enabled(false);
        view.set_enabled(true);
        assert_eq!(view.latest(key()), None);
        resume.send(2.).unwrap();
        probes.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(view.latest(key()), None);
        resume.send(3.).unwrap();
        probes.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(view.latest(key()), Some(Some(pose(3.))));
        camera.follow(None);
        resume.send(4.).unwrap();
        Ok(())
    }

    #[test]
    fn returning_to_the_same_board_discards_the_in_flight_pose() -> io::Result<()> {
        let (token, view) = Link::create(60)?;
        let (started, probes) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let camera = CameraReader::start(Link::open(token)?, move |key| {
            started.send(()).unwrap();
            let x = gate.recv_timeout(TIMEOUT).map_err(io::Error::other)?;
            Ok((*key, Some(pose(x))))
        })?;
        let target = Arc::new(key());
        camera.follow(Some(Arc::clone(&target)));
        probes.recv_timeout(TIMEOUT).unwrap();
        camera.follow(None);
        camera.follow(Some(target));
        resume.send(1.).unwrap();
        probes.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(view.latest(key()), None);
        resume.send(2.).unwrap();
        probes.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(view.latest(key()), Some(Some(pose(2.))));
        camera.follow(None);
        resume.send(3.).unwrap();
        drop(camera);
        assert_eq!(view.latest(key()), None);
        Ok(())
    }

    #[test]
    fn a_torn_camera_read_keeps_the_last_pose_but_a_failed_one_hides_it() -> io::Result<()> {
        let (token, view) = Link::create(60)?;
        let (started, probes) = mpsc::channel();
        let (resume, gate) = mpsc::channel::<io::Result<f32>>();
        let camera = CameraReader::start(Link::open(token)?, move |key| {
            started.send(()).unwrap();
            let x = gate.recv_timeout(TIMEOUT).map_err(io::Error::other)??;
            Ok((*key, Some(pose(x))))
        })?;
        camera.follow(Some(Arc::new(key())));
        probes.recv_timeout(TIMEOUT).unwrap();
        for (result, expected) in [
            (Ok(1.), Some(Some(pose(1.)))),
            (
                Err(io::Error::new(io::ErrorKind::Interrupted, "list changed")),
                Some(Some(pose(1.))),
            ),
            (Err(io::ErrorKind::InvalidData.into()), None),
        ] {
            resume.send(result).unwrap();
            // The next read starts only after this result was applied.
            probes.recv_timeout(TIMEOUT).unwrap();
            assert_eq!(view.latest(key()), expected);
        }
        camera.follow(None);
        resume.send(Ok(2.)).unwrap();
        drop(camera);
        Ok(())
    }

    #[test]
    fn cancelling_a_blocked_producer_releases_its_reader() -> io::Result<()> {
        let (sent, full) = mpsc::channel();
        let (done, closed) = mpsc::channel();
        let mut batch = Some((0..=BATCH).map(move |index| {
            if index == BATCH {
                sent.send(()).unwrap();
            }
            Message::Waiting
        }));
        let sampler = Sampler::spawn(
            Schedule {
                hz: 50,
                recording: false,
            },
            move || Ok(batch.take()),
        )?;
        assert!(matches!(sampler.receive()?, Message::Recording(false)));
        full.recv_timeout(TIMEOUT).unwrap();
        thread::spawn(move || {
            drop(sampler);
            done.send(()).unwrap();
        });
        closed.recv_timeout(TIMEOUT).unwrap();
        Ok(())
    }
}
