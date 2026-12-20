//! Shared multiplayer model and network driver. No platform, clock, renderer,
//! storage or input dependencies. The application supplies time and adapters.
#![no_std]
#![forbid(unsafe_code)]

pub mod lobby;
pub mod transport;
pub mod play;
pub mod discovery;
pub mod relay;
pub mod directory;
pub mod browse;
