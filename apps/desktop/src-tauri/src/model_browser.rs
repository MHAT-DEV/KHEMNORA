//! Local model discovery for the Settings Model Browser.
//!
//! The browser scans real directories, validates GGUF headers before import,
//! detects duplicates by a bounded content fingerprint and copies accepted
//! files into the vault's managed `models/` directory. Nothing is downloaded
//! here and no file outside the managed directory is modified.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use khemnora_core::embedding_model::models_dir;
use khemnora_core::Config;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};

use crate::vault::AppState;

const MAX_DEPTH: usize = 3;
const MAX_ENTRIES: usize = 200;
const MAX_DIRS: usize = 400;
const FINGERPRINT_BYTES: u64 = 64 * 1024;
const COPY_BUFFER_BYTES: usize = 1024 * 1024;
const PROGRESS_BYTES: u64 = 8 * 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

pub const MODEL_IMPORT_PROGRESS_EVENT: &str = "model-import://progress";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelFile {
    pub path: String,
    pub name: String,
    pub directory: String,
    pub size_bytes: u64,
    pub format: String,
    pub compatible: bool,
    pub reason: Option<String>,
    pub fingerprint: String,
    pub duplicate: bool,
    pub duplicate_of: Option<String>,
    pub in_managed_dir: bool,
    pub selected_embedding: bool,
    pub selected_generation: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelScan {
    pub directory: String,
    pub managed_directory: String,
    pub entries: Vec<LocalModelFile>,
    pub unsupported_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelImportProgress {
    pub name: String,
    pub copied_bytes: u64,
    pub total_bytes: u64,
}

struct Candidate {
    path: PathBuf,
    name: String,
    size_bytes: u64,
    extension: String,
}

fn normalize_input_path(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string()
}

fn lowercase_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

fn unsupported_reason(extension: &str) -> Option<&'static str> {
    match extension {
        "safetensors" => Some(
            "Safetensors weights are not supported by the KHEMNORA local runtime. Choose a GGUF model.",
        ),
        "onnx" => Some(
            "ONNX models are not supported by the KHEMNORA local runtime. Choose a GGUF model.",
        ),
        "bin" | "pt" | "pth" => Some(
            "PyTorch binary weights are not supported by the KHEMNORA local runtime. Choose a GGUF model.",
        ),
        _ => None,
    }
}

fn is_candidate_extension(extension: &str) -> bool {
    extension == "gguf" || unsupported_reason(extension).is_some()
}

/// Cheap GGUF header check: existence, at least 4 bytes and the magic bytes.
fn validate_gguf_header(path: &Path) -> Result<(), String> {
    let mut file =
        File::open(path).map_err(|error| format!("Cannot open {}: {error}", path.display()))?;
    let mut magic = [0u8; 4];
    if file.read(&mut magic).map_err(|error| {
        format!(
            "Cannot read the model header of {}: {error}",
            path.display()
        )
    })? < 4
    {
        return Err("The file is too small to be a GGUF model.".to_string());
    }
    if &magic != b"GGUF" {
        return Err(format!(
            "{} does not start with the GGUF header. It may be renamed or incomplete.",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("The file")
        ));
    }
    Ok(())
}

fn fingerprint_file(path: &Path, size_bytes: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(size_bytes.to_le_bytes());
    if let Ok(mut file) = File::open(path) {
        let mut head = vec![0u8; FINGERPRINT_BYTES as usize];
        if let Ok(read) = file.read(&mut head) {
            hasher.update(&head[..read]);
        }
        if size_bytes > FINGERPRINT_BYTES {
            let tail_start = size_bytes - FINGERPRINT_BYTES;
            if file.seek(SeekFrom::Start(tail_start)).is_ok() {
                let mut tail = vec![0u8; FINGERPRINT_BYTES as usize];
                if let Ok(read) = file.read(&mut tail) {
                    hasher.update(&tail[..read]);
                }
            }
        }
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn collect_candidates(
    directory: &Path,
    depth: usize,
    visited_dirs: &mut usize,
    candidates: &mut Vec<Candidate>,
    truncated: &mut bool,
) -> Result<(), String> {
    if *visited_dirs >= MAX_DIRS || candidates.len() >= MAX_ENTRIES {
        *truncated = true;
        return Ok(());
    }
    *visited_dirs += 1;
    let loop_result = fs::read_dir(directory)
        .map_err(|error| format!("Cannot read folder {}: {error}", directory.display()))?;
    let mut entries: Vec<fs::DirEntry> = loop_result.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if candidates.len() >= MAX_ENTRIES {
            *truncated = true;
            return Ok(());
        }
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            if depth < MAX_DEPTH {
                collect_candidates(&path, depth + 1, visited_dirs, candidates, truncated)?;
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Some(extension) = lowercase_extension(&path) else {
            continue;
        };
        if !is_candidate_extension(&extension) {
            continue;
        }
        let size_bytes = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("model")
            .to_string();
        candidates.push(Candidate {
            path,
            name,
            size_bytes,
            extension,
        });
    }
    Ok(())
}

/// Files in the managed model directory are reference entries for duplicates.
fn managed_gguf_files(managed_dir: &Path) -> Vec<(PathBuf, String, u64, String)> {
    let Ok(entries) = fs::read_dir(managed_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
        })
        .filter_map(|entry| {
            let path = entry.path();
            let extension = lowercase_extension(&path)?;
            if extension != "gguf" {
                return None;
            }
            let size = entry.metadata().ok()?.len();
            let name = path.file_name()?.to_str()?.to_string();
            let fingerprint = fingerprint_file(&path, size);
            Some((path, name, size, fingerprint))
        })
        .collect()
}

fn canonical_or_self(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Windows canonicalize adds a verbatim `\\?\` prefix; keep it out of UI paths.
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.to_string()
    }
}

fn configured_embedding_path(config: &Config) -> Option<PathBuf> {
    let value = config.embedding.model_path.as_deref()?.trim();
    if value.is_empty() {
        return None;
    }
    let path = Path::new(value);
    if path.is_absolute() {
        Some(canonical_or_self(path))
    } else {
        Some(canonical_or_self(&config.vault_dir.join(path)))
    }
}

fn configured_generation_selection(config: &Config) -> Option<String> {
    let model = config.generation.model.as_deref().unwrap_or("").trim();
    if model.is_empty() {
        None
    } else {
        Some(model.to_ascii_lowercase())
    }
}

fn is_selected_generation(config: &Config, path: &Path, name: &str, managed_dir: &Path) -> bool {
    let resolved = canonical_or_self(path);
    if let Some(configured) = config.generation.model_path.as_deref() {
        let configured = normalize_input_path(configured);
        if !configured.is_empty() {
            let configured = Path::new(&configured);
            let configured = if configured.is_absolute() {
                configured.to_path_buf()
            } else {
                config.vault_dir.join(configured)
            };
            if canonical_or_self(&configured) == resolved {
                return true;
            }
        }
    }
    let Some(selected) = configured_generation_selection(config) else {
        return false;
    };
    let in_managed = canonical_or_self(path).starts_with(canonical_or_self(managed_dir));
    if !in_managed {
        return false;
    }
    let lower_name = name.to_ascii_lowercase();
    let stem = Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    selected == lower_name || selected == stem
}

/// Scan a directory for compatible and unsupported model files.
pub fn scan_models(config: &Config, directory: &Path) -> Result<LocalModelScan, String> {
    let managed_dir = canonical_or_self(&models_dir(config));
    if !directory.exists() {
        return Err(format!(
            "Folder not found: {}. Check the path or choose another folder.",
            directory.display()
        ));
    }
    if !directory.is_dir() {
        return Err(format!(
            "{} is a file, not a folder. Choose a folder or use Browse files.",
            directory.display()
        ));
    }
    let root = canonical_or_self(directory);
    let mut candidates = Vec::new();
    let mut truncated = false;
    let mut visited_dirs = 0;
    collect_candidates(&root, 0, &mut visited_dirs, &mut candidates, &mut truncated)?;

    let managed = managed_gguf_files(&managed_dir);
    let mut managed_by_fingerprint: HashMap<String, String> = HashMap::new();
    for (_, name, _, fingerprint) in &managed {
        managed_by_fingerprint
            .entry(fingerprint.clone())
            .or_insert_with(|| name.clone());
    }
    let selected_embedding = configured_embedding_path(config);

    let mut seen_fingerprints: HashMap<String, String> = HashMap::new();
    let mut entries = Vec::new();
    for candidate in candidates {
        let extension = candidate.extension;
        let format = extension.to_ascii_uppercase();
        let in_managed_dir = canonical_or_self(&candidate.path).starts_with(&managed_dir);
        let fingerprint = fingerprint_file(&candidate.path, candidate.size_bytes);
        let (compatible, reason) = if extension == "gguf" {
            match validate_gguf_header(&candidate.path) {
                Ok(()) => (true, None),
                Err(reason) => (false, Some(reason)),
            }
        } else {
            (false, unsupported_reason(&extension).map(str::to_string))
        };

        let duplicate_of = if compatible {
            if let Some(managed_name) = managed_by_fingerprint.get(&fingerprint) {
                let managed_path = managed_dir.join(managed_name);
                if canonical_or_self(&managed_path) != canonical_or_self(&candidate.path) {
                    Some(managed_name.clone())
                } else {
                    None
                }
            } else {
                seen_fingerprints.get(&fingerprint).cloned()
            }
        } else {
            None
        };
        if compatible && !seen_fingerprints.contains_key(&fingerprint) {
            seen_fingerprints.insert(fingerprint.clone(), candidate.name.clone());
        }

        let resolved = canonical_or_self(&candidate.path);
        entries.push(LocalModelFile {
            path: display_path(&resolved),
            name: candidate.name.clone(),
            directory: resolved.parent().map(display_path).unwrap_or_default(),
            size_bytes: candidate.size_bytes,
            format,
            compatible,
            reason,
            fingerprint,
            duplicate: duplicate_of.is_some(),
            duplicate_of,
            in_managed_dir,
            selected_embedding: selected_embedding
                .as_ref()
                .map(|selected| selected == &resolved)
                .unwrap_or(false),
            selected_generation: is_selected_generation(
                config,
                &candidate.path,
                &candidate.name,
                &managed_dir,
            ),
        });
    }
    entries.sort_by(|left, right| {
        right
            .compatible
            .cmp(&left.compatible)
            .then_with(|| right.in_managed_dir.cmp(&left.in_managed_dir))
            .then_with(|| {
                left.name
                    .to_ascii_lowercase()
                    .cmp(&right.name.to_ascii_lowercase())
            })
    });
    let unsupported_count = entries.iter().filter(|entry| !entry.compatible).count();
    Ok(LocalModelScan {
        directory: display_path(&root),
        managed_directory: display_path(&managed_dir),
        entries,
        unsupported_count,
        truncated,
    })
}

/// Validate and copy a user-selected model into the managed model directory.
pub fn import_local_model_with_progress<F>(
    source: &Path,
    managed_dir: &Path,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, u64),
{
    let source = canonical_or_self(source);
    if !source.exists() {
        return Err(format!("File not found: {}", source.display()));
    }
    if !source.is_file() {
        return Err(format!(
            "{} is not a file. Choose a GGUF model file.",
            source.display()
        ));
    }
    let Some(extension) = lowercase_extension(&source) else {
        return Err("The selected file has no extension. Choose a .gguf model.".to_string());
    };
    if extension != "gguf" {
        return Err(unsupported_reason(&extension)
            .unwrap_or("The selected file is not a GGUF model. Choose a .gguf file.")
            .to_string());
    }
    validate_gguf_header(&source)?;

    fs::create_dir_all(managed_dir)
        .map_err(|error| format!("Cannot create {}: {error}", managed_dir.display()))?;
    let managed_dir = canonical_or_self(managed_dir);
    if source.starts_with(&managed_dir) {
        return Err(format!(
            "This model is already in the model library at {}.",
            source.display()
        ));
    }
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "The selected file name is not valid Unicode.".to_string())?
        .to_string();
    let target = managed_dir.join(&name);
    let source_size = source
        .metadata()
        .map_err(|error| format!("Cannot inspect {}: {error}", source.display()))?
        .len();
    let source_fingerprint = fingerprint_file(&source, source_size);
    if target.exists() {
        let target_size = target.metadata().map(|meta| meta.len()).unwrap_or(0);
        let target_fingerprint = fingerprint_file(&target, target_size);
        if target_fingerprint == source_fingerprint {
            return Err(format!(
                "This model is already registered in the model library as {name}."
            ));
        }
        return Err(format!(
            "A different model named {name} already exists in the model library. Rename the file and try again."
        ));
    }

    let temp = managed_dir.join(format!(".{name}.importing"));
    let copy_result = (|| -> Result<(), String> {
        let mut input = File::open(&source)
            .map_err(|error| format!("Cannot open {}: {error}", source.display()))?;
        let mut output = File::create(&temp)
            .map_err(|error| format!("Cannot write to {}: {error}", temp.display()))?;
        let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
        let mut copied = 0u64;
        let mut last_report = 0u64;
        let mut last_time = Instant::now();
        on_progress(0, source_size);
        loop {
            let read = input
                .read(&mut buffer)
                .map_err(|error| format!("Cannot read {}: {error}", source.display()))?;
            if read == 0 {
                break;
            }
            output
                .write_all(&buffer[..read])
                .map_err(|error| format!("Cannot write {}: {error}", temp.display()))?;
            copied += read as u64;
            if copied - last_report >= PROGRESS_BYTES || last_time.elapsed() >= PROGRESS_INTERVAL {
                on_progress(copied, source_size);
                last_report = copied;
                last_time = Instant::now();
            }
        }
        output
            .sync_all()
            .map_err(|error| format!("Cannot finish writing {}: {error}", temp.display()))?;
        on_progress(copied, source_size);
        fs::rename(&temp, &target)
            .map_err(|error| format!("Cannot register {}: {error}", target.display()))
    })();
    if copy_result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    copy_result?;
    Ok(target)
}

fn build_imported_entry(
    config: &Config,
    target: &Path,
    managed_dir: &Path,
) -> Result<LocalModelFile, String> {
    let size_bytes = fs::metadata(target)
        .map_err(|error| format!("Cannot inspect {}: {error}", target.display()))?
        .len();
    let fingerprint = fingerprint_file(target, size_bytes);
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("model.gguf")
        .to_string();
    let resolved = canonical_or_self(target);
    let selected_embedding = configured_embedding_path(config);
    Ok(LocalModelFile {
        path: display_path(&resolved),
        name: name.clone(),
        directory: resolved.parent().map(display_path).unwrap_or_default(),
        size_bytes,
        format: "GGUF".to_string(),
        compatible: true,
        reason: None,
        fingerprint,
        duplicate: false,
        duplicate_of: None,
        in_managed_dir: true,
        selected_embedding: selected_embedding
            .as_ref()
            .map(|selected| selected == &resolved)
            .unwrap_or(false),
        selected_generation: is_selected_generation(config, &resolved, &name, managed_dir),
    })
}

#[tauri::command]
pub async fn model_browser_scan(
    vault: State<'_, AppState>,
    directory: Option<String>,
) -> Result<LocalModelScan, String> {
    let config = vault.with_vault(|state| Ok(state.config.clone()))?;
    let managed = models_dir(&config);
    let requested = directory
        .as_deref()
        .map(normalize_input_path)
        .filter(|value| !value.is_empty());
    let scan_dir = match requested {
        Some(value) => PathBuf::from(value),
        None => managed,
    };
    tauri::async_runtime::spawn_blocking(move || scan_models(&config, &scan_dir))
        .await
        .map_err(|error| format!("Model scan failed: {error}"))?
}

#[tauri::command]
pub async fn model_browser_import(
    app: AppHandle,
    vault: State<'_, AppState>,
    source: String,
) -> Result<LocalModelFile, String> {
    let config = vault.with_vault(|state| Ok(state.config.clone()))?;
    let managed = models_dir(&config);
    let source = PathBuf::from(normalize_input_path(&source));
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("model.gguf")
        .to_string();
    let app_for_progress = app.clone();
    let name_for_progress = name.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let target =
            import_local_model_with_progress(&source, &managed, |copied_bytes, total_bytes| {
                let _ = app_for_progress.emit(
                    MODEL_IMPORT_PROGRESS_EVENT,
                    ModelImportProgress {
                        name: name_for_progress.clone(),
                        copied_bytes,
                        total_bytes,
                    },
                );
            })?;
        build_imported_entry(&config, &target, &models_dir(&config))
    })
    .await
    .map_err(|error| format!("Model import failed: {error}"))?
}

#[tauri::command]
pub async fn model_browser_pick(kind: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || pick_native_path(&kind))
        .await
        .map_err(|error| format!("File picker failed: {error}"))?
}

#[cfg(windows)]
fn pick_native_path(kind: &str) -> Result<Option<String>, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::Shell::{
        SHBrowseForFolderW, SHGetPathFromIDListW, BIF_EDITBOX, BIF_NEWDIALOGSTYLE,
        BIF_RETURNONLYFSDIRS, BROWSEINFOW,
    };

    // SAFETY: COM is initialised for this worker thread before shell dialogs
    // run and released before returning. Buffers stay alive for the calls.
    unsafe {
        let init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let should_uninit = init >= 0;

        let result = if kind == "directory" {
            let title: Vec<u16> = "Choose a folder containing local models"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut display = vec![0u16; 260];
            let browse = BROWSEINFOW {
                hwndOwner: std::ptr::null_mut(),
                pidlRoot: std::ptr::null_mut(),
                pszDisplayName: display.as_mut_ptr(),
                lpszTitle: title.as_ptr(),
                ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX,
                lpfn: None,
                lParam: 0,
                iImage: 0,
            };
            let pidl = SHBrowseForFolderW(&browse);
            if pidl.is_null() {
                Ok(None)
            } else {
                let mut path = vec![0u16; 32768];
                let ok = SHGetPathFromIDListW(pidl, path.as_mut_ptr());
                CoTaskMemFree(pidl.cast());
                if ok == 0 {
                    Ok(None)
                } else {
                    let end = path.iter().position(|unit| *unit == 0).unwrap_or(0);
                    let value = std::ffi::OsString::from_wide(&path[..end]);
                    Ok(Some(value.to_string_lossy().to_string()))
                }
            }
        } else {
            let filter: Vec<u16> = "GGUF models\0*.gguf\0All files\0*.*\0\0"
                .encode_utf16()
                .collect();
            let title: Vec<u16> = "Choose a GGUF model file"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let default_ext: Vec<u16> = "gguf".encode_utf16().chain(std::iter::once(0)).collect();
            let mut file = vec![0u16; 32768];
            let mut dialog: OPENFILENAMEW = std::mem::zeroed();
            dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
            dialog.hwndOwner = std::ptr::null_mut();
            dialog.lpstrFilter = filter.as_ptr();
            dialog.nFilterIndex = 1;
            dialog.lpstrFile = file.as_mut_ptr();
            dialog.nMaxFile = file.len() as u32;
            dialog.lpstrTitle = title.as_ptr();
            dialog.lpstrDefExt = default_ext.as_ptr();
            dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
            let ok = GetOpenFileNameW(&mut dialog);
            if ok == 0 {
                Ok(None)
            } else {
                let end = file.iter().position(|unit| *unit == 0).unwrap_or(0);
                let value = std::ffi::OsString::from_wide(&file[..end]);
                Ok(Some(value.to_string_lossy().to_string()))
            }
        };

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

#[cfg(not(windows))]
fn pick_native_path(_kind: &str) -> Result<Option<String>, String> {
    Err(
        "The native file picker is only available on Windows. Enter the folder path instead."
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "khemnora-model-browser-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn config_for(vault_dir: &Path) -> Config {
        Config::load(Some(vault_dir.to_path_buf())).unwrap()
    }

    fn write_gguf(path: &Path, body: &[u8]) {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend_from_slice(body);
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn scan_reports_compatible_unsupported_and_duplicates() {
        let root = temp_dir("scan");
        let vault = root.join("vault");
        let managed = vault.join("models");
        let external = root.join("downloads");
        fs::create_dir_all(&managed).unwrap();
        fs::create_dir_all(&external).unwrap();
        write_gguf(&managed.join("kept.gguf"), b"0123456789");
        write_gguf(&external.join("candidate.gguf"), b"abcdefgh");
        write_gguf(&external.join("copy-of-kept.gguf"), b"0123456789");
        fs::write(external.join("renamed.gguf"), b"NOTG").unwrap();
        fs::write(external.join("weights.safetensors"), b"data").unwrap();
        fs::write(external.join("notes.txt"), b"ignored").unwrap();
        let config = config_for(&vault);

        let scan = scan_models(&config, &external).unwrap();
        assert_eq!(scan.entries.len(), 4);
        assert_eq!(scan.unsupported_count, 2);
        let candidate = scan
            .entries
            .iter()
            .find(|entry| entry.name == "candidate.gguf")
            .unwrap();
        assert!(candidate.compatible);
        assert!(!candidate.duplicate);
        assert!(!candidate.in_managed_dir);
        let duplicate = scan
            .entries
            .iter()
            .find(|entry| entry.name == "copy-of-kept.gguf")
            .unwrap();
        assert!(duplicate.duplicate);
        assert_eq!(duplicate.duplicate_of.as_deref(), Some("kept.gguf"));
        let renamed = scan
            .entries
            .iter()
            .find(|entry| entry.name == "renamed.gguf")
            .unwrap();
        assert!(!renamed.compatible);
        assert!(renamed.reason.is_some());
        let unsupported = scan
            .entries
            .iter()
            .find(|entry| entry.name == "weights.safetensors")
            .unwrap();
        assert_eq!(unsupported.format, "SAFETENSORS");
        assert!(!unsupported.compatible);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_rejects_bad_files_and_existing_names() {
        let root = temp_dir("import");
        let managed = root.join("models");
        fs::create_dir_all(&managed).unwrap();
        let bad = root.join("bad.gguf");
        fs::write(&bad, b"NOPE1234").unwrap();
        let error = import_local_model_with_progress(&bad, &managed, |_, _| {}).unwrap_err();
        assert!(error.contains("GGUF header"), "{error}");
        let wrong = root.join("model.onnx");
        fs::write(&wrong, b"GGUF1234").unwrap();
        let error = import_local_model_with_progress(&wrong, &managed, |_, _| {}).unwrap_err();
        assert!(error.contains("not supported"), "{error}");

        let source = root.join("source.gguf");
        write_gguf(&source, b"body-data");
        let mut progress = Vec::new();
        let target = import_local_model_with_progress(&source, &managed, |copied, total| {
            progress.push((copied, total));
        })
        .unwrap();
        assert!(target.exists());
        assert!(progress
            .last()
            .map(|(copied, total)| copied == total)
            .unwrap_or(false));
        let duplicate_error =
            import_local_model_with_progress(&source, &managed, |_, _| {}).unwrap_err();
        assert!(
            duplicate_error.contains("already registered"),
            "{duplicate_error}"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scan_rejects_missing_and_file_paths() {
        let root = temp_dir("errors");
        let config = config_for(&root);
        let missing = scan_models(&config, &root.join("missing")).unwrap_err();
        assert!(missing.contains("Folder not found"), "{missing}");
        let file = root.join("model.gguf");
        write_gguf(&file, b"data");
        let not_dir = scan_models(&config, &file).unwrap_err();
        assert!(not_dir.contains("not a folder"), "{not_dir}");
        let _ = fs::remove_dir_all(root);
    }
}
