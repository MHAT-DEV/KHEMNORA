//! Supervised update transactions with automatic binary rollback.
//!
//! The application takes a hashed snapshot of its installation, writes a
//! durable transaction record and starts an independent supervisor process
//! from a stable location outside the installation. The signed Tauri updater
//! then installs the package. If the new version does not start, report health
//! and stay alive, the supervisor restores the snapshot and restarts the
//! previous version. The vault is never part of this process.

pub mod entrypoint;
pub mod error;
pub mod health;
pub mod layout;
pub mod lock;
pub mod prepare;
pub mod process;
pub mod registry;
pub mod snapshot;
pub mod state;
pub mod supervise;

pub use error::{Result, SupervisorError};
pub use layout::{Layout, RecoveryRoot};
pub use prepare::{begin_update, UpdateSession};
pub use state::{Phase, State, Transaction};
pub use supervise::{rollback_now, supervise, Outcome, Relaunch, SupervisorOptions};
