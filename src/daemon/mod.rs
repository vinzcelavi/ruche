//! The session server: owns every PTY and its terminal state.

pub mod claude;
pub mod log;
pub mod prompt_history;
pub mod screen;
pub mod server;
pub mod session;
pub mod store;

pub use server::{Daemon, DaemonConfig, run};
