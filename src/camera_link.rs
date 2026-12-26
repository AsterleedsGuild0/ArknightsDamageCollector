//! Latest camera observation and its independent rate control, shared by the two Windows binaries.
use crate::protocol::{CameraKey, CameraPose, DEFAULT_CAMERA_HZ, MAX_HZ};
use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{NonNull, null_mut},
    sync::atomic::{
        AtomicU32, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
        fence,
    },
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
            RtlNtStatusToDosError, SetLastError,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
            SECURITY_ATTRIBUTES,
        },
        System::{
            Memory::{
                CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
                OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
            },
            SystemInformation::GetTickCount64,
        },
    },
    core::w,
};

pub const ENV: &str = "ARKNIGHTS_DAMAGE_CAMERA_LINK";
const SIGNATURE: u32 = u32::from_le_bytes(*b"ADC2");
const HIDDEN: u32 = 0;
const VERIFIED_WITHOUT_POSE: u32 = 1;
const WITH_POSE: u32 = 2;

#[repr(C)]
struct Page {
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
    pose: [AtomicU32; 8], // position, xyzw rotation, vertical FOV (IEEE 754 bits)
}

impl Page {
    fn write(&self, fill: impl FnOnce()) {
        // A previous elevated session can still be tearing down. Never overlap writers or
        // wait for one (a dead writer leaves an odd sequence, which always hides the head).
        for _ in 0..4 {
            let seq = self.sequence.load(Relaxed);
            if seq & 1 == 0
                && self
                    .sequence
                    .compare_exchange(seq, seq.wrapping_add(1), Acquire, Relaxed)
                    .is_ok()
            {
                // A reader observing any new payload word must also see our odd sequence or later.
                // Its acquire fence pairs with this release fence through that word.
                fence(Release);
                fill();
                self.sequence.store(seq.wrapping_add(2), Release);
                return;
            }
            std::hint::spin_loop();
        }
    }
}

pub struct Link {
    page: NonNull<Page>,
    _mapping: OwnedHandle, // Keep the named object open for children attaching later.
}

// SAFETY: The Win32 view is process-wide and stays mapped until this Link is dropped.
unsafe impl Send for Link {}
// SAFETY: All fields accessed through any view of this page are fixed-width native atomics.
unsafe impl Sync for Link {}

impl Drop for Link {
    fn drop(&mut self) {
        // SAFETY: This is exactly the successful MapViewOfFile address owned by this Link.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.page.as_ptr().cast(),
            })
        };
    }
}

impl Link {
    pub fn create(hz: u32) -> io::Result<([u8; 16], Self)> {
        let mut token = [0; 16];
        // SAFETY: The system RNG takes a null algorithm handle and a writable 16-byte buffer.
        let status = unsafe {
            BCryptGenRandom(
                null_mut(),
                token.as_mut_ptr(),
                token.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            // SAFETY: This function converts the returned NTSTATUS without dereferencing anything.
            return Err(io::Error::from_raw_os_error(
                unsafe { RtlNtStatusToDosError(status) } as i32,
            ));
        }
        Ok((token, Self::create_named(token, hz)?))
    }

    fn create_named(token: [u8; 16], hz: u32) -> io::Result<Self> {
        let name = name(token);
        let security = Descriptor::private()?;
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.0,
            bInheritHandle: 0,
        };
        // SAFETY: INVALID_HANDLE_VALUE requests a zero-filled pagefile mapping. Name and security
        // live through the call. Capture the last error before any other Win32 operation.
        let (raw, error) = unsafe {
            SetLastError(0);
            let raw = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                &attrs,
                PAGE_READWRITE,
                0,
                size_of::<Page>() as u32,
                name.as_ptr(),
            );
            (raw, GetLastError())
        };
        let mapping = owned(raw)?;
        if error == ERROR_ALREADY_EXISTS {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let link = Self::map(mapping)?;
        link.set_hz(hz);
        link.page().signature.store(SIGNATURE, Release);
        Ok(link)
    }

