# Linux testing (WSL2 and VMware Ubuntu)

Windows x64 is the release-verified desktop platform. Linux x64 ships the CLI
only; the Linux desktop bundle is not built because the WebKitGTK/GTK build
dependencies are absent and it is not a shipped artifact. These runs exercise
the platform-independent crates: `khemnora-core`, `khemnora-sqlite`,
`khemnora-supervisor` and `khemnora-cli`.

## Environments

| Environment | Host | Resources | Toolchain | Privileges |
| --- | --- | --- | --- | --- |
| WSL2 | Ubuntu on the Windows host, kernel `6.18.26.1-microsoft-standard-WSL2` | 16 vCPU, 54 GiB RAM | rustc/cargo 1.100.1 | no sudo in this session |
| VMware | Existing `ubuntu-test` VM, Ubuntu 26.04.1 LTS Server, VMware NAT `192.168.187.131` | 4 vCPU, 8 GiB RAM, 40 GB disk | rustc/cargo 1.93.1 | passwordless sudo |

Safety: the VM was reused, never recreated or repartitioned. Only the test
packages `clang`, `libclang-dev`, `cmake` and `pkg-config` were installed. The
repository was copied to `~/khemnora` with `git archive` (no `.git`, no user
files), and the Cargo registry cache was copied so the runs could use
`--offline`. No production vault, Credential Manager entry or SSH key was
touched.

## Commands

```powershell
# WSL2 (registry cache copied once; no sudo)
wsl -d Ubuntu -- bash -lc "cd ~/khemnora && cargo test -p khemnora-core -p khemnora-sqlite -p khemnora-supervisor --no-default-features --offline -- --skip hugging_face_client_discovers_and_downloads_through_a_local_endpoint --skip a_paused_download_resumes_from_the_partial_file --skip complete_omits_authorization_without_key --skip complete_posts_chat_request_with_auth_and_parses_response --skip complete_reports_http_status_and_body_excerpt --skip provider_error_bodies_never_echo_the_api_key"

# VMware Ubuntu (full default features, including llama.cpp)
ssh -i G:\vm\ubuntu-test\id_ed25519 ubuntu@192.168.187.131 "cd ~/khemnora && cargo test -p khemnora-core -p khemnora-sqlite -p khemnora-supervisor -p khemnora-cli --offline"
```

## Results

| Environment | Suites | Passed | Failed | Ignored | Notes |
| --- | --- | --- | --- | --- | --- |
| Windows host | 67 | 866 | 0 | 28 | full workspace, default features |
| WSL2 | 53 | 683 | 0 | 6 | no neural feature; 6 loopback tests skipped (see below) |
| VMware Ubuntu | 57 | 725 | 0 | 27 | default features; desktop crate not built |

The Windows count is from `cargo test --workspace` in this tree. The loopback
stub helper changed afterwards and was re-verified on Windows with the three
affected test binaries (`provider`, `model_hub`, `security`: 26 passed). The
final readiness run repeats the full Windows suite.

## Findings fixed during these runs

1. `crates/khemnora-supervisor/examples/rollback_rehearsal.rs` had no `main`
   on non-Windows targets and broke any Linux test build. It now compiles to a
   stub that explains it is a Windows-only rehearsal.
2. `crates/khemnora-core/tests/thai_retrieval.rs` used `NeuralEmbedder`
   unconditionally, so `--no-default-features` did not compile. The E5 test is
   now gated on the `neural` feature.
3. A model path stored with Windows separators (`models\model.gguf`) did not
   resolve on Linux. `portable_path` now accepts both separators.
4. `validate_relative_path` accepted `..\..\secret.txt` on Unix as one normal
   component. Backslash separators are now rejected on non-Windows platforms.
5. Supervisor path checks accepted Windows-style hostile names on Unix.
   `Layout::app_exe` now rejects separators, drive prefixes and NUL everywhere,
   and snapshot manifest paths reject backslashes on Unix.

## Environment limitations (not product defects)

- **WSL2 loopback race (thread-level).** This WSL2 instance
  (`wslinfo --networking-mode` reports `virtioproxy`) refuses a loopback
  `connect` from a non-main thread for at least five seconds, while the main
  thread connects within a few attempts. A minimal Rust program that binds,
  listens and connects inside a spawned thread fails after hundreds of
  attempts; the same code on the main thread succeeds, and the VMware Ubuntu
  VM passes 200/200 attempts. libtest runs every test in a worker thread, so a
  retry inside a test cannot escape it. The shared stub helper in
  `crates/khemnora-core/tests/common/mod.rs` waits for the listener and each
  stub ignores its empty probe connections; that removes ordinary start-up
  races but cannot move a test onto the main thread. Six tests that start an
  in-process HTTP stub are therefore skipped on WSL2 (not removed): two in
  `model_hub`, three in `provider` and
  `provider_error_bodies_never_echo_the_api_key` in `security`. The same tests
  pass on Windows and in the VMware VM.
- **WSL2 neural build.** `llama-cpp-sys-2` needs clang/cmake, which are absent
  and cannot be installed without sudo. WSL2 runs use
  `--no-default-features`; neural-specific tests are gated or ignored.
- **Linux desktop.** No WebKitGTK/GTK development packages exist in either
  environment, and the Linux desktop bundle is not a shipped artifact. Only
  the CLI and the platform-independent crates are built.
- **Neural model tests.** Tests that need a GGUF model are ignored because no
  model is installed; they are listed as ignored, not passed.
