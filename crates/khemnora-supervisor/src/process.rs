//! Process inspection and termination.
//!
//! Rollback must work when the updated application is hung, so the supervisor
//! identifies processes by their executable path and can terminate them before
//! replacing files. Only processes running from the supervised installation
//! are ever touched.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::error::{Result, SupervisorError};

/// Is the process still running?
pub fn is_alive(pid: u32) -> bool {
    imp::is_alive(pid)
}

/// Full image path of a process, when it can be queried.
pub fn process_image(pid: u32) -> Option<PathBuf> {
    imp::process_image(pid)
}

/// Pids whose executable is `exe` (path comparison is case-insensitive on
/// Windows and resolves short/long path forms when possible).
pub fn processes_for_exe(exe: &Path) -> Vec<u32> {
    imp::processes_for_exe(exe)
}

/// Ask a process to terminate; succeeds if it already exited.
pub fn terminate(pid: u32) -> Result<()> {
    imp::terminate(pid)
}

/// Wait for one process to exit.
pub fn wait_for_exit(pid: u32, timeout: Duration, poll: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !is_alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(poll);
    }
}

/// Terminate every process running from `exe` and wait until they are gone.
pub fn kill_all(exe: &Path, timeout: Duration) -> Result<usize> {
    let deadline = Instant::now() + timeout;
    let mut killed = 0usize;
    loop {
        let pids = processes_for_exe(exe);
        if pids.is_empty() {
            return Ok(killed);
        }
        for pid in pids {
            if terminate(pid).is_ok() {
                killed += 1;
            }
        }
        if Instant::now() >= deadline {
            return Err(SupervisorError::Rollback(format!(
                "processes from {} are still running after {:?}",
                exe.display(),
                timeout
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Is the executable currently opened by another process (running
/// application or installer)?
pub fn exe_in_use(exe: &Path) -> bool {
    imp::exe_in_use(exe)
}

/// Every process whose executable lives inside `dir`, with its image path.
///
/// Rollback replaces the whole installation directory, so it must account for
/// every process started from it, not only the main application executable:
/// the bundled CLI, helper processes and a second app instance can all hold
/// files open.
pub fn processes_under(dir: &Path) -> Vec<(u32, PathBuf)> {
    imp::processes_under(dir)
}

/// Ask every process running from `dir` to close its windows, wait for the
/// graceful period, then terminate whatever is left and wait until the
/// directory has no running processes.
///
/// Termination is the last resort: a live vault operation gets the graceful
/// window first. The supervisor itself lives outside `dir`, so it is never a
/// target.
pub fn close_all_under(dir: &Path, graceful: Duration, timeout: Duration) -> Result<usize> {
    let initial = processes_under(dir);
    if initial.is_empty() {
        return Ok(0);
    }
    for (pid, _) in &initial {
        imp::request_close(*pid);
    }
    let graceful_deadline = Instant::now() + graceful;
    while Instant::now() < graceful_deadline {
        if processes_under(dir).is_empty() {
            return Ok(initial.len());
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let deadline = Instant::now() + timeout;
    let mut killed = 0usize;
    loop {
        let remaining = processes_under(dir);
        if remaining.is_empty() {
            return Ok(killed.max(initial.len()));
        }
        for (pid, _) in &remaining {
            if terminate(*pid).is_ok() {
                killed += 1;
            }
        }
        if Instant::now() >= deadline {
            let names = remaining
                .iter()
                .map(|(pid, image)| format!("{} ({pid})", image.display()))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(SupervisorError::Rollback(format!(
                "processes from {} are still running after {:?}: {names}",
                dir.display(),
                timeout
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Processes that currently hold handles on any of `files`.
///
/// Uses the Windows Restart Manager, the same mechanism installers use to
/// report "files in use". It never terminates anything; it exists so a failed
/// rollback can name the exact process responsible for a lock.
pub fn locking_processes(files: &[PathBuf]) -> Vec<(u32, String)> {
    imp::locking_processes(files)
}

/// Spawn a helper without tying it to this process's lifetime or console.
pub fn detach(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// Run a short helper without showing a console window.
pub fn hidden(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::Foundation::{
        CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::RestartManager::{
        RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
        RM_PROCESS_INFO,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    fn open(pid: u32, access: u32) -> Option<*mut c_void> {
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(handle)
    }

    pub fn is_alive(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let Some(handle) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
            return false;
        };
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
        unsafe { CloseHandle(handle) };
        ok != 0 && code == STILL_ACTIVE as u32
    }

    pub fn process_image(pid: u32) -> Option<PathBuf> {
        let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut buffer = [0u16; 32_768];
        let mut length = buffer.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length) };
        unsafe { CloseHandle(handle) };
        if ok == 0 {
            return None;
        }
        Some(PathBuf::from(std::ffi::OsString::from_wide(
            &buffer[..length as usize],
        )))
    }

    pub fn processes_for_exe(exe: &Path) -> Vec<u32> {
        let mut pids = Vec::new();
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut current = unsafe { Process32FirstW(snapshot, &mut entry) };
        while current != 0 {
            let pid = entry.th32ProcessID;
            if pid != 0 && pid != std::process::id() {
                if let Some(image) = process_image(pid) {
                    if same_path(&image, exe) {
                        pids.push(pid);
                    }
                }
            }
            current = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        unsafe { CloseHandle(snapshot) };
        pids
    }

    pub fn processes_under(dir: &Path) -> Vec<(u32, PathBuf)> {
        let base = normalized(dir);
        let mut found = Vec::new();
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut current = unsafe { Process32FirstW(snapshot, &mut entry) };
        while current != 0 {
            let pid = entry.th32ProcessID;
            if pid != 0 && pid != std::process::id() {
                if let Some(image) = process_image(pid) {
                    if crate::layout::is_within(&normalized(&image), &base) {
                        found.push((pid, image));
                    }
                }
            }
            current = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        unsafe { CloseHandle(snapshot) };
        found
    }

    pub fn terminate(pid: u32) -> Result<()> {
        if !is_alive(pid) {
            return Ok(());
        }
        let Some(handle) = open(pid, PROCESS_TERMINATE) else {
            return Err(SupervisorError::Rollback(format!(
                "cannot open process {pid} for termination"
            )));
        };
        let ok = unsafe { TerminateProcess(handle, 1) };
        unsafe { CloseHandle(handle) };
        if ok == 0 {
            return Err(SupervisorError::Rollback(format!(
                "cannot terminate process {pid}"
            )));
        }
        Ok(())
    }

    unsafe extern "system" fn close_window(hwnd: HWND, lparam: LPARAM) -> i32 {
        let pids = unsafe { &*(lparam as *const HashSet<u32>) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pids.contains(&pid) {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        }
        1
    }

    /// Ask a process's top-level windows to close. It may ignore the request,
    /// which is why the caller still has a termination deadline.
    pub fn request_close(pid: u32) {
        let mut pids = HashSet::new();
        pids.insert(pid);
        let pids = pids;
        unsafe {
            EnumWindows(Some(close_window), &pids as *const HashSet<u32> as LPARAM);
        }
    }

    pub fn locking_processes(files: &[PathBuf]) -> Vec<(u32, String)> {
        let files: Vec<&Path> = files
            .iter()
            .map(PathBuf::as_path)
            .filter(|path| path.exists())
            .collect();
        if files.is_empty() {
            return Vec::new();
        }
        let names: Vec<Vec<u16>> = files
            .iter()
            .map(|path| path.as_os_str().encode_wide().chain(Some(0)).collect())
            .collect();
        let pointers: Vec<*const u16> = names.iter().map(|name| name.as_ptr()).collect();

        let mut session = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        if unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) } != 0 {
            return Vec::new();
        }
        let registered = unsafe {
            RmRegisterResources(
                session,
                pointers.len() as u32,
                pointers.as_ptr(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
            )
        };
        if registered != 0 {
            unsafe { RmEndSession(session) };
            return Vec::new();
        }

        let mut needed = 0u32;
        let mut count = 0u32;
        let mut reasons = 0u32;
        let mut infos: Vec<RM_PROCESS_INFO> = vec![Default::default(); 8];
        let mut result = unsafe {
            RmGetList(
                session,
                &mut needed,
                &mut count,
                infos.as_mut_ptr(),
                &mut reasons,
            )
        };
        if result == 234 {
            // ERROR_MORE_DATA: the first call reports how many entries fit.
            infos.resize(needed.max(1) as usize, Default::default());
            count = needed;
            result = unsafe {
                RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    infos.as_mut_ptr(),
                    &mut reasons,
                )
            };
        }
        let mut locked = Vec::new();
        if result == 0 {
            for info in infos.iter().take(count as usize) {
                let end = info
                    .strAppName
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(info.strAppName.len());
                let name = String::from_utf16_lossy(&info.strAppName[..end]);
                locked.push((info.Process.dwProcessId, name));
            }
        }
        unsafe { RmEndSession(session) };
        locked
    }

    pub fn exe_in_use(exe: &Path) -> bool {
        use std::os::windows::fs::OpenOptionsExt;
        match std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(exe)
        {
            Ok(_) => false,
            Err(error) => error.raw_os_error() == Some(32), // ERROR_SHARING_VIOLATION
        }
    }

    fn normalized(path: &Path) -> PathBuf {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let text = resolved.to_string_lossy();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
        PathBuf::from(text.to_lowercase())
    }

    fn same_path(a: &Path, b: &Path) -> bool {
        normalized(a) == normalized(b)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn is_alive(pid: u32) -> bool {
        Path::new("/proc")
            .join(pid.to_string())
            .join("status")
            .is_file()
    }

    pub fn process_image(_pid: u32) -> Option<PathBuf> {
        None
    }

    pub fn processes_for_exe(_exe: &Path) -> Vec<u32> {
        Vec::new()
    }

    pub fn processes_under(_dir: &Path) -> Vec<(u32, PathBuf)> {
        Vec::new()
    }

    pub fn request_close(_pid: u32) {}

    pub fn locking_processes(_files: &[PathBuf]) -> Vec<(u32, String)> {
        Vec::new()
    }

    pub fn terminate(_pid: u32) -> Result<()> {
        Err(SupervisorError::Unsupported("process termination"))
    }

    pub fn exe_in_use(_exe: &Path) -> bool {
        false
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn finds_and_terminates_only_the_named_executable() {
        let system_root = std::env::var("SYSTEMROOT").unwrap_or_else(|_| r"C:\Windows".into());
        let powershell = Path::new(&system_root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let mut child = std::process::Command::new(&powershell)
            .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(is_alive(pid));
        assert!(processes_for_exe(&powershell).contains(&pid));
        assert_eq!(
            process_image(pid).unwrap().file_name(),
            powershell.file_name()
        );

        terminate(pid).unwrap();
        let _ = child.wait();
        assert!(wait_for_exit(
            pid,
            Duration::from_secs(5),
            Duration::from_millis(50)
        ));
        assert!(!processes_for_exe(&powershell).contains(&pid));
    }
}
