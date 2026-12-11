//! Connections, drivers and SQL building for Maben Base. Translated from Sources/BaseCore: each module names the
//! Swift file it follows.

pub mod connection;
pub mod connector;
pub mod crypto;
pub mod der;
pub mod dialect;
pub mod driver;
pub mod http;
pub mod model;
pub mod net;
pub mod tls_options;

pub use connection::{ConnectionConfig, Environment, SafeMode, Tls};
pub use connector::Secrets;
pub use dialect::{ChangeSet, Dialect, Filter, FilterOp, Insert, Transactions};
pub use driver::{rows, run_as_unit, Canceller, Driver};
pub use model::*;
pub use tls_options::TlsOptions;

/// The app's version, the same as the Mac app's (read from Info.plist when building).
pub const VERSION: &str = env!("MABEN_VERSION");
