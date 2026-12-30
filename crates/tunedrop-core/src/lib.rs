//! Tunedrop core: detection, quality rules, conversion and tagging.
//! No UI dependency; everything here can be tested without a window.

pub mod albums;
pub mod audio;
pub mod batch;
pub mod cue;
pub mod discs;
pub mod encode;
pub mod error;
pub mod ffmpeg;
pub mod finder;
pub mod gapless;
pub mod history;
pub mod itunes;
pub mod message;
pub mod metadata;
pub mod musicbrainz;
pub mod paths;
pub mod probe;
pub mod profile;
pub mod quality;
pub mod report;
pub mod settings;
pub mod split;
pub mod staging;
pub mod tags;
pub mod youtube;

/// Identifies Tunedrop to web services such as MusicBrainz.
pub const USER_AGENT: &str =
    concat!("Tunedrop/", env!("CARGO_PKG_VERSION"), " ( https://github.com/marcmaxh/tunedrop )");
