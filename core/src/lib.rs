//! The Mixmaster core: analysis and processing of recorded DJ mixes. No UI and no audio device here.

pub mod analysis;
pub mod chain;
pub mod clicks;
pub mod curves;
pub mod eq;
pub mod export;
pub mod howl;
pub mod limiter;
pub mod loudness;
pub mod night;
pub mod params;
pub mod pcm;

/// A fingerprint of the code that decodes and analyses audio. Decoded audio and an analysis saved by a build with the
/// same fingerprint are what this build would compute.
pub const BUILD: &str = env!("MIXMASTER_CORE_BUILD");
