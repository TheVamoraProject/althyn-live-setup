//! Althyn live setup.
//!
//! * [`installer`] — the system installer engine (no Qt): config, disk
//!   probing, partition planning, the job pipeline and the root helper.
//! * The Qt/QML welcome + installer UI lives in the `althyn-setup` binary.

pub mod installer;
