//! One-shot resume registration for a reboot during an update.
//!
//! `RunOnce` is used instead of `Run`: it executes at most once, so a failing
//! supervisor cannot create a logon loop. The state file remains the source of
//! truth; a user can always run `khem recovery app resume` manually.

use std::path::Path;

#[cfg(windows)]
use crate::error::io_error;
use crate::error::Result;

pub const RUN_ONCE_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\RunOnce";
pub const RUN_ONCE_VALUE: &str = "KHEMNORA-Recovery";

/// Add/Remove Programs key that the NSIS and MSI installers write.
pub const UNINSTALL_ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
pub const PRODUCT_NAME: &str = "KHEMNORA";

/// Update the Add/Remove Programs `DisplayVersion` of an installed KHEMNORA
/// after a rollback restored the previous binaries.
///
/// The installer writes the target version before the new application is
/// proven healthy. Restoring only the files would leave the registry
/// advertising a version that is no longer on disk, so the version metadata
/// is part of the rollback transaction. Windows Installer (MSI) entries are
/// never edited directly: their metadata belongs to the MSI database.
///
/// Returns the number of NSIS entries that already had or were given the
/// restored version.
pub fn sync_display_version(install_dir: &Path, version: &str) -> Result<usize> {
    #[cfg(not(windows))]
    {
        let _ = (install_dir, version);
        return Ok(0);
    }
    #[cfg(windows)]
    {
        versions::sync_display_version(install_dir, version)
    }
}

/// The exact command stored in `RunOnce`.
pub fn resume_command(supervisor: &Path, transaction: &str) -> String {
    format!(
        "\"{}\" --supervisor-resume {transaction}",
        supervisor.display()
    )
}

/// Register the supervisor to resume after the next logon.
pub fn register_resume(supervisor: &Path, transaction: &str) -> Result<()> {
    let command = resume_command(supervisor, transaction);
    reg(&[
        "add",
        RUN_ONCE_KEY,
        "/v",
        RUN_ONCE_VALUE,
        "/t",
        "REG_SZ",
        "/d",
        &command,
        "/f",
    ])
}

/// Remove the resume entry. A missing entry is not an error.
pub fn clear_resume() -> Result<()> {
    reg(&["delete", RUN_ONCE_KEY, "/v", RUN_ONCE_VALUE, "/f"])
}

