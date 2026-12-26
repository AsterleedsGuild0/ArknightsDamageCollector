use std::{
    ffi::{OsStr, OsString, c_void},
    io::{self, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_BROKEN_PIPE, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_DATA,
            ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, ERROR_PIPE_NOT_CONNECTED, GetLastError,
            HANDLE, INVALID_HANDLE_VALUE, LocalFree, RPC_E_CHANGED_MODE, RtlNtStatusToDosError,
            WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
            GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, SECURITY_ATTRIBUTES,
            TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation,
            TokenIntegrityLevel,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
            FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_ANONYMOUS,
            SECURITY_SQOS_PRESENT, SYNCHRONIZE, WriteFile,
        },
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
                GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_TYPE_BYTE, PeekNamedPipe,
            },
            Threading::{
                CreateEventW, GetCurrentProcess, GetCurrentProcessId, GetProcessId, OpenEventW,
                OpenProcess, OpenProcessToken, PROCESS_NAME_NATIVE,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetEvent,
                WaitForSingleObject,
            },
        },
        UI::{
            Shell::{
                SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
            },
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::w,
};

use crate::{
    sampling::{CameraConfig, Schedule},
    worker::Message,
};

pub(crate) const WORKER_FLAG: &str = "--uac-reader";
const TOKEN_BYTES: usize = 16;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PAYLOAD: usize = 64 * 1024;
const HEADER_SIZE: usize = size_of::<u32>();
const MAX_PACKET: usize = HEADER_SIZE + MAX_PAYLOAD;
const READ_CHUNK: usize = 8 * 1024;
const CLIENT_ACCESS: u32 = FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const CONTROL_PACKET: usize = HEADER_SIZE + 1;
const INIT_PACKET: usize = CONTROL_PACKET + size_of::<u64>() + TOKEN_BYTES;
/// `SECURITY_MANDATORY_MEDIUM_RID`, the integrity level of a normal user process.
const MEDIUM_INTEGRITY: u32 = 0x2000;

pub(crate) fn is_elevated() -> io::Result<bool> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = owned(token)?;
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(elevation.TokenIsElevated != 0)
}

/// Whether this process runs below medium integrity: its program file carries a Low integrity
/// label, usually inherited from its folder, or whatever started it runs at low integrity. Such a
/// process cannot list processes of higher integrity, so it would never find a game started as
/// administrator.
pub(crate) fn below_medium_integrity() -> io::Result<bool> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = owned(token)?;
    // A TOKEN_MANDATORY_LABEL and the label SID it points to, S-1-16-<level>: 28 bytes.
    let mut label = [0u64; 8];
    let mut returned = 0;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            label.as_mut_ptr().cast(),
            size_of_val(&label) as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetTokenInformation filled `label`, which is aligned for TOKEN_MANDATORY_LABEL, and
    // its SID pointer refers into the same buffer.
    let sid = unsafe { (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid };
    let count = unsafe { *GetSidSubAuthorityCount(sid) };
    if count == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "integrity label without a level",
        ));
    }
    let level = unsafe { *GetSidSubAuthority(sid, u32::from(count) - 1) };
    Ok(level < MEDIUM_INTEGRITY)
}

pub(crate) struct Session {
    pipe: OwnedHandle,
    pending: Option<Handshake>,
    input: Packets,
    sent: Option<Schedule>,
}

impl Session {
    pub(crate) fn launch(game_pid: u32, camera: Option<CameraConfig>) -> io::Result<Self> {
        let token = random_token()?;
        let pipe = create_pipe(&token)?;
        let ready = create_ready_event(&token)?;
        let process = launch_worker(&token, game_pid)?;
        Self::from_worker(pipe, ready, process, camera)
    }

