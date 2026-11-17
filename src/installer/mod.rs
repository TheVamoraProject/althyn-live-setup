//! Installer engine, structured like Calamares:
//!
//! * "view" side (the UI) only collects an [`config::InstallConfig`];
//! * "exec" side runs an ordered queue of jobs ([`jobs`]) as root, against a
//!   target root that is mounted somewhere under /tmp and used via `chroot`;
//! * progress is reported as JSON lines ([`events`]).

pub mod config;
pub mod disks;
pub mod events;
pub mod hardware;
pub mod jobs;
pub mod layout;
pub mod network;
pub mod oem;
pub mod osdetect;
pub mod packages;
pub mod probe;
pub mod sys;
pub mod validate;
pub mod verify;

/// Error type used across the engine: a human-readable message.
pub type Res<T> = Result<T, String>;
