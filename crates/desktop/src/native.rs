use std::{
    fs::File,
    io::{self, Read},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    ptr,
    sync::OnceLock,
};

use sha2::{Digest, Sha256};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, SetDefaultDllDirectories,
};

const DIGEST: &str = "0cdea144d82472c0fa7b74e6184d30cbea123d2bcad9f4f8dec9bded4fccb62a";

pub fn load() -> Result<(), &'static str> {
    static RESULT: OnceLock<Result<(), &'static str>> = OnceLock::new();
    *RESULT.get_or_init(|| {
        let exe = std::env::current_exe().map_err(|_| "cannot locate executable")?;
        let mut dir = exe.parent().ok_or("missing executable directory")?;
        if dir.ends_with("deps") {
            dir = dir.parent().ok_or("missing profile directory")?;
        }
        let mut target = dir.parent().ok_or("missing target directory")?;
        if target.ends_with("x86_64-pc-windows-msvc") {
            target = target.parent().ok_or("missing host target directory")?;
        }
        let path = target.join("native/libmpv-2.dll");
        preload(&path)
    })
}

fn preload(path: &Path) -> Result<(), &'static str> {
    // Deny writes and deletion while we verify and load this file.
    let mut file = File::options()
        .read(true)
        .share_mode(1)
        .open(path)
        .map_err(|_| "missing target/native/libmpv-2.dll, run scripts/prepare-mpv.ps1")?;
    if checksum(&mut file).map_err(|_| "cannot read libmpv")? != DIGEST {
        return Err("libmpv SHA-256 mismatch");
    }
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL-terminated UTF-16 strings. No mpv imports have been called.
    // Retain the module for the process lifetime, including all delay imports.
    unsafe {
        if SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) == 0
            || !GetModuleHandleW(windows_sys::w!("libmpv-2.dll")).is_null()
        {
            return Err("cannot guarantee local libmpv loading");
        }
        let module = LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() || GetModuleHandleW(windows_sys::w!("libmpv-2.dll")) != module {
            return Err("cannot load pinned libmpv, check system dependencies including Vulkan");
        }
    }
    Ok(())
}

fn checksum(file: &mut File) -> io::Result<String> {
    let mut sha = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(format!("{:x}", sha.finalize()));
        }
        sha.update(&buf[..n]);
    }
}
