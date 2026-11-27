//! Game logic of the offline osu!standard client. Everything in here is free of graphics and
//! audio so it can be unit-tested headlessly; the window/GL/audio layer lives in `main.rs`.

pub mod beatmap;
pub mod curve;
pub mod library;
pub mod play;
pub mod pp;
pub mod replay;
pub mod scores;
pub mod settings;
