//! Craft Link, the serving side: EffectCraft run as a helper with no window.
//!
//! FilmCraft starts `EffectCraft --link-serve` (or `effectcraft-cli link-serve`) and asks it for
//! the frames and the audio of a project's compositions over the helper's standard input and
//! output (`craft_link::server`). The helper opens projects read only: no lock file, no autosave,
//! no recovery journal, no settings written.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

pub mod audio;
pub mod create;
pub mod frame;
pub mod host;
pub mod live;
pub mod project_cache;
pub mod targets;
