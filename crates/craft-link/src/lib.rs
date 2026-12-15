//! Dynamic Link between FilmCraft and EffectCraft.
//!
//! An EffectCraft composition is placed in a FilmCraft timeline, and a FilmCraft sequence in an
//! EffectCraft composition, without a render in between. The application that shows the picture
//! (the client) starts the other application's binary as a helper process with no window (the
//! server) and asks it for frames and audio over the helper's standard input and output. A change
//! saved in the other application shows at once: every reply carries the stamp of the project file
//! it was rendered from.
//!
//! The same source is kept in both applications (`crates/craft-link`), so both speak one protocol.
//!
//! - [`proto`]: the messages.
//! - [`framing`]: how a message is written to and read from a byte stream.
//! - [`linkfile`]: the `.craftlink` file a linked item is imported as.
//! - [`locate`]: where the other application's binary is.
//! - [`client`]: the helper process and the requests to it.
//! - [`server`]: the loop a helper runs, over a [`server::LinkHost`] each application implements.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

pub mod client;
pub mod error;
pub mod framing;
pub mod linkfile;
pub mod locate;
pub mod proto;
pub mod server;

pub use client::LinkClient;
pub use error::LinkError;
pub use linkfile::LinkFile;
pub use proto::{Alpha, App, AudioData, AudioInfo, CreateLayer, CreateSpec, FrameData, Op, Rate, Reply, Request, Response, Stamp, TargetInfo};
pub use server::LinkHost;