    pub fn open(token: [u8; 16]) -> io::Result<Self> {
        let name = name(token);
        // SAFETY: The name is NUL-terminated. FILE_MAP_WRITE permits a read/write view, not
        // section resizing, execution, or security changes. Never inherit the returned handle.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_WRITE, 0, name.as_ptr()) };
        let link = Self::map(owned(handle)?)?;
        if link.page().signature.load(Acquire) != SIGNATURE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid camera link header",
            ));
        }
        Ok(link)
    }

    fn map(mapping: OwnedHandle) -> io::Result<Self> {
        // SAFETY: The owned mapping is live. Request exactly the fixed shared layout at offset 0.
        let view = unsafe {
            MapViewOfFile(
                mapping.as_raw_handle(),
                FILE_MAP_WRITE,
                0,
                0,
                size_of::<Page>(),
            )
        };
        let page = NonNull::new(view.Value.cast::<Page>()).ok_or_else(io::Error::last_os_error)?;
        Ok(Self {
            page,
            _mapping: mapping,
        })
    }

    fn page(&self) -> &Page {
        // SAFETY: MapViewOfFile returned a page-aligned view covering Page, kept alive by self.
        // Every bit pattern is valid for its atomic integers, including the OS's initial zeros.
        unsafe { self.page.as_ref() }
    }

    pub fn set_hz(&self, hz: u32) {
        self.page().hz.store(valid_hz(hz), Relaxed);
    }

    pub fn hz(&self) -> u32 {
        valid_hz(self.page().hz.load(Relaxed))
    }

    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled_epoch().is_some() != enabled {
            self.page().epoch.fetch_add(1, Release);
        }
    }

    pub fn enabled_epoch(&self) -> Option<u64> {
        let epoch = self.page().epoch.load(Acquire);
        (epoch & 1 == 0).then_some(epoch)
    }

    pub fn publish(&self, epoch: u64, key: CameraKey, pose: Option<CameraPose>) {
        let p = self.page();
        let stamp = tick();
        p.write(|| {
            p.sampled_epoch.store(epoch, Relaxed);
            p.stamp_ms.store(stamp, Relaxed);
            p.stream_id.store(key.stream_id, Relaxed);
            p.round_marker.store(key.round_marker, Relaxed);
            p.board.store(key.board, Relaxed);
            let state = if let Some(pose) = pose {
                let values = pose
                    .position
                    .into_iter()
                    .chain(pose.rotation)
                    .chain([pose.vertical_fov]);
                for (word, value) in p.pose.iter().zip(values) {
                    word.store(value.to_bits(), Relaxed);
                }
                WITH_POSE
            } else {
                VERIFIED_WITHOUT_POSE
            };
            p.state.store(state, Relaxed);
        });
    }

    pub fn invalidate(&self) {
        let p = self.page();
        p.write(|| p.state.store(HIDDEN, Relaxed));
    }

    /// None hides labels; Some(None) permits fixed calibration for this verified board only.
    pub fn latest(&self, key: CameraKey) -> Option<Option<CameraPose>> {
        self.latest_with_clock(key, tick)
    }

    fn latest_with_clock(
        &self,
        key: CameraKey,
        now: impl FnOnce() -> u64,
    ) -> Option<Option<CameraPose>> {
        let p = self.page();
        let seq = p.sequence.load(Acquire);
        if seq & 1 != 0
            || self.enabled_epoch()? != p.sampled_epoch.load(Relaxed)
            || key.stream_id == 0
            || key.round_marker == 0
            || key.board == 0
            || p.stream_id.load(Relaxed) != key.stream_id
            || p.round_marker.load(Relaxed) != key.round_marker
            || p.board.load(Relaxed) != key.board
        {
            return None;
        }
        let pose = match p.state.load(Relaxed) {
            VERIFIED_WITHOUT_POSE => None,
            WITH_POSE => {
                let [x, y, z, qx, qy, qz, qw, vertical_fov] = p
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
        let stamp = p.stamp_ms.load(Relaxed);
        if now().checked_sub(stamp)? > (3_000 / u64::from(self.hz())).max(250) {
            return None;
        }
        fence(Acquire);
        (p.sequence.load(Relaxed) == seq).then_some(pose)
    }
}

fn valid_hz(hz: u32) -> u32 {
    if (1..=MAX_HZ).contains(&hz) {
        hz
    } else {
        DEFAULT_CAMERA_HZ
    }
}

fn tick() -> u64 {
    // SAFETY: Process-independent monotonic Win32 uptime, with no pointer arguments.
    unsafe { GetTickCount64() }
}

fn hex(token: [u8; 16]) -> impl Iterator<Item = u8> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    token
        .into_iter()
        .flat_map(|b| [HEX[(b >> 4) as usize], HEX[(b & 15) as usize]])
}

pub fn encode(token: [u8; 16]) -> String {
    hex(token).map(char::from).collect()
}

pub fn decode(s: &str) -> io::Result<[u8; 16]> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid camera link token");
    if s.len() != 32 {
        return Err(invalid());
    }
    let digit = |b| match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(invalid()),
    };
    let mut token = [0; 16];
    for (byte, pair) in token.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Ok(token)
}

fn name(token: [u8; 16]) -> Vec<u16> {
    r"Local\ArknightsDamageCollector.Camera."
        .bytes()
        .chain(hex(token))
        .chain([0])
        .map(u16::from)
        .collect()
}

fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Both section APIs return a new CloseHandle-owned handle on success, NULL on error.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

struct Descriptor(*mut c_void);

