//! Craft Link, the showing side: a FilmCraft sequence as footage in an EffectCraft composition.
//!
//! A `.craftlink` file is imported like any media file; its frames come live from a FilmCraft
//! helper process (`craft_link::client`), and a save in FilmCraft shows here at once.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

pub mod footage;
pub mod watch;
