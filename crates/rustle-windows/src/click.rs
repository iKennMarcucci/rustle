#![allow(unsafe_code)]

use std::ptr;

use rustle_core::ports::UiSoundPlayer;
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const RIFF: &[u8] = b"RIFF";
const WAVE: &[u8] = b"WAVE";
const FORMAT_AT: usize = 8;

pub struct ClickPlayer {
    wav: Box<[u8]>,
}

impl ClickPlayer {
    /// Keeps the synthesized click in memory for as long as the player lives.
    ///
    /// # Arguments
    /// * `wav` - The WAV byte stream.
    ///
    /// # Returns
    /// The player, or `None` when the bytes are not a WAV file.
    pub fn new(wav: &[u8]) -> Option<Self> {
        let is_wav = wav.starts_with(RIFF)
            && wav
                .get(FORMAT_AT..)
                .is_some_and(|rest| rest.starts_with(WAVE));
        is_wav.then(|| Self { wav: wav.into() })
    }
}

impl UiSoundPlayer for ClickPlayer {
    fn play_click(&self) {
        unsafe {
            PlaySoundW(
                self.wav.as_ptr().cast(),
                ptr::null_mut(),
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            )
        };
    }
}

impl Drop for ClickPlayer {
    fn drop(&mut self) {
        unsafe { PlaySoundW(ptr::null(), ptr::null_mut(), 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_core::sound::click_wav;

    #[test]
    fn the_click_plays_from_memory_and_stops_with_its_player() {
        let player = ClickPlayer::new(&click_wav()).unwrap();
        player.play_click();
        player.play_click();
        drop(player);
        assert!(ClickPlayer::new(b"not a sound").is_none());
        assert!(ClickPlayer::new(b"RIFF").is_none());
    }
}
