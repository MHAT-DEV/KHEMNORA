//! Safe Git invocation and untrusted origin validation.
//!
//! Every command is spawned directly (never through a shell), with a bounded
//! deadline, repository hooks disabled, prompts disabled and output redirected
//! to bounded log files so a chatty child cannot block or flood the caller.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{KhemnoraError, Result};
use crate::knowledge_engine::types::SourceKind;

const MAX_GIT_LOG_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OriginInfo {
    pub normalized: String,
    pub kind: SourceKind,
    pub display_name: String,
}

fn has_control(value: &str) -> bool {
    value.chars().any(|c| c.is_control())
}

/// Validate and normalize a repository origin. Credentials in URLs are always
/// rejected; private repositories must use SSH keys or a Git credential helper.
pub(crate) fn validate_origin(input: &str) -> Result<OriginInfo> {
    let value = input.trim();
    if value.is_empty() {
        return Err(KhemnoraError::Invalid(
            "repository origin must not be empty".to_string(),
        ));
    }
    if value.len() > 2048 {
        return Err(KhemnoraError::Invalid(
            "repository origin is too long".to_string(),
        ));
    }
    if has_control(value) || value.starts_with('-') {
        return Err(KhemnoraError::Invalid(
            "repository origin contains unsafe characters".to_string(),
        ));
    }

    // A local repository path wins when it actually exists. Relative paths are
    // canonicalized so the manifest never depends on the caller's cwd.
    let as_path = Path::new(value);
    if as_path.exists() {
        if !as_path.is_dir() {
            return Err(KhemnoraError::Invalid(
                "local repository origin must be a directory".to_string(),
            ));
        }
        let canonical = fs::canonicalize(as_path)?;
        let display_name = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("local-repository")
            .to_string();
        // Windows canonicalization yields a verbatim `\\?\` path. Git treats
        // that prefix as an SSH host, so store the plain native path.
        let plain = canonical.to_string_lossy();
        let normalized = plain
            .strip_prefix(r"\\?\UNC\")
            .map(|rest| format!(r"\\{rest}"))
            .or_else(|| plain.strip_prefix(r"\\?\").map(str::to_string))
            .unwrap_or_else(|| plain.into_owned());
        return Ok(OriginInfo {
            normalized,
            kind: SourceKind::LocalGit,
            display_name,
        });
    }

    if let Some(rest) = value.strip_prefix("https://") {
        return validate_https(rest);
    }
    if let Some(rest) = value.strip_prefix("ssh://") {
        return validate_ssh_url(rest);
    }
    if !value.contains("://") && is_scp_like(value) {
        return validate_scp(value);
    }
    if value.contains("://") {
        let scheme = value.split("://").next().unwrap_or("").to_ascii_lowercase();
        return Err(KhemnoraError::Unsupported(format!(
            "unsupported repository protocol `{scheme}` (use https, ssh or a local path)"
        )));
    }
    Err(KhemnoraError::Invalid(
        "repository origin must be an existing local repository, an https:// URL or an SSH Git URL"
            .to_string(),
    ))
}

fn validate_https(rest: &str) -> Result<OriginInfo> {
    if rest.is_empty() || rest.contains('\\') || rest.contains(char::is_whitespace) {
        return Err(KhemnoraError::Invalid(
            "invalid https repository URL".to_string(),
        ));
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, path),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(KhemnoraError::Invalid(
            "repository URL must not contain credentials or userinfo".to_string(),
        ));
    }
    if authority.starts_with(':') || authority.ends_with(':') || authority.contains("..") {
        return Err(KhemnoraError::Invalid(
            "invalid repository host".to_string(),
        ));
    }
    if path.is_empty()
        || path
            .split('/')
            .any(|segment| segment == ".." || segment.contains('\\'))
    {
        return Err(KhemnoraError::Invalid(
            "invalid repository URL path".to_string(),
        ));
    }
    let path_trimmed = path.trim_end_matches('/').trim_end_matches(".git");
    let display_name = path_trimmed
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("repository")
        .to_string();
    Ok(OriginInfo {
        normalized: format!("https://{authority}/{path_trimmed}"),
        kind: SourceKind::GitRemote,
        display_name,
    })
}

fn validate_ssh_url(rest: &str) -> Result<OriginInfo> {
    if rest.is_empty() || rest.contains('\\') || rest.contains(char::is_whitespace) {
        return Err(KhemnoraError::Invalid(
            "invalid ssh repository URL".to_string(),
        ));
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, path),
        None => {
            return Err(KhemnoraError::Invalid(
                "invalid ssh repository URL".to_string(),
            ))
        }
    };
    let (userinfo, host) = match authority.rsplit_once('@') {
        Some((userinfo, host)) => (Some(userinfo), host),
        None => (None, authority),
    };
    if let Some(userinfo) = userinfo {
        if userinfo.is_empty() || userinfo.contains(':') || userinfo.contains('@') {
            return Err(KhemnoraError::Invalid(
                "SSH URLs must not contain passwords or empty userinfo".to_string(),
            ));
        }
    }
    if host.is_empty() || host.contains('@') || host.contains(':') && host.matches(':').count() > 1
    {
        return Err(KhemnoraError::Invalid(
            "invalid ssh repository host".to_string(),
        ));
    }
    if path.is_empty() || path.split('/').any(|segment| segment == "..") {
        return Err(KhemnoraError::Invalid(
            "invalid ssh repository path".to_string(),
        ));
    }
    let path_trimmed = path.trim_end_matches('/').trim_end_matches(".git");
    let display_name = path_trimmed
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("repository")
        .to_string();
    let normalized = match userinfo {
        Some(userinfo) => format!("ssh://{userinfo}@{host}/{path_trimmed}"),
        None => format!("ssh://{host}/{path_trimmed}"),
    };
    Ok(OriginInfo {
        normalized,
        kind: SourceKind::GitRemote,
        display_name,
    })
}

fn is_scp_like(value: &str) -> bool {
    let Some((left, right)) = value.split_once(':') else {
        return false;
    };
    !left.is_empty()
        && !left.contains('/')
        && !left.contains('\\')
        && !right.is_empty()
        && !left.contains(':')
        && !right.starts_with('/')
}

fn validate_scp(value: &str) -> Result<OriginInfo> {
    let (left, right) = value
        .split_once(':')
        .ok_or_else(|| KhemnoraError::Invalid("invalid SSH repository address".to_string()))?;
    let (userinfo, host) = match left.split_once('@') {
        Some((userinfo, host)) => (Some(userinfo), host),
        None => (None, left),
    };
    if let Some(userinfo) = userinfo {
        if userinfo.is_empty() || userinfo.contains(':') {
            return Err(KhemnoraError::Invalid(
                "SSH repository address must not contain credentials".to_string(),
            ));
        }
    }
    if host.is_empty() || host.contains('/') || host.contains('\\') || host.starts_with('-') {
        return Err(KhemnoraError::Invalid(
            "invalid SSH repository host".to_string(),
        ));
    }
    let path = right.trim_end_matches('/').trim_end_matches(".git");
    if path.is_empty()
        || path
            .split('/')
            .any(|segment| segment == ".." || segment.is_empty())
    {
        return Err(KhemnoraError::Invalid(
            "invalid SSH repository path".to_string(),
        ));
    }
    let display_name = path.rsplit('/').next().unwrap_or("repository").to_string();
    Ok(OriginInfo {
        normalized: value.trim_end_matches(".git").to_string(),
        kind: SourceKind::GitRemote,
        display_name,
    })
}

/// Validate a branch, tag or commit reference before handing it to Git.
pub(crate) fn validate_reference(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 {
        return Err(KhemnoraError::Invalid("invalid Git reference".to_string()));
    }
    if value.starts_with('-')
        || value.contains("..")
        || value.contains("@{")
        || value.contains('\\')
        || value.contains(' ')
        || value.ends_with('/')
        || value.ends_with('.')
        || value.ends_with(".lock")
        || value.contains("//")
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '['))
    {
        return Err(KhemnoraError::Invalid(format!(
            "unsafe or invalid Git reference `{value}`"
        )));
    }
    if value.starts_with('/') {
        return Err(KhemnoraError::Invalid(format!(
            "unsafe or invalid Git reference `{value}`"
        )));
    }
    Ok(value.to_string())
}

