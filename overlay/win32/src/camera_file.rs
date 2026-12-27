//! Cross-boundary file-backed 60 Hz camera shared-memory host (`ADC3`).
//!
//! Mirrors `arknights-instance-collector/src/camera_file.rs` so a native Linux x86_64 ELF
//! collector (`mmap(MAP_SHARED)`) can stream 60 Hz verified `CameraPose` updates directly to
//! `arknights-damage-overlay.exe` running inside Wine/Proton (`CreateFileMappingW(file_handle)`),
//! sharing UTC `UNIX_EPOCH` milliseconds with zero `wineserver` RPCs on the hot path.
use crate::protocol::{CameraKey, CameraPose, DEFAULT_CAMERA_HZ, MAX_HZ};
use std::{
    sync::atomic::{
        AtomicU32, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
        fence,
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub const SIGNATURE: u32 = u32::from_le_bytes(*b"ADC3");
const HIDDEN: u32 = 0;
const VERIFIED_WITHOUT_POSE: u32 = 1;
const WITH_POSE: u32 = 2;

#[repr(C)]
pub struct Page {
    signature: AtomicU32,
    hz: AtomicU32,
    // Overlay-owned. Even epochs enable reads, odd epochs suspend them.
    epoch: AtomicU64,
    sequence: AtomicU64,
    sampled_epoch: AtomicU64,
    stamp_ms: AtomicU64,
    stream_id: AtomicU64,
    round_marker: AtomicU64,
    board: AtomicU64,
    state: AtomicU32,
    pose: [AtomicU32; 8],
}

impl Page {
    fn write(&self, fill: impl FnOnce()) {
        for _ in 0..4 {
            let seq = self.sequence.load(Relaxed);
            if seq & 1 == 0
                && self
                    .sequence
                    .compare_exchange(seq, seq.wrapping_add(1), Acquire, Relaxed)
                    .is_ok()
            {
                fence(Release);
                fill();
                self.sequence.store(seq.wrapping_add(2), Release);
                return;
            }
            std::hint::spin_loop();
        }
    }

    fn read_latest(&self, key: CameraKey) -> Option<Option<CameraPose>> {
        let seq = self.sequence.load(Acquire);
        let epoch = self.epoch.load(Acquire);
        if seq & 1 != 0
            || epoch & 1 != 0
            || epoch != self.sampled_epoch.load(Relaxed)
            || key.stream_id == 0
            || key.round_marker == 0
            || key.board == 0
            || self.stream_id.load(Relaxed) != key.stream_id
            || self.round_marker.load(Relaxed) != key.round_marker
            || self.board.load(Relaxed) != key.board
        {
            return None;
        }
        let pose = match self.state.load(Relaxed) {
            VERIFIED_WITHOUT_POSE => None,
            WITH_POSE => {
                let [x, y, z, qx, qy, qz, qw, vertical_fov] = self
                    .pose
                    .each_ref()
                    .map(|word| f32::from_bits(word.load(Relaxed)));
                let pose = CameraPose {
                    position: [x, y, z],
                    rotation: [qx, qy, qz, qw],
                    vertical_fov,
                };
                if !pose.valid() {
                    return None;
                }
                Some(pose)
            }
            _ => return None,
        };
        let stamp = self.stamp_ms.load(Relaxed);
        let hz = valid_hz(self.hz.load(Relaxed));
        if unix_ms().abs_diff(stamp) > (3_000 / u64::from(hz)).max(250) {
            return None;
        }
        fence(Acquire);
        (self.sequence.load(Relaxed) == seq).then_some(pose)
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn valid_hz(hz: u32) -> u32 {
    if (1..=MAX_HZ).contains(&hz) {
        hz
    } else {
        DEFAULT_CAMERA_HZ
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::{
        io,
        os::windows::{
            ffi::OsStrExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        path::Path,
        ptr::{NonNull, null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READWRITE, UnmapViewOfFile,
        },
    };

    pub struct FileCameraHost {
        _file: OwnedHandle,
        _mapping: OwnedHandle,
        view: NonNull<Page>,
    }

    impl Drop for FileCameraHost {
        fn drop(&mut self) {
            // SAFETY: `view` was returned by MapViewOfFile for this mapping.
            unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.view.as_ptr().cast(),
                });
            }
        }
    }

    impl FileCameraHost {
        pub fn open(path: &Path, hz: u32) -> io::Result<Self> {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: `wide` is NUL-terminated UTF-16; returned handle is owned.
            let file = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            };
            if file == INVALID_HANDLE_VALUE || file.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: valid owned handle from CreateFileW.
            let file = unsafe { OwnedHandle::from_raw_handle(file) };
            // SAFETY: anonymous file-backed mapping covering `size_of::<Page>()`.
            let mapping = unsafe {
                CreateFileMappingW(
                    file.as_raw_handle(),
                    null(),
                    PAGE_READWRITE,
                    0,
                    size_of::<Page>() as u32,
                    null(),
                )
            };
            if mapping.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: valid owned handle from CreateFileMappingW.
            let mapping = unsafe { OwnedHandle::from_raw_handle(mapping) };
            // SAFETY: maps `size_of::<Page>()` from offset 0.
            let view = unsafe {
                MapViewOfFile(
                    mapping.as_raw_handle(),
                    FILE_MAP_ALL_ACCESS,
                    0,
                    0,
                    size_of::<Page>(),
                )
            };
            let Some(view) = NonNull::new(view.Value.cast::<Page>()) else {
                return Err(io::Error::last_os_error());
            };
            let host = Self {
                _file: file,
                _mapping: mapping,
                view,
            };
            if host.page().signature.load(Acquire) != SIGNATURE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid ADC3 camera file signature",
                ));
            }
            host.set_hz(hz);
            Ok(host)
        }

        pub(super) fn page(&self) -> &Page {
            // SAFETY: view is mapped and aligned for `Page` for the lifetime of `self`.
            unsafe { self.view.as_ref() }
        }

        pub fn set_hz(&self, hz: u32) {
            self.page().hz.store(valid_hz(hz), Relaxed);
        }

        pub fn set_enabled(&self, enabled: bool) {
            let page = self.page();
            let epoch = page.epoch.load(Relaxed);
            if (epoch & 1 == 0) != enabled {
                page.epoch.store(epoch.wrapping_add(1), Release);
                self.invalidate();
            }
        }

        pub fn invalidate(&self) {
            self.page().write(|| self.page().state.store(HIDDEN, Relaxed));
        }

        pub fn latest(&self, key: CameraKey) -> Option<Option<CameraPose>> {
            self.page().read_latest(key)
        }
    }
}

