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

const VULKAN: &str = "9498883131ff5cf0519700bdcda52713c917b2355cc277af8fade5fd2fe45969";

pub fn restrict_search() -> Result<(), &'static str> {
    // Implicit imports are also restricted at link time. Never use cwd or PATH.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err("cannot restrict DLL search");
    }
    Ok(())
}

#[test]
fn runtime_relative_to_exe_only() {
    use std::path::PathBuf;
    for dir in [
        "target/release",
        "target/debug/deps",
        "target/x86_64-pc-windows-msvc/release",
    ] {
        assert_eq!(native_dir(Path::new(dir)), PathBuf::from("target/native"));
    }
    for dir in ["Аудио тест", "folder/debug", "folder/deps"] {
        assert_eq!(native_dir(Path::new(dir)), Path::new(dir).join("native"));
    }
}

fn without_suffix<'a>(path: &'a Path, suffix: &str) -> &'a Path {
    path.parent()
        .filter(|_| path.ends_with(suffix))
        .unwrap_or(path)
}

fn native_dir(exe_dir: &Path) -> std::path::PathBuf {
    let packaged = exe_dir.join("native");
    if packaged.is_dir() {
        return packaged;
    }
    // Cargo places both unit tests and executable targets under the profile.
    let profile = without_suffix(exe_dir, "deps");
    if let Some(root) = profile.parent()
        && (profile.ends_with("debug") || profile.ends_with("release"))
    {
        let target = without_suffix(root, "x86_64-pc-windows-msvc");
        if target.ends_with("target") {
            return target.join("native");
        }
    }
    packaged
}

pub fn load() -> Result<(), &'static str> {
    static RESULT: OnceLock<Result<(), &'static str>> = OnceLock::new();
    *RESULT.get_or_init(|| {
        restrict_search()?;
        let exe = std::env::current_exe().map_err(|_| "cannot locate executable")?;
        let parent = exe.parent().ok_or("missing executable directory")?;
        let dir = native_dir(parent);
        let vk = windows_sys::w!("vulkan-1.dll");
        if dir == parent.join("native") && unsafe { GetModuleHandleW(vk) }.is_null() {
            preload(&dir.join("vulkan-1.dll"), vk, VULKAN)?;
        }
        preload(
            &dir.join("libmpv-2.dll"),
            windows_sys::w!("libmpv-2.dll"),
            DIGEST,
        )
    })
}

fn preload(path: &Path, name: *const u16, expected: &str) -> Result<(), &'static str> {
    // Prevent writes and deletion until the verified module is loaded.
    let mut file = File::options()
        .read(true)
        .share_mode(1)
        .open(path)
        .map_err(|_| "missing native audio dependency")?;
    if checksum(&mut file).map_err(|_| "cannot read native dependency")? != expected {
        return Err("native DLL SHA-256 mismatch");
    }
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: name is a static UTF-16 literal, wide is absolute and NUL-terminated.
    // Keep both modules resident for the lifetime of the delayed mpv imports.
    unsafe {
        if !GetModuleHandleW(name).is_null() {
            return Err("native module already loaded");
        }
        let module = LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() || GetModuleHandleW(name) != module {
            return Err("cannot load pinned native module");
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