/// Redact credentials and common token shapes from externally produced text.
pub(crate) fn sanitize_git_output(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(relative) = text[cursor..].find("://") {
        let scheme_end = cursor + relative + 3;
        output.push_str(&text[cursor..scheme_end]);
        let after = &text[scheme_end..];
        let authority_end = after
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        if let Some(at) = authority.rfind('@') {
            output.push_str("<redacted>");
            output.push_str(&authority[at..]);
        } else {
            output.push_str(authority);
        }
        cursor = scheme_end + authority_end;
    }
    output.push_str(&text[cursor..]);

    let mut redacted = output;
    for marker in ["ghp_", "gho_", "github_pat_", "sk-", "AKIA"] {
        let mut search_from = 0usize;
        while let Some(relative) = redacted[search_from..].find(marker) {
            let index = search_from + relative;
            let end = redacted[index..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ','))
                .map(|offset| index + offset)
                .unwrap_or(redacted.len());
            redacted.replace_range(index..end, "<redacted>");
            search_from = index + "<redacted>".len();
        }
    }
    redacted
}

fn log_tail(path: &Path) -> String {
    let Ok(metadata) = fs::metadata(path) else {
        return String::new();
    };
    if metadata.len() == 0 {
        return String::new();
    }
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let len = metadata.len();
    if len > MAX_GIT_LOG_BYTES {
        let _ = std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(len - MAX_GIT_LOG_BYTES));
    }
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    sanitize_git_output(String::from_utf8_lossy(&bytes).trim())
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GitLimits {
    pub timeout: Duration,
    pub max_log_bytes: u64,
}