impl Descriptor {
    fn private() -> io::Result<Self> {
        let mut descriptor = null_mut();
        // Protected DACL: owner, and an administrator answering an alternate-account UAC prompt.
        // 0x2 is FILE_MAP_WRITE, the only section right needed to open this read/write view.
        // SAFETY: The static SDDL is NUL-terminated; the allocated output is owned by Descriptor.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;GA;;;OW)(A;;0x00000002;;;BA)"),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: The descriptor was allocated by the Win32 conversion and is freed exactly once.
        unsafe { LocalFree(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: CameraKey = CameraKey {
        stream_id: 1,
        round_marker: 2,
        board: 3,
    };

    fn pose(x: f32) -> CameraPose {
        CameraPose {
            position: [x, -2.5, 8.0],
            rotation: [0.0, 0.6, -0.8, 0.0],
            vertical_fov: 55.0,
        }
    }

    fn pair(hz: u32) -> (Link, Link) {
        let (token, owner) = Link::create(hz).unwrap();
        (owner, Link::open(decode(&encode(token)).unwrap()).unwrap())
    }

    #[test]
    fn replaces_poses_without_reusing_another_stream_round_or_board() {
        let (reader, writer) = pair(1);
        assert_eq!(reader.latest(KEY), None);
        writer.publish(0, KEY, Some(pose(1.0)));
        assert_eq!(reader.latest(KEY), Some(Some(pose(1.0))));
        writer.publish(0, KEY, Some(pose(2.0)));
        assert_eq!(reader.latest(KEY), Some(Some(pose(2.0))));
        for key in [
            CameraKey {
                stream_id: 9,
                ..KEY
            },
            CameraKey {
                round_marker: 9,
                ..KEY
            },
            CameraKey { board: 9, ..KEY },
        ] {
            assert_eq!(reader.latest(key), None);
        }
        writer.publish(0, KEY, None);
        assert_eq!(reader.latest(KEY), Some(None));
        writer.invalidate();
        assert_eq!(reader.latest(KEY), None);
    }

    #[test]
    fn shares_the_rate_and_rejects_expired_or_future_observations() {
        let (reader, writer) = pair(MAX_HZ);
        assert_eq!(writer.hz(), MAX_HZ);
        writer.publish(0, KEY, None);
        let stamp = writer.page().stamp_ms.load(Relaxed);
        let read_at = |now| reader.latest_with_clock(KEY, || now);
        assert_eq!(read_at(stamp + 250), Some(None));
        assert_eq!(read_at(stamp + 251), None);
        reader.set_hz(1);
        assert_eq!(writer.hz(), 1);
        assert_eq!(read_at(stamp + 3_000), Some(None));
        assert_eq!(read_at(stamp + 3_001), None);
        reader.set_hz(0);
        assert_eq!(writer.hz(), DEFAULT_CAMERA_HZ);
        reader.page().hz.store(MAX_HZ + 1, Relaxed);
        assert_eq!(writer.hz(), DEFAULT_CAMERA_HZ);
        writer.page().stamp_ms.store(100, Relaxed);
        assert_eq!(read_at(99), None);
    }

    #[test]
    fn rejects_changed_or_interrupted_writes_without_waiting() {
        let (reader, writer) = pair(1);
        writer.publish(0, KEY, Some(pose(1.0)));
        let stamp = writer.page().stamp_ms.load(Relaxed);
        assert_eq!(
            reader.latest_with_clock(KEY, || {
                writer.publish(0, KEY, Some(pose(2.0)));
                stamp
            }),
            None
        );
        assert_eq!(reader.latest(KEY), Some(Some(pose(2.0))));
        // Simulate another writer stopped halfway through filling the view.
        let p = writer.page();
        let odd = p.sequence.fetch_add(1, Relaxed) + 1;
        p.pose[0].store(99.0f32.to_bits(), Relaxed);
        reader.publish(0, KEY, None);
        reader.invalidate();
        assert_eq!(p.sequence.load(Relaxed), odd);
        assert_eq!(reader.latest(KEY), None);
    }

    #[test]
    fn malformed_data_never_enables_fixed_calibration() {
        let (reader, writer) = pair(1);
        writer.publish(0, KEY, Some(pose(f32::NAN)));
        assert_eq!(reader.latest(KEY), None);
        writer.page().state.store(77, Relaxed);
        assert_eq!(reader.latest(KEY), None);
        for key in [
            CameraKey {
                stream_id: 0,
                ..KEY
            },
            CameraKey {
                round_marker: 0,
                ..KEY
            },
            CameraKey { board: 0, ..KEY },
        ] {
            writer.publish(0, key, None);
            assert_eq!(reader.latest(key), None);
        }
    }

    #[test]
    fn refuses_existing_names_and_unknown_layouts_and_releases_the_mapping() {
        let (token, owner) = Link::create(5).unwrap();
        // Wine can deny the create request before reporting a collision: opening an
        // existing section for creation requests more rights than FILE_MAP_WRITE.
        let collision = Link::create_named(token, 20).err().unwrap();
        assert!(matches!(
            collision.kind(),
            io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
        ));
        let peer = Link::open(token).unwrap();
        assert_eq!(peer.hz(), 5);
        drop(owner);
        let next = Link::open(token).unwrap();
        peer.page().signature.store(0, Release);
        assert_eq!(
            Link::open(token).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        drop((peer, next));
        assert_eq!(
            Link::open(token).err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn accepts_only_exact_lowercase_hex_tokens() {
        let good = "0123456789abcdeffedcba9876543210";
        let token = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ];
        assert_eq!(encode(token), good);
        assert_eq!(decode(good).unwrap(), token);
        for bad in [
            "",
            &good[1..],
            "00112233445566778899aabbccddeefF",
            "00112233445566778899aabbccddeeé",
            "00112233445566778899aabbccddeeff0",
        ] {
            assert_eq!(decode(bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }
}
