//! Audio playback.
//!
//! Native only for now, through `cpal`. So far: a debug test tone on the default output device,
//! the [`downmix`] module that decides which input channel goes to which output, and the
//! device-free [`mixer`] that applies those wires to track buffers.

pub mod downmix;
pub mod mixer;
#[cfg(not(target_arch = "wasm32"))]
mod output;

use anyhow::Result;

/// Owns the audio output streams. Dropping a stream stops it.
#[derive(Debug, Default)]
pub struct Playback {
    #[cfg(not(target_arch = "wasm32"))]
    test_tone: Option<output::TestTone>,
}

impl Playback {
    pub fn is_test_tone_playing(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.test_tone.is_some();
        #[cfg(target_arch = "wasm32")]
        return false;
    }

    /// Start or stop a quiet 440 Hz sine on the default output device.
    pub fn set_test_tone(&mut self, on: bool) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.test_tone = if on {
                Some(output::TestTone::start()?)
            } else {
                None
            };
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            anyhow::ensure!(!on, "playback is not supported in the web build yet");
            Ok(())
        }
    }
}