    fn from_worker(
        pipe: OwnedHandle,
        ready: OwnedHandle,
        process: OwnedHandle,
        camera: Option<CameraConfig>,
    ) -> io::Result<Self> {
        let pid = unsafe { GetProcessId(process.as_raw_handle()) };
        if pid == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            pipe,
            pending: Some(Handshake {
                ready,
                process,
                pid,
                camera,
                started: Instant::now(),
            }),
            input: Packets::default(),
            sent: None,
        })
    }

    pub(crate) fn next(&mut self, schedule: Schedule) -> io::Result<Option<Message>> {
        if let Some(pending) = &self.pending {
            if schedule == Schedule::STOP {
                return Ok(Some(Message::Stopped));
            }
            if !pending.accept(&self.pipe, schedule)? {
                return Ok(None);
            }
            self.pending = None;
            self.sent = Some(schedule);
        }
        if self.sent != Some(schedule) {
            let command = schedule.encode();
            // The worker may already have queued its final frames and exited.
            if let Err(error) = write_command(&self.pipe, &[1, 0, 0, 0, command])
                && !matches!(error.raw_os_error(), Some(109 | 232 | 233))
            {
                return Err(error);
            }
            self.sent = Some(schedule);
        }
        // Once authenticated, only the pipe signals EOF: the process can exit while
        // there are still records queued in the pipe or in our parser.
        self.input.poll(&self.pipe)
    }
}

fn write_command(pipe: &OwnedHandle, bytes: &[u8]) -> io::Result<()> {
    let mut written = 0;
    // SAFETY: The authenticated server owns the pipe; the command stays live through WriteFile.
    if unsafe {
        WriteFile(
            pipe.as_raw_handle(),
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut written,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if written as usize != bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "incomplete worker command",
        ));
    }
    Ok(())
}

struct Handshake {
    camera: Option<CameraConfig>,
    ready: OwnedHandle,
    process: OwnedHandle,
    pid: u32,
    started: Instant,
}

impl Handshake {
    fn accept(&self, pipe: &OwnedHandle, schedule: Schedule) -> io::Result<bool> {
        if self.started.elapsed() >= HANDSHAKE_TIMEOUT {
            return Err(handshake_timeout());
        }
        // A PIPE_NOWAIT server reports ERROR_PIPE_CONNECTED on connection. TRUE
        // means the instance was made available to listen, not that a client arrived.
        if unsafe { ConnectNamedPipe(pipe.as_raw_handle(), null_mut()) } == 0 {
            match unsafe { GetLastError() } {
                ERROR_PIPE_CONNECTED => {
                    let mut pid = 0;
                    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if pid != self.pid {
                        return Err(permission_denied("unexpected elevated pipe client"));
                    }
                    // The random mapping token never appears on the elevated command line.
                    // A zero stream denotes standalone collection without an overlay.
                    let mut init = [0u8; INIT_PACKET];
                    init[..HEADER_SIZE]
                        .copy_from_slice(&((INIT_PACKET - HEADER_SIZE) as u32).to_le_bytes());
                    init[HEADER_SIZE] = schedule.encode();
                    if let Some(camera) = self.camera {
                        init[CONTROL_PACKET..CONTROL_PACKET + 8]
                            .copy_from_slice(&camera.stream_id.to_le_bytes());
                        init[CONTROL_PACKET + 8..].copy_from_slice(&camera.token);
                    }
                    write_command(pipe, &init)?;
                    // The worker can only wait on this event, and cannot send a
                    // record until the server authenticates its actual process ID.
                    if unsafe { SetEvent(self.ready.as_raw_handle()) } == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    return Ok(true);
                }
                ERROR_PIPE_LISTENING => {}
                error => return Err(os_error(error)),
            }
        }
        match wait(&self.process, 0)? {
            true => Err(disconnected("elevated reader exited before connecting")),
            false => Ok(false),
        }
    }
}

