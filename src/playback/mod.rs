//! Audio playback.
//!
//! Native only for now, through `cpal`. Step 1 of the playback plan: open the default output
//! device and play a test tone, to prove the output path works on each platform.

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
