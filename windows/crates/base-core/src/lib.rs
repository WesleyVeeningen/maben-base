//! Connections, drivers and SQL building for Maben Base. Translated from Sources/BaseCore: each module
//! names the Swift file it follows.

pub mod model;

pub use model::*;

/// The app's version, the same as the Mac app's (read from Info.plist when building).
pub const VERSION: &str = env!("MABEN_VERSION");