/// Single-reader pipe. Consume only complete commands without waiting for the next write.
pub(crate) fn read_available(
    input: &impl AsRawHandle,
    bytes: &mut [u8],
    width: usize,
) -> io::Result<usize> {
    let mut available = 0;
    // SAFETY: The borrowed pipe stays open and only the byte count is requested.
    if unsafe {
        PeekNamedPipe(
            input.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let count = (available as usize).min(bytes.len()) / width * width;
    if count == 0 {
        return Ok(0);
    }
    let mut read = 0;
    // SAFETY: This is the only reader; count is bounded by both buffer and available data.
    if unsafe {
        ReadFile(
            input.as_raw_handle(),
            bytes.as_mut_ptr(),
            count as u32,
            &mut read,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if read as usize != count {
        return Err(invalid_packet("truncated control command"));
    }
    Ok(count)
}

pub(crate) struct Writer {
    pipe: OwnedHandle,
    packet: Vec<u8>,
}

impl Writer {
    // `args` contains only the arguments following WORKER_FLAG.
    pub(crate) fn connect(args: &[OsString]) -> io::Result<(u32, Self)> {
        let [token, parent_pid, game_pid] = args else {
            return Err(invalid_args());
        };
        let token = token
            .to_str()
            .filter(|token| token.len() == 2 * TOKEN_BYTES && token.bytes().all(is_hex))
            .ok_or_else(invalid_args)?;
        let parent_pid = parse_pid(parent_pid)?;
        let game_pid = parse_pid(game_pid)?;
        if parent_pid == unsafe { GetCurrentProcessId() } {
            return Err(invalid_args());
        }
        if !is_elevated()? {
            return Err(permission_denied("the UAC reader requires elevation"));
        }
        // Open the readiness event before opening the pipe: the server may drop
        // its event handle as soon as it has accepted the pipe client.
        let ready = open_ready_event(token)?;
        let pipe = open_pipe(token)?;
        authenticate_server(&pipe, parent_pid)?;
        if !wait(&ready, HANDSHAKE_TIMEOUT.as_millis() as u32)? {
            return Err(handshake_timeout());
        }
        Ok((
            game_pid,
            Self {
                pipe,
                packet: Vec::new(),
            },
        ))
    }

    fn initial(pipe: &OwnedHandle) -> io::Result<(Schedule, Option<CameraConfig>)> {
        let mut init = [0; INIT_PACKET];
        if read_available(pipe, &mut init, INIT_PACKET)? != INIT_PACKET
            || init[..HEADER_SIZE] != ((INIT_PACKET - HEADER_SIZE) as u32).to_le_bytes()
        {
            return Err(invalid_packet("invalid worker configuration"));
        }
        let schedule = Schedule::decode(init[HEADER_SIZE])
            .filter(|s| *s != Schedule::STOP)
            .ok_or_else(|| invalid_packet("invalid initial sampling command"))?;
        let stream_id =
            u64::from_le_bytes(init[CONTROL_PACKET..CONTROL_PACKET + 8].try_into().unwrap());
        let camera = (stream_id != 0).then(|| CameraConfig {
            stream_id,
            token: init[CONTROL_PACKET + 8..].try_into().unwrap(),
        });
        Ok((schedule, camera))
    }

    pub(crate) fn serve(mut self, game_pid: u32) -> io::Result<()> {
        let (mut schedule, camera) = Self::initial(&self.pipe)?;
        let pipe = &self.pipe;
        let packet = &mut self.packet;
        crate::worker::serve(
            game_pid,
            camera,
            |message| Self::send(pipe, packet, message),
            || {
                schedule = Self::control(pipe, schedule)?;
                Ok(schedule)
            },
        )
    }

    fn control(pipe: &OwnedHandle, mut schedule: Schedule) -> io::Result<Schedule> {
        let mut bytes = [0; CONTROL_PACKET * 16];
        let count = read_available(pipe, &mut bytes, CONTROL_PACKET)?;
        for command in bytes[..count].chunks_exact(CONTROL_PACKET) {
            if command[..HEADER_SIZE] != 1u32.to_le_bytes() {
                return Err(invalid_packet("invalid command length"));
            }
            schedule = Schedule::decode(command[HEADER_SIZE])
                .ok_or_else(|| invalid_packet("invalid sampling command"))?;
            if schedule == Schedule::STOP {
                break;
            }
        }
        Ok(schedule)
    }

    fn send(pipe: &OwnedHandle, packet: &mut Vec<u8>, message: &Message) -> io::Result<()> {
        packet.clear();
        packet.resize(HEADER_SIZE, 0);
        serde_json::to_writer(CappedPacket(packet), message)?;
        let length = (packet.len() - HEADER_SIZE) as u32;
        packet[..HEADER_SIZE].copy_from_slice(&length.to_le_bytes());
        let mut bytes = packet.as_slice();
        while !bytes.is_empty() {
            let mut written = 0;
            if unsafe {
                WriteFile(
                    pipe.as_raw_handle(),
                    bytes.as_ptr(),
                    bytes.len() as u32,
                    &mut written,
                    null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "elevated pipe write stalled",
                ));
            }
            bytes = &bytes[written as usize..];
        }
        Ok(())
    }
}

struct CappedPacket<'a>(&'a mut Vec<u8>);

impl Write for CappedPacket<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_PACKET - self.0.len() {
            return Err(invalid_packet("elevated reader record is too large"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Packets {
    data: Vec<u8>,
    start: usize,
}

impl Packets {
    fn poll(&mut self, pipe: &OwnedHandle) -> io::Result<Option<Message>> {
        if let Some(record) = self.decode()? {
            return Ok(Some(record));
        }
        let mut chunk = [0; READ_CHUNK];
        // Bound work per call even if a peer feeds the frame one byte at a time.
        for _ in 0..MAX_PACKET.div_ceil(READ_CHUNK) {
            let mut count = 0;
            if unsafe {
                ReadFile(
                    pipe.as_raw_handle(),
                    chunk.as_mut_ptr(),
                    chunk.len() as u32,
                    &mut count,
                    null_mut(),
                )
            } == 0
            {
                return match unsafe { GetLastError() } {
                    ERROR_NO_DATA => Ok(None),
                    ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED => Err(self.eof()),
                    error => Err(os_error(error)),
                };
            }
            if count == 0 {
                return Err(self.eof());
            }
            self.append(&chunk[..count as usize]);
            if let Some(record) = self.decode()? {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }

    fn append(&mut self, bytes: &[u8]) {
        if self.start != 0 {
            self.data.copy_within(self.start.., 0);
            self.data.truncate(self.data.len() - self.start);
            self.start = 0;
        }
        self.data.extend_from_slice(bytes);
    }

    fn decode(&mut self) -> io::Result<Option<Message>> {
        let pending = &self.data[self.start..];
        let Some((header, rest)) = pending.split_first_chunk::<HEADER_SIZE>() else {
            return Ok(None);
        };
        let length = u32::from_le_bytes(*header) as usize;
        if !(1..=MAX_PAYLOAD).contains(&length) {
            return Err(invalid_packet("invalid elevated reader record length"));
        }
        let Some(payload) = rest.get(..length) else {
            return Ok(None);
        };
        let record = serde_json::from_slice(payload)?;
        self.start += HEADER_SIZE + length;
        if self.start == self.data.len() {
            self.data.clear();
            self.start = 0;
        }
        Ok(Some(record))
    }

    fn eof(&self) -> io::Error {
        if self.start == self.data.len() {
            disconnected("elevated reader disconnected")
        } else {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated elevated reader record",
            )
        }
    }
}

fn create_pipe(token: &str) -> io::Result<OwnedHandle> {
    let name = pipe_name(token);
    let security = private_security(CLIENT_ACCESS)?;
    owned(unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            MAX_PACKET as u32,
            0,
            &security.attributes(),
        )
    })
}

fn open_pipe(token: &str) -> io::Result<OwnedHandle> {
    let name = pipe_name(token);
    owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            CLIENT_ACCESS,
            0,
            null(),
            OPEN_EXISTING,
            // Even before checking the server's PID, deny it impersonation rights.
            SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
            null_mut(),
        )
    })
}

fn pipe_name(token: &str) -> Vec<u16> {
    wide(format!(r"\\.\pipe\ArknightsDamageCollector.Uac.{token}"))
}

fn create_ready_event(token: &str) -> io::Result<OwnedHandle> {
    let name = event_name(token);
    let security = private_security(SYNCHRONIZE)?;
    let handle = unsafe { CreateEventW(&security.attributes(), 1, 0, name.as_ptr()) };
    let error = unsafe { GetLastError() };
    let event = owned(handle)?;
    if error == ERROR_ALREADY_EXISTS {
        return Err(os_error(error));
    }
    Ok(event)
}

fn open_ready_event(token: &str) -> io::Result<OwnedHandle> {
    let name = event_name(token);
    owned(unsafe { OpenEventW(SYNCHRONIZE, 0, name.as_ptr()) })
}

fn event_name(token: &str) -> Vec<u16> {
    wide(format!(r"Local\ArknightsDamageCollector.UacReady.{token}"))
}

fn authenticate_server(pipe: &OwnedHandle, expected_pid: u32) -> io::Result<()> {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if pid != expected_pid {
        return Err(permission_denied("unexpected elevated pipe server"));
    }
    let process = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    // Compare native paths exactly, including case (which matters on some volumes).
    if image_name(process.as_raw_handle())? != image_name(unsafe { GetCurrentProcess() })? {
        return Err(permission_denied(
            "unexpected elevated pipe server executable",
        ));
    }
    Ok(())
}

fn image_name(process: HANDLE) -> io::Result<Vec<u16>> {
    let mut path = vec![0; 512];
    loop {
        let mut length = path.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_NATIVE, path.as_mut_ptr(), &mut length)
        } != 0
        {
            path.truncate(length as usize);
            return Ok(path);
        }
        let error = unsafe { GetLastError() };
        if error != ERROR_INSUFFICIENT_BUFFER || path.len() >= 32_768 {
            return Err(os_error(error));
        }
        path.resize(path.len() * 2, 0);
    }
}

