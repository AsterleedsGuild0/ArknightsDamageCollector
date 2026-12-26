use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr::null;

use windows_sys::Win32::Foundation::{
    CompareObjectHandles, ERROR_ACCESS_DENIED, ERROR_BAD_LENGTH, ERROR_INVALID_PARAMETER,
    ERROR_PARTIAL_COPY, INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::Security::Cryptography::{
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW,
};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain,
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    QueryFullProcessImageNameW,
};

use crate::battle::{Image, Memory};

#[path = "clients.rs"]
mod clients;
use clients::{GAME_EXE, end_of_snapshot, snapshot, wide_eq_ascii, wide_prefix};
pub(crate) use clients::{Target, discover};
const GAME_ASSEMBLY: &str = "GameAssembly.dll";
const PUBLISHER: &str = "Shanghai Hypergryph Network Technology Co., Ltd.";
/// `GetDriveTypeW` result for a network drive.
const DRIVE_REMOTE: u32 = 4;

#[derive(Debug)]
pub(crate) struct AttachFailure {
    pub stage: &'static str,
    pub error: io::Error,
}

impl AttachFailure {
    fn at(stage: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |error| Self { stage, error }
    }

    pub(crate) fn should_request_uac(&self) -> bool {
        self.stage == "open_read_handle"
            && self.error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
    }
}

pub(crate) struct Game {
    process: OwnedHandle,
    image: Image,
}

impl Game {
    pub(crate) fn attach(pid: u32) -> Result<Option<Self>, AttachFailure> {
        let Some(query) = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)
            .map_err(|error| {
                // The game grants this access even when started as administrator, which is why
                // the UAC path begins at `open_read_handle`. A process that denies it cannot be
                // identified, so it is passed over like any other program of that name.
                if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                    unsupported("the process named Arknights.exe denies identification")
                } else {
                    error
                }
            })
            .map_err(AttachFailure::at("query_process"))?
        else {
            return Ok(None);
        };
        let result = Self::attach_queried(pid, &query);
        // A process can exit during binding. Do not hide access denial or replace
        // a binding failure with an error from the liveness check.
        match result {
            Err(failure) => {
                if failure.error.kind() != io::ErrorKind::PermissionDenied
                    && !failure.should_request_uac()
                    && matches!(process_running(&query), Ok(false))
                {
                    Ok(None)
                } else {
                    Err(failure)
                }
            }
            Ok(Some(game)) => process_running(&query)
                .map(|running| running.then_some(game))
                .map_err(AttachFailure::at("query_process")),
            Ok(None) => Ok(None),
        }
    }

    fn attach_queried(pid: u32, query: &OwnedHandle) -> Result<Option<Self>, AttachFailure> {
        let full_name = process_image_name(query).map_err(AttachFailure::at("query_image"))?;
        let mut path = PathBuf::from(OsString::from_wide(wide_prefix(&full_name)));
        if !path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(GAME_EXE))
        {
            return Err(AttachFailure::at("query_image")(unsupported(
                "process image is not Arknights.exe",
            )));
        }

        // Any program can take the game's name. Opening its image on a network share would
        // contact a server of its choosing with this user's credentials.
        if !on_local_drive(&full_name) {
            return Err(AttachFailure::at("query_image")(unsupported(
                "Arknights.exe is not on a local drive",
            )));
        }

        // Deny write/delete sharing and verify the same file handle used for the PE check.
        let mut executable = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .map_err(AttachFailure::at("open_client_image"))?;
        match is_x64_pe(&mut executable) {
            Ok(true) => {}
            Ok(false) => {
                return Err(AttachFailure::at("validate_pe")(unsupported(
                    "Arknights.exe is not an x64 PE image",
                )));
            }
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(AttachFailure::at("validate_pe")(unsupported(
                    "Arknights.exe has a truncated PE header",
                )));
            }
            Err(e) => return Err(AttachFailure::at("validate_pe")(e)),
        }
        verify_publisher(&executable, &full_name).map_err(AttachFailure::at("verify_publisher"))?;

        let Some(process) = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)
            .map_err(AttachFailure::at("open_read_handle"))?
        else {
            return Ok(None);
        };
        // SAFETY: Both handles are open process handles held for this comparison.
        if unsafe { CompareObjectHandles(query.as_raw_handle(), process.as_raw_handle()) } == 0 {
            return Ok(None);
        }
        path.set_file_name(GAME_ASSEMBLY);
        let expected: Vec<u16> = path.as_os_str().encode_wide().collect();
        Ok(assembly_image(pid, &expected)
            .map_err(AttachFailure::at("locate_module"))?
            .map(|image| Self { process, image }))
    }

    pub(crate) fn image(&self) -> Image {
        self.image
    }

    /// Through the read handle: costs one wineserver call, while a process snapshot under
    /// Proton costs about 3 ms of wineserver time.
    pub(crate) fn running(&self) -> io::Result<bool> {
        process_running(&self.process)
    }
}