fn reg(arguments: &[&str]) -> Result<()> {
    #[cfg(not(windows))]
    {
        let _ = arguments;
        return Err(crate::error::SupervisorError::Unsupported(
            "RunOnce registration",
        ));
    }
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("reg.exe");
        command.args(arguments);
        crate::process::hidden(&mut command);
        let status = command
            .status()
            .map_err(|error| io_error("reg.exe", error))?;
        if !status.success() {
            // `reg delete` on a missing value exits non-zero; that is benign.
            let deleting = arguments.first() == Some(&"delete");
            if !deleting {
                return Err(crate::error::SupervisorError::State(format!(
                    "reg.exe {} failed with {status}",
                    arguments.join(" ")
                )));
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod versions {
    use super::*;

    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY,
        KEY_WOW64_64KEY, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    const HIVES: [(&str, HKEY); 2] = [("HKCU", HKEY_CURRENT_USER), ("HKLM", HKEY_LOCAL_MACHINE)];
    const VIEWS: [u32; 2] = [KEY_WOW64_64KEY, KEY_WOW64_32KEY];

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn normalize_dir(path: &str) -> String {
        path.trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    }

    fn open(hive: HKEY, path: &str, access: u32) -> Option<HKEY> {
        let path = wide(path);
        let mut handle: HKEY = std::ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(hive, path.as_ptr(), 0, access, &mut handle) };
        (status == ERROR_SUCCESS).then_some(handle)
    }

    fn close(handle: HKEY) {
        unsafe { RegCloseKey(handle) };
    }

    fn enum_subkeys(hive: HKEY, root: &str, view: u32) -> Result<Vec<String>> {
        let Some(handle) = open(hive, root, KEY_READ | view) else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut buffer = [0u16; 512];
            let mut length = buffer.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    handle,
                    index,
                    buffer.as_mut_ptr(),
                    &mut length,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status != ERROR_SUCCESS {
                close(handle);
                return Err(crate::error::SupervisorError::State(format!(
                    "cannot enumerate registry key {root} (error {status})"
                )));
            }
            names.push(String::from_utf16_lossy(&buffer[..length as usize]));
            index += 1;
        }
        close(handle);
        Ok(names)
    }

    fn query(handle: HKEY, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let name = wide(name);
        let mut kind = 0u32;
        let mut size = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                handle,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        let status = unsafe {
            RegQueryValueExW(
                handle,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                data.as_mut_ptr(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        data.truncate(size as usize);
        Some((kind, data))
    }

    fn query_string(handle: HKEY, name: &str) -> Option<String> {
        let (kind, data) = query(handle, name)?;
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return None;
        }
        let mut units: Vec<u16> = Vec::with_capacity(data.len() / 2);
        for pair in data.chunks(2) {
            if let [low, high] = pair {
                units.push(u16::from_le_bytes([*low, *high]));
            }
        }
        if let Some(end) = units.iter().position(|unit| *unit == 0) {
            units.truncate(end);
        }
        Some(String::from_utf16_lossy(&units))
    }

    fn query_dword(handle: HKEY, name: &str) -> Option<u32> {
        let (kind, data) = query(handle, name)?;
        if kind != REG_DWORD || data.len() != 4 {
            return None;
        }
        Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
    }

    fn set_string(hive: HKEY, path: &str, view: u32, name: &str, value: &str) -> Result<()> {
        let handle = open(hive, path, KEY_SET_VALUE | view).ok_or_else(|| {
            crate::error::SupervisorError::State(format!(
                "cannot open {path} for writing the restored version"
            ))
        })?;
        let name = wide(name);
        let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
        let bytes =
            unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
        let status = unsafe {
            RegSetValueExW(
                handle,
                name.as_ptr(),
                0,
                REG_SZ,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        };
        close(handle);
        if status != ERROR_SUCCESS {
            return Err(crate::error::SupervisorError::State(format!(
                "cannot write DisplayVersion to {path} (error {status})"
            )));
        }
        Ok(())
    }

    fn read_version(hive: HKEY, path: &str, view: u32) -> Option<String> {
        let handle = open(hive, path, KEY_READ | view)?;
        let version = query_string(handle, "DisplayVersion");
        close(handle);
        version
    }

    fn sync_root(hive: HKEY, root: &str, install_dir: &Path, version: &str) -> Result<usize> {
        let wanted = normalize_dir(&install_dir.to_string_lossy());
        let mut synced = 0usize;
        let mut seen = std::collections::HashSet::new();
        for view in VIEWS {
            for subkey in enum_subkeys(hive, root, view)? {
                let path = format!("{root}\\{subkey}");
                // The registry redirector exposes the same key through both
                // views when it is not redirected; count it once.
                if !seen.insert(path.clone()) {
                    continue;
                }
                let Some(handle) = open(hive, &path, KEY_READ | view) else {
                    continue;
                };
                let display_name = query_string(handle, "DisplayName");
                let installer = query_dword(handle, "WindowsInstaller").unwrap_or(0);
                let location = query_string(handle, "InstallLocation");
                let uninstall = query_string(handle, "UninstallString");
                let current = query_string(handle, "DisplayVersion");
                close(handle);

                let named = display_name
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(PRODUCT_NAME));
                let location_matches = location
                    .as_deref()
                    .is_some_and(|value| normalize_dir(value) == wanted);
                let uninstall_matches = uninstall
                    .as_deref()
                    .is_some_and(|value| value.to_lowercase().contains(&wanted));
                let has_location = location.is_some() || uninstall.is_some();
                let identity_matches = named && !has_location;
                if !location_matches && !uninstall_matches && !identity_matches {
                    continue;
                }
                if installer == 1 {
                    // Windows Installer owns this entry. Editing it directly
                    // would desynchronize the MSI database from ARP.
                    continue;
                }
                if current.as_deref() != Some(version) {
                    set_string(hive, &path, view, "DisplayVersion", version)?;
                    let readback = read_version(hive, &path, view);
                    if readback.as_deref() != Some(version) {
                        return Err(crate::error::SupervisorError::State(format!(
                            "DisplayVersion in {path} did not verify after restore"
                        )));
                    }
                }
                synced += 1;
            }
        }
        Ok(synced)
    }

    pub fn sync_display_version(install_dir: &Path, version: &str) -> Result<usize> {
        semver::Version::parse(version).map_err(|error| {
            crate::error::SupervisorError::State(format!("invalid restored version: {error}"))
        })?;
        let mut synced = 0usize;
        for (_, hive) in HIVES {
            synced += sync_root(hive, UNINSTALL_ROOT, install_dir, version)?;
        }
        Ok(synced)
    }

    #[cfg(test)]
    pub fn sync_test_root(root: &str, install_dir: &Path, version: &str) -> Result<usize> {
        sync_root(HKEY_CURRENT_USER, root, install_dir, version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_command_quotes_the_supervisor_path() {
        let command = resume_command(
            Path::new(
                r"C:\Users\A B\AppData\Local\KHEMNORA\recovery\supervisor\khemnora-supervisor.exe",
            ),
            "tx-0123456789abcdef",
        );
        assert!(command.starts_with('"'));
        assert!(command.contains("--supervisor-resume tx-0123456789abcdef"));
        assert!(command.contains("A B"));
    }

    #[cfg(windows)]
    struct TestRegistryKey(String);

    #[cfg(windows)]
    impl Drop for TestRegistryKey {
        fn drop(&mut self) {
            let _ = std::process::Command::new("reg")
                .args(["delete", &self.0, "/f"])
                .status();
        }
    }

    #[cfg(windows)]
    #[test]
    fn rollback_metadata_is_synced_without_touching_msi_entries() {
        use std::process::Command;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = format!(r"Software\KHEMNORA-Test-{}-{stamp}", std::process::id());
        let _guard = TestRegistryKey(format!(r"HKCU\{root}"));
        let install = std::env::temp_dir().join(format!("khemnora-registry-{stamp}"));
        let nsis = format!(r"HKCU\{root}\Uninstall\KHEMNORA");
        let msi = format!(r"HKCU\{root}\Uninstall\{{00000000-0000-0000-0000-000000000001}}");
        let add = |key: &str, name: &str, kind: &str, value: &str| {
            let status = Command::new("reg")
                .args(["add", key, "/v", name, "/t", kind, "/d", value, "/f"])
                .status()
                .expect("reg add");
            assert!(status.success(), "reg add {key} {name}");
        };
        add(&nsis, "DisplayName", "REG_SZ", "KHEMNORA");
        add(&nsis, "DisplayVersion", "REG_SZ", "0.2.2-beta.4");
        add(
            &nsis,
            "InstallLocation",
            "REG_SZ",
            &format!("\"{}\"", install.display()),
        );
        add(&nsis, "WindowsInstaller", "REG_DWORD", "0");
        add(&msi, "DisplayName", "REG_SZ", "KHEMNORA");
        add(&msi, "DisplayVersion", "REG_SZ", "0.2.2-beta.4");
        add(&msi, "WindowsInstaller", "REG_DWORD", "1");

        let synced =
            super::versions::sync_test_root(&format!(r"{root}\Uninstall"), &install, "0.2.1")
                .expect("sync version metadata");
        assert_eq!(synced, 1, "only the NSIS entry is owned by the supervisor");

        let read = |key: &str| {
            let output = Command::new("reg")
                .args(["query", key, "/v", "DisplayVersion"])
                .output()
                .expect("reg query");
            String::from_utf8_lossy(&output.stdout).to_string()
        };
        assert!(read(&nsis).contains("0.2.1"));
        assert!(
            read(&msi).contains("0.2.2-beta.4"),
            "MSI metadata must be left to Windows Installer"
        );
    }
}
