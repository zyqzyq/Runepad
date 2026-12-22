//! The consent broker can start the child without the caller's environment.
//! Share only the canonical profile path, for this account and live request.
//! The receiver must open the matching path-bound receipts before any I/O.
use std::{
    ffi::OsString,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE},
        Security::{
            GetLengthSid, GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        System::{
            Memory::{
                CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, OpenFileMappingW,
                PAGE_READWRITE, UnmapViewOfFile,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::HSTRING,
};

const UNITS: usize = 32768;
const BYTES: usize = UNITS * size_of::<u16>();
const INVALID: &str = "无法核对本次移交的会话目录。Cannot verify the handoff profile.";

// Use the token's user SID, not its elevation level, logon ID or user name.
// An alternate admin account must not pick up this user's profile.
fn account() -> windows::core::Result<blake3::Hash> {
    #[repr(C)]
    struct User {
        token: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut user = User {
        token: TOKEN_USER::default(),
        sid: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    let mut token = HANDLE::default();
    // SAFETY: OpenProcessToken returns one owned handle. The aligned buffer
    // holds TOKEN_USER and its largest possible SID. On success the SID is
    // valid within this buffer and is hashed before the buffer goes away.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let _owner = OwnedHandle::from_raw_handle(token.0);
        let mut len = 0;
        GetTokenInformation(
            token,
            TokenUser,
            Some((&raw mut user).cast()),
            size_of::<User>() as u32,
            &mut len,
        )?;
        let sid = user.token.User.Sid;
        Ok(blake3::hash(std::slice::from_raw_parts(
            sid.0.cast(),
            GetLengthSid(sid) as usize,
        )))
    }
}

fn name(args: &str) -> Result<HSTRING, String> {
    let user = account().map_err(|e| e.to_string())?;
    let id = blake3::keyed_hash(user.as_bytes(), args.as_bytes());
    Ok(HSTRING::from(format!(r"Local\Runepad-{id}-profile")))
}

pub(super) fn publish(args: &str, root: &Path) -> Result<OwnedHandle, String> {
    let path: Vec<u16> = root.as_os_str().encode_wide().collect();
    if !root.is_absolute() || path.len() >= UNITS || path.contains(&0) {
        return Err(INVALID.into());
    }
    let name = name(args)?;
    // SAFETY: use a fresh, zero-initialized paging-file section with default
    // DACL. Never overwrite a preexisting object. Mapping and handle have
    // separate lifetimes. Leave one zero terminator after the bounded copy.
    unsafe {
        let raw = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            None,
            PAGE_READWRITE,
            0,
            BYTES as u32,
            &name,
        )
        .map_err(|e| e.to_string())?;
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let owner = OwnedHandle::from_raw_handle(raw.0);
        if exists {
            return Err(INVALID.into());
        }
        let view = MapViewOfFile(raw, FILE_MAP_WRITE, 0, 0, BYTES);
        if view.Value.is_null() {
            return Err(INVALID.into());
        }
        std::ptr::copy_nonoverlapping(path.as_ptr(), view.Value.cast(), path.len());
        UnmapViewOfFile(view).map_err(|e| e.to_string())?;
        Ok(owner)
    }
}

pub(super) fn read(args: &str) -> Result<PathBuf, String> {
    let name = name(args)?;
    let mut path = vec![0u16; UNITS];
    // SAFETY: open read-only and require a full-size view. Copy once into
    // private storage before validation. No reference into shared memory
    // escapes the copy. Both the view and handle are released here.
    unsafe {
        let raw = OpenFileMappingW(FILE_MAP_READ.0, false, &name).map_err(
            |_| "无法接收移交，请使用同一账户重试。Retry with the same Windows account.",
        )?;
        let owner = OwnedHandle::from_raw_handle(raw.0);
        let view = MapViewOfFile(HANDLE(owner.as_raw_handle()), FILE_MAP_READ, 0, 0, BYTES);
        if view.Value.is_null() {
            return Err(INVALID.into());
        }
        std::ptr::copy_nonoverlapping(view.Value.cast(), path.as_mut_ptr(), UNITS);
        UnmapViewOfFile(view).map_err(|e| e.to_string())?;
    }
    let end = path.iter().position(|&unit| unit == 0).ok_or(INVALID)?;
    let root = PathBuf::from(OsString::from_wide(&path[..end]));
    root.is_absolute()
        .then_some(root)
        .ok_or_else(|| INVALID.into())
}