impl Memory for Game {
    fn read(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
        let mut copied = 0;
        // SAFETY: The handle is owned, the address belongs to the remote address space,
        // and bytes provides a writable buffer of the requested length.
        let ok = unsafe {
            ReadProcessMemory(
                self.process.as_raw_handle(),
                address as *const _,
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                &mut copied,
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else if copied != bytes.len() {
            Err(io::Error::from_raw_os_error(ERROR_PARTIAL_COPY as i32))
        } else {
            Ok(())
        }
    }
}

fn open_process(pid: u32, access: u32) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: An ordinary, noninheritable process handle is requested by PID.
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if !handle.is_null() {
        // SAFETY: OpenProcess returned a real handle and transferred ownership.
        return Ok(Some(unsafe { OwnedHandle::from_raw_handle(handle) }));
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
        Ok(None) // The snapshotted PID disappeared before it could be opened.
    } else {
        Err(error)
    }
}

fn process_running(process: &OwnedHandle) -> io::Result<bool> {
    let mut code = 0;
    // SAFETY: The handle has query rights and code is writable for the result.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(code == STILL_ACTIVE as u32)
    }
}

fn process_image_name(process: &OwnedHandle) -> io::Result<Vec<u16>> {
    // Maximum extended-length Win32 path, with room for its terminator.
    let mut name = vec![0; 32_768];
    let mut length = name.len() as u32;
    // SAFETY: The process handle has query rights; length describes the writable buffer.
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, name.as_mut_ptr(), &mut length)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    name.truncate(length as usize + 1); // Keep the terminator for WinVerifyTrust.
    Ok(name)
}

fn assembly_image(pid: u32, expected: &[u16]) -> io::Result<Option<Image>> {
    let snapshot = match snapshot(TH32CS_SNAPMODULE, pid) {
        Err(e)
            if matches!(
                e.raw_os_error().map(|code| code as u32),
                Some(ERROR_BAD_LENGTH | ERROR_PARTIAL_COPY)
            ) =>
        {
            // The loader is not ready or its list changed; the caller can try on the next poll.
            return Ok(None);
        }
        other => other?,
    };
    let handle = snapshot.as_raw_handle();
    let mut entry = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: The snapshot is owned and the writable entry has its required size.
    let mut present = unsafe { Module32FirstW(handle, &mut entry) };
    while present != 0 {
        let path = wide_prefix(&entry.szExePath);
        if path.len() < entry.szExePath.len()
            && path.len() == expected.len()
            && wide_eq_ascii(wide_prefix(&entry.szModule), GAME_ASSEMBLY)
            // SAFETY: Both UTF-16 pointers are readable for the given equal, bounded lengths.
            && unsafe {
                CompareStringOrdinal(path.as_ptr(), path.len() as i32, expected.as_ptr(), expected.len() as i32, 1)
            } == CSTR_EQUAL
        {
            let base = entry.modBaseAddr as u64;
            let size = u64::from(entry.modBaseSize);
            if base == 0 || size == 0 || base.checked_add(size).is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid GameAssembly.dll image range",
                ));
            }
            return Ok(Some(Image { base, size }));
        }
        // SAFETY: The same valid snapshot and sized entry are reused.
        present = unsafe { Module32NextW(handle, &mut entry) };
    }
    end_of_snapshot()?;
    Ok(None)
}

fn is_x64_pe(file: &mut File) -> io::Result<bool> {
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    let pe_offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
    if &dos[..2] != b"MZ" || pe_offset < dos.len() as u32 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(u64::from(pe_offset)))?;
    let mut pe = [0; 26]; // Signature, COFF header, and the optional-header magic.
    file.read_exact(&mut pe)?;
    file.rewind()?;
    Ok(&pe[..4] == b"PE\0\0"
        && u16::from_le_bytes([pe[4], pe[5]]) == 0x8664 // AMD64
        && u16::from_le_bytes([pe[20], pe[21]]) >= 112 // PE32+ fixed optional-header size
        && u16::from_le_bytes([pe[24], pe[25]]) == 0x20b) // PE32+
}