#[cfg(windows)]
pub use win::FileCameraHost;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_round_trips_verified_pose_and_respects_epoch() {
        let page = Page {
            signature: AtomicU32::new(SIGNATURE),
            hz: AtomicU32::new(60),
            epoch: AtomicU64::new(0),
            sequence: AtomicU64::new(0),
            sampled_epoch: AtomicU64::new(0),
            stamp_ms: AtomicU64::new(0),
            stream_id: AtomicU64::new(0),
            round_marker: AtomicU64::new(0),
            board: AtomicU64::new(0),
            state: AtomicU32::new(HIDDEN),
            pose: std::array::from_fn(|_| AtomicU32::new(0)),
        };
        let key = CameraKey {
            stream_id: 1,
            round_marker: 4,
            board: 0xabcd,
        };
        let pose = CameraPose {
            position: [1.0, 2.0, -8.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            vertical_fov: 40.0,
        };
        page.write(|| {
            page.sampled_epoch.store(0, Relaxed);
            page.stamp_ms.store(unix_ms(), Relaxed);
            page.stream_id.store(key.stream_id, Relaxed);
            page.round_marker.store(key.round_marker, Relaxed);
            page.board.store(key.board, Relaxed);
            let vals = pose
                .position
                .into_iter()
                .chain(pose.rotation)
                .chain([pose.vertical_fov]);
            for (w, v) in page.pose.iter().zip(vals) {
                w.store(v.to_bits(), Relaxed);
            }
            page.state.store(WITH_POSE, Relaxed);
        });
        assert_eq!(page.read_latest(key), Some(Some(pose)));
        page.epoch.store(1, Release);
        assert_eq!(page.read_latest(key), None);
    }

    #[cfg(windows)]
    #[test]
    fn file_camera_host_maps_existing_adc3_file_and_reads_live_updates() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("adc3-win-test-{}.bin", std::process::id()));
        {
            let mut file = std::fs::File::create(&path).unwrap();
            let mut raw = vec![0u8; size_of::<Page>()];
            raw[0..4].copy_from_slice(&SIGNATURE.to_le_bytes());
            raw[4..8].copy_from_slice(&60u32.to_le_bytes());
            file.write_all(&raw).unwrap();
            file.flush().unwrap();
        }
        let host = FileCameraHost::open(&path, 60).unwrap();
        let writer = FileCameraHost::open(&path, 60).unwrap();
        let key = CameraKey {
            stream_id: 1,
            round_marker: 3,
            board: 0x1234_5678,
        };
        let pose = CameraPose {
            position: [2.0, -3.0, -10.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            vertical_fov: 40.0,
        };
        writer.page().write(|| {
            writer.page().sampled_epoch.store(0, Relaxed);
            writer.page().stamp_ms.store(unix_ms(), Relaxed);
            writer.page().stream_id.store(key.stream_id, Relaxed);
            writer.page().round_marker.store(key.round_marker, Relaxed);
            writer.page().board.store(key.board, Relaxed);
            let vals = pose
                .position
                .into_iter()
                .chain(pose.rotation)
                .chain([pose.vertical_fov]);
            for (w, v) in writer.page().pose.iter().zip(vals) {
                w.store(v.to_bits(), Relaxed);
            }
            writer.page().state.store(WITH_POSE, Relaxed);
        });
        assert_eq!(host.latest(key), Some(Some(pose)));
        drop(writer);
        drop(host);
        let _ = std::fs::remove_file(&path);
    }
}