fn launch_worker(token: &str, game_pid: u32) -> io::Result<OwnedHandle> {
    let executable = std::env::current_exe()?;
    let directory = wide(
        executable
            .parent()
            .ok_or_else(|| io::Error::other("missing executable directory"))?,
    );
    let executable = wide(executable);
    let parent_pid = unsafe { GetCurrentProcessId() };
    // All arguments are generated internally; the only variable fields are hex and digits.
    let parameters = wide(format!("{WORKER_FLAG} {token} {parent_pid} {game_pid}"));
    let _com = ComApartment::initialize()?;
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: executable.as_ptr(),
        lpParameters: parameters.as_ptr(),
        lpDirectory: directory.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut request) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if request.hProcess.is_null() {
        return Err(io::Error::other(
            "Windows did not return the elevated reader process handle",
        ));
    }
    owned(request.hProcess)
}

struct ComApartment(bool);

impl ComApartment {
    fn initialize() -> io::Result<Self> {
        let status = unsafe {
            CoInitializeEx(
                null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        if status >= 0 {
            Ok(Self(true))
        } else if status == RPC_E_CHANGED_MODE {
            // COM is already initialized on this thread with a different apartment model.
            Ok(Self(false))
        } else {
            Err(io::Error::other(format!(
                "CoInitializeEx failed: {status:#010x}"
            )))
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

struct SecurityDescriptor(*mut c_void);

impl SecurityDescriptor {
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn private_security(peer_access: u32) -> io::Result<SecurityDescriptor> {
    // Grant the creator/owner access and permit an administrator under a different
    // account to complete a credential prompt with only the requested peer rights.
    let sddl = wide(format!("D:P(A;;GA;;;OW)(A;;0x{peer_access:08x};;;BA)"));
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(SecurityDescriptor(descriptor))
}

fn random_token() -> io::Result<String> {
    let mut random = [0; TOKEN_BYTES];
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            random.as_mut_ptr(),
            TOKEN_BYTES as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(os_error(unsafe { RtlNtStatusToDosError(status) }));
    }
    let hex = b"0123456789abcdef";
    let mut token = String::with_capacity(2 * TOKEN_BYTES);
    for byte in random {
        token.push(hex[(byte >> 4) as usize] as char);
        token.push(hex[(byte & 0x0f) as usize] as char);
    }
    Ok(token)
}

fn parse_pid(arg: &OsStr) -> io::Result<u32> {
    arg.to_str()
        .filter(|pid| pid.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|pid| pid.parse().ok())
        .filter(|&pid| pid != 0)
        .ok_or_else(invalid_args)
}

fn is_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        // All callers pass newly acquired Win32 handles that use CloseHandle.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

fn wait(handle: &OwnedHandle, millis: u32) -> io::Result<bool> {
    match unsafe { WaitForSingleObject(handle.as_raw_handle(), millis) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        WAIT_FAILED => Err(io::Error::last_os_error()),
        result => Err(io::Error::other(format!(
            "unexpected wait result {result:#x}"
        ))),
    }
}

fn os_error(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

fn invalid_args() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid UAC reader arguments")
}

fn permission_denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn invalid_packet(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn disconnected(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, message)
}

fn handshake_timeout() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "elevated reader handshake timed out",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Phase;

    fn connected(camera: Option<CameraConfig>) -> io::Result<(Session, OwnedHandle, OwnedHandle)> {
        let token = random_token()?;
        let pid = unsafe { GetCurrentProcessId() };
        let server = create_pipe(&token)?;
        let ready = create_ready_event(&token)?;
        let process =
            owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) })?;
        let session = Session::from_worker(server, ready, process, camera)?;
        let signal = open_ready_event(&token)?;
        let pipe = open_pipe(&token)?;
        authenticate_server(&pipe, pid)?;
        Ok((session, signal, pipe))
    }

    #[test]
    fn local_pipe_drains_queued_records_after_the_writer_closes() -> io::Result<()> {
        let camera = CameraConfig {
            token: [41; 16],
            stream_id: 7,
        };
        let (mut session, signal, pipe) = connected(Some(camera))?;
        let mut packet = Vec::new();
        let mut send = |message: &Message| Writer::send(&pipe, &mut packet, message);
        let initial = Schedule {
            hz: 50,
            recording: true,
        };
        let fast = Schedule {
            hz: 100,
            recording: false,
        };
        assert!(session.next(initial)?.is_none());
        assert!(wait(&signal, 0)?);
        assert_eq!(Writer::initial(&pipe)?, (initial, Some(camera)));
        assert!(
            session
                .next(Schedule {
                    hz: 1,
                    recording: true
                })?
                .is_none()
        );
        assert!(session.next(fast)?.is_none());
        assert_eq!(Writer::control(&pipe, initial)?, fast);
        assert_eq!(Writer::control(&pipe, fast)?, fast);
        let phases = [
            Phase::Preparing,
            Phase::Starting,
            Phase::Spectating,
            Phase::Uncertain,
            Phase::Paused,
            Phase::Restarting,
            Phase::Waiting,
            Phase::Settling,
        ];
        send(&Message::Waiting)?;
        for phase in phases {
            send(&Message::State(phase))?;
        }
        let frame = crate::record::Frame {
            round_marker: 7,
            frame: 91,
            game_seconds: 3.0,
            ended: true,
            estimated: true,
            local_seat: Some(3),
            operators: Default::default(),
            instances: Vec::new(),
            board: None,
        };
        send(&Message::Frame(frame.clone()))?;
        send(&Message::InvalidFrame)?;
        assert!(matches!(
            session.next(Schedule::STOP)?,
            Some(Message::Waiting)
        ));
        assert_eq!(Writer::control(&pipe, fast)?, Schedule::STOP);
        send(&Message::Stopped)?;
        drop(pipe);

        for phase in phases {
            assert!(
                matches!(session.next(Schedule::STOP)?, Some(Message::State(state)) if state == phase)
            );
        }
        assert!(
            matches!(session.next(Schedule::STOP)?, Some(Message::Frame(received)) if received == frame)
        );
        assert!(matches!(
            session.next(Schedule::STOP)?,
            Some(Message::InvalidFrame)
        ));
        assert!(matches!(
            session.next(Schedule::STOP)?,
            Some(Message::Stopped)
        ));
        assert_eq!(
            session.next(Schedule::STOP).err().unwrap().kind(),
            io::ErrorKind::BrokenPipe
        );
        Ok(())
    }

    #[test]
    fn recording_switches_follow_the_sample_boundary_through_backpressure() -> io::Result<()> {
        use crate::{Stream, record::Recorder, sampling::Sampler};
        use std::{fs, sync::mpsc};

        for elevated in [false, true] {
            for recording in [false, true] {
                let mut schedule = Schedule { hz: 100, recording };
                let mut channel = if elevated {
                    Some(connected(None)?)
                } else {
                    None
                };
                let mut packet = Vec::new();
                if let Some((session, _, pipe)) = &mut channel {
                    assert!(session.next(schedule)?.is_none());
                    schedule = Writer::initial(pipe)?.0;
                }
                // Hold the producer after #9 and #10 so changing the switch and draining
                // the previous samples cannot race the next poll, even on a slow host.
                let (full, blocked) = mpsc::channel();
                let (resume, gate) = mpsc::channel();
                let gate = std::sync::Arc::new(std::sync::Mutex::new(gate));
                let mut index = 0;
                let sampler = Sampler::spawn(schedule, move || {
                    index += 1;
                    if index > 11 {
                        return Ok(None);
                    }
                    let Message::Frame(mut frame) =
                        crate::tests::local_frame(1, false, false, false)
                    else {
                        unreachable!()
                    };
                    frame.frame = index;
                    frame.game_seconds = f64::from(index) / 100.;
                    if index == 9 {
                        full.send(()).unwrap();
                    }
                    let pause = index == 9 || index == 10;
                    let gate = gate.clone();
                    Ok(Some(std::iter::once(Message::Frame(frame)).chain(
                        std::iter::from_fn(move || {
                            if pause {
                                gate.lock()
                                    .unwrap()
                                    .recv_timeout(Duration::from_secs(3))
                                    .unwrap();
                            }
                            None
                        }),
                    )))
                })?;
                let dir = std::env::temp_dir().join(random_token()?);
                let mut recorder = Recorder::new(dir.clone())?;
                let mut stream = Stream::new(1);
                let mut live = Vec::new();
                let mut drain = |count,
                                 schedule,
                                 channel: &mut Option<(Session, OwnedHandle, OwnedHandle)>|
                 -> io::Result<()> {
                    for _ in 0..count {
                        let mut message = sampler.receive()?;
                        if let Some((session, _, pipe)) = channel {
                            Writer::send(pipe, &mut packet, &message)?;
                            message = session.next(schedule)?.unwrap();
                        }
                        let _ = stream.dispatch(
                            [Ok(message)],
                            |_| Ok(()),
                            |item| recorder.apply(item, Some(&mut live)),
                        )?;
                    }
                    Ok(())
                };
                drain(1, schedule, &mut channel)?; // initial mode, leaving all eight slots for frames
                blocked.recv_timeout(Duration::from_secs(3)).unwrap();
                for boundary in [9, 10] {
                    if boundary == 10 {
                        // Consume the new mode and #10 before switching back. The
                        // producer cannot begin #11 until we release its second gate.
                        drain(2, schedule, &mut channel)?;
                    }
                    let prior = schedule;
                    schedule.recording = !schedule.recording;
                    if let Some((session, _, pipe)) = &mut channel {
                        assert!(session.next(schedule)?.is_none());
                        assert_eq!(Writer::control(pipe, prior)?, schedule);
                    }
                    sampler.configure(schedule);
                    if boundary == 9 {
                        drain(9, schedule, &mut channel)?;
                    }
                    resume.send(()).unwrap();
                }
                drain(3, schedule, &mut channel)?; // mode, #11 and Stopped
                recorder.flush()?;
                drop(recorder);
                let path = fs::read_dir(&dir)?.next().unwrap()?.path();
                let archived = fs::read_to_string(path)?;
                fs::remove_dir_all(dir)?;
                let sequences = |lines: &str| {
                    lines
                        .lines()
                        .map(|line| {
                            let value: serde_json::Value = serde_json::from_str(line).unwrap();
                            assert_eq!(value["frame"], value["sequence"]);
                            value["frame"].as_u64().unwrap()
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(
                    sequences(std::str::from_utf8(&live).unwrap()),
                    (1..=11).collect::<Vec<_>>()
                );
                assert_eq!(
                    sequences(&archived),
                    if recording {
                        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 11]
                    } else {
                        vec![10]
                    }
                );
            }
        }
        Ok(())
    }

    #[test]
    fn parser_preserves_partial_headers_and_payloads_across_records() -> io::Result<()> {
        fn packet(message: &Message) -> Vec<u8> {
            let payload = serde_json::to_vec(message).unwrap();
            let mut packet = (payload.len() as u32).to_le_bytes().to_vec();
            packet.extend_from_slice(&payload);
            packet
        }
        let mut data = packet(&Message::Waiting);
        let second = packet(&Message::Stopped);
        let split = data.len() + HEADER_SIZE + 1;
        data.extend_from_slice(&second);
        let mut packets = Packets::default();
        packets.append(&data[..2]);
        assert!(packets.decode()?.is_none());
        packets.append(&data[2..split]);
        assert!(matches!(packets.decode()?, Some(Message::Waiting)));
        assert!(packets.decode()?.is_none());
        assert_eq!(packets.eof().kind(), io::ErrorKind::UnexpectedEof);
        packets.append(&data[split..]);
        assert!(matches!(packets.decode()?, Some(Message::Stopped)));
        assert_eq!(packets.eof().kind(), io::ErrorKind::BrokenPipe);
        Ok(())
    }

    #[test]
    fn parser_rejects_oversized_record_from_its_header() {
        let mut packets = Packets::default();
        packets.append(&(MAX_PAYLOAD as u32 + 1).to_le_bytes());
        assert_eq!(
            packets.decode().err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