fn verify_publisher(file: &File, path: &[u16]) -> io::Result<()> {
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut state = TrustState(WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    });
    let status = state.call();
    if status != 0 {
        // An unsigned or tampered file is some other program, not a reason to stop collecting.
        return Err(unsupported(format!(
            "Arknights.exe has no valid Authenticode signature (WinVerifyTrust 0x{:08X})",
            status as u32
        )));
    }

    // SAFETY: The trust state and file info remain alive throughout the lookups.
    // Index zero selects the verified code signer, not the timestamp countersigner.
    let publisher_matches = unsafe {
        let provider = WTHelperProvDataFromStateData(state.0.hWVTStateData);
        if provider.is_null() {
            return Err(unsupported(
                "Authenticode verification did not return signer data",
            ));
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return Err(unsupported(
                "Authenticode verification did not return a verified signer",
            ));
        }
        if (*signer).dwError != 0 {
            return Err(unsupported(format!(
                "Arknights.exe has no valid Authenticode signer (0x{:08X})",
                (*signer).dwError
            )));
        }
        if (*signer).pChainContext.is_null() {
            return Err(unsupported(
                "Authenticode verification did not return a verified signer",
            ));
        }
        let leaf = WTHelperGetProvCertFromChain(signer, 0);
        if leaf.is_null() || (*leaf).pCert.is_null() {
            return Err(unsupported(
                "Authenticode verification did not return a signer certificate",
            ));
        }
        // Leave space for one extra character so a longer subject cannot match by truncation.
        let mut name = [0; PUBLISHER.len() + 2];
        let length = CertGetNameStringW(
            (*leaf).pCert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            null(),
            name.as_mut_ptr(),
            name.len() as u32,
        );
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        length as usize == PUBLISHER.len() + 1 && wide_eq_ascii(wide_prefix(&name), PUBLISHER)
    };
    if publisher_matches {
        Ok(())
    } else {
        Err(unsupported(
            "Arknights.exe has an unexpected Authenticode publisher",
        ))
    }
}

/// The root (`X:\`, terminated) of a path that starts with a drive letter. UNC and device paths
/// have none.
fn drive_root(path: &[u16]) -> Option<[u16; 4]> {
    const COLON: u16 = b':' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    match *path {
        [letter, COLON, BACKSLASH, ..]
            if u8::try_from(letter).is_ok_and(|letter| letter.is_ascii_alphabetic()) =>
        {
            Some([letter, COLON, BACKSLASH, 0])
        }
        _ => None,
    }
}

fn on_local_drive(path: &[u16]) -> bool {
    drive_root(path).is_some_and(|root| {
        // SAFETY: root is a terminated UTF-16 string that lives through the call.
        unsafe { GetDriveTypeW(root.as_ptr()) != DRIVE_REMOTE }
    })
}

struct TrustState(WINTRUST_DATA);

impl TrustState {
    fn call(&mut self) -> i32 {
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: The trust data references the live file info, path and file from
        // verify_publisher. The invalid HWND marks a noninteractive caller.
        unsafe { WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut self.0).cast()) }
    }
}

impl Drop for TrustState {
    fn drop(&mut self) {
        self.0.dwStateAction = WTD_STATEACTION_CLOSE;
        self.call();
    }
}

fn unsupported(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uac_requires_access_denial_at_read_handle_open() {
        for stage in [
            "query_process",
            "query_image",
            "open_client_image",
            "validate_pe",
            "verify_publisher",
            "locate_module",
        ] {
            assert!(
                !AttachFailure::at(stage)(io::Error::from_raw_os_error(5)).should_request_uac()
            );
        }
        let denied = AttachFailure::at("open_read_handle")(io::Error::from_raw_os_error(5));
        assert!(denied.should_request_uac());
        assert!(
            !AttachFailure::at("open_read_handle")(io::Error::from_raw_os_error(299))
                .should_request_uac()
        );
        assert!(
            !AttachFailure::at("open_read_handle")(io::ErrorKind::PermissionDenied.into())
                .should_request_uac()
        );
    }

    #[test]
    fn only_drive_letter_paths_have_a_drive_root() {
        let wide = |path: &str| path.encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            drive_root(&wide(r"d:\Games\Arknights.exe")),
            Some([b'd'.into(), b':'.into(), b'\\'.into(), 0])
        );
        for path in [
            r"\\server\share\Arknights.exe",
            r"\\?\C:\Games\Arknights.exe",
            r"\Device\Mup\server\share\Arknights.exe",
            r"C:Arknights.exe",
            r"1:\Arknights.exe",
            "",
        ] {
            assert_eq!(drive_root(&wide(path)), None, "{path}");
        }
    }
}