impl Default for GitLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(120),
            max_log_bytes: MAX_GIT_LOG_BYTES,
        }
    }
}

/// Run one Git command with safe flags and a hard timeout. Returns trimmed
/// stdout on success. Stderr/stdout are captured in log files under `work_dir`.
pub(crate) fn run_git(
    args: &[String],
    cwd: Option<&Path>,
    work_dir: &Path,
    limits: GitLimits,
) -> Result<String> {
    fs::create_dir_all(work_dir)?;
    let empty_hooks = work_dir.join("empty-hooks");
    fs::create_dir_all(&empty_hooks)?;
    let stamp = uuid::Uuid::new_v4();
    let stdout_path = work_dir.join(format!("git-{stamp}-stdout.log"));
    let stderr_path = work_dir.join(format!("git-{stamp}-stderr.log"));
    let stdout_file = File::create(&stdout_path)?;
    let stderr_file = File::create(&stderr_path)?;

    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg(format!("core.hooksPath={}", empty_hooks.display()))
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("core.symlinks=false")
        .arg("-c")
        .arg("protocol.ext.allow=never")
        .arg("-c")
        .arg("submodule.recurse=false")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env("GCM_INTERACTIVE", "Never")
        .env_remove("GIT_ASKPASS")
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }

    let mut child = command.spawn().map_err(|error| {
        KhemnoraError::Provider(format!(
            "cannot run Git (`git` is required for knowledge sources): {error}"
        ))
    })?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if started.elapsed() >= limits.timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&stdout_path);
                    let _ = fs::remove_file(&stderr_path);
                    return Err(KhemnoraError::Provider(format!(
                        "Git command timed out after {} seconds",
                        limits.timeout.as_secs()
                    )));
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    };

    // Bound the captured files even if the child ignored the timeout path.
    for path in [&stdout_path, &stderr_path] {
        if let Ok(metadata) = fs::metadata(path) {
            if metadata.len() > limits.max_log_bytes {
                if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
                    let _ = file.set_len(limits.max_log_bytes);
                }
            }
        }
    }
    let stdout = log_tail(&stdout_path);
    let stderr = log_tail(&stderr_path);
    let _ = fs::remove_file(&stdout_path);
    let _ = fs::remove_file(&stderr_path);
    if !status.success() {
        let detail = if stderr.is_empty() { stdout } else { stderr };
        let code = status.code().unwrap_or(-1);
        return Err(KhemnoraError::Provider(format!(
            "Git command failed (exit {code}): {}",
            truncate(&detail, 1200)
        )));
    }
    Ok(stdout.trim().to_string())
}

fn truncate(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_string();
    }
    let mut end = max;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &value[..end])
}

