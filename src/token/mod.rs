//! Token access.
//!
//! Each driver call runs in a new, short-lived process (see [`worker`]). A vendor
//! driver therefore never keeps old state after a token change, two drivers never
//! share a process, and a driver that hangs or crashes cannot stop the app.

pub mod client;
pub mod drivers;
pub mod types;
pub mod worker;