pub(crate) fn clone_repository(
    origin: &str,
    dest: &Path,
    work_dir: &Path,
    limits: GitLimits,
) -> Result<()> {
    if dest.exists() {
        return Err(KhemnoraError::Conflict(format!(
            "source workspace already exists: {}",
            dest.display()
        )));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let args = vec![
        "clone".to_string(),
        "--origin".to_string(),
        "origin".to_string(),
        "--no-hardlinks".to_string(),
        "--".to_string(),
        origin.to_string(),
        dest.to_string_lossy().into_owned(),
    ];
    run_git(&args, None, work_dir, limits)?;
    Ok(())
}

pub(crate) fn fetch_repository(repo: &Path, work_dir: &Path, limits: GitLimits) -> Result<()> {
    let args = vec![
        "fetch".to_string(),
        "--prune".to_string(),
        "--tags".to_string(),
        "origin".to_string(),
    ];
    run_git(&args, Some(repo), work_dir, limits)?;
    Ok(())
}

pub(crate) fn checkout_repository(
    repo: &Path,
    revision: &str,
    work_dir: &Path,
    limits: GitLimits,
) -> Result<()> {
    if revision.starts_with('-') || revision.is_empty() {
        return Err(KhemnoraError::Invalid("invalid Git revision".to_string()));
    }
    let args = vec![
        "checkout".to_string(),
        "--detach".to_string(),
        "--force".to_string(),
        revision.to_string(),
    ];
    run_git(&args, Some(repo), work_dir, limits)?;
    Ok(())
}

pub(crate) fn resolve_commit(
    repo: &Path,
    reference: &str,
    work_dir: &Path,
    limits: GitLimits,
) -> Result<String> {
    let reference = validate_reference(reference)?;
    let candidates = if reference.chars().all(|c| c.is_ascii_hexdigit()) && reference.len() >= 7 {
        vec![reference.clone()]
    } else {
        vec![
            format!("refs/tags/{reference}^{{commit}}"),
            format!("refs/remotes/origin/{reference}^{{commit}}"),
            format!("{reference}^{{commit}}"),
        ]
    };
    let mut last_error = None;
    for candidate in candidates {
        let args = vec![
            "rev-parse".to_string(),
            "--verify".to_string(),
            "--quiet".to_string(),
            candidate,
        ];
        match run_git(&args, Some(repo), work_dir, limits) {
            Ok(value) if is_full_commit(&value) => return Ok(value),
            Ok(_) => continue,
            Err(error) => last_error = Some(error),
        }
    }
    Err(KhemnoraError::NotFound(format!(
        "Git reference `{reference}` could not be resolved{}",
        last_error
            .map(|error| format!(": {error}"))
            .unwrap_or_default()
    )))
}

pub(crate) fn head_revision(repo: &Path, work_dir: &Path, limits: GitLimits) -> Result<String> {
    let args = vec![
        "rev-parse".to_string(),
        "--verify".to_string(),
        "HEAD".to_string(),
    ];
    let value = run_git(&args, Some(repo), work_dir, limits)?;
    if !is_full_commit(&value) {
        return Err(KhemnoraError::Invalid(format!(
            "Git returned an invalid HEAD revision `{value}`"
        )));
    }
    Ok(value)
}

pub(crate) fn default_remote_commit(
    repo: &Path,
    work_dir: &Path,
    limits: GitLimits,
) -> Result<String> {
    let symbolic = run_git(
        &[
            "symbolic-ref".to_string(),
            "--quiet".to_string(),
            "refs/remotes/origin/HEAD".to_string(),
        ],
        Some(repo),
        work_dir,
        limits,
    );
    if let Ok(reference) = symbolic {
        let reference = validate_reference(reference.trim_start_matches("refs/remotes/"))?;
        if let Ok(commit) = resolve_commit(repo, &reference, work_dir, limits) {
            return Ok(commit);
        }
    }
    // Fall back to the currently checked out branch's remote tracking tip.
    let branch = run_git(
        &[
            "symbolic-ref".to_string(),
            "--quiet".to_string(),
            "--short".to_string(),
            "HEAD".to_string(),
        ],
        Some(repo),
        work_dir,
        limits,
    )?;
    resolve_commit(repo, &branch, work_dir, limits)
}

fn is_full_commit(value: &str) -> bool {
    (value.len() == 40 || value.len() == 64) && value.chars().all(|c| c.is_ascii_hexdigit())
}
