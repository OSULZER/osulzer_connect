//! The sound when the transfers of a file tab are done: one of three built-in tones, or a sound
//! file of the person's own. Played on a thread of its own; without a sound device nothing happens.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The built-in tones as the setting names them, in the order of the settings.
pub const TONES: [&str; 3] = ["chime", "bell", "triad"];
/// The file types offered when a sound file is picked.
pub const FILE_TYPES: [&str; 5] = ["wav", "mp3", "ogg", "oga", "flac"];

#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Off,
    /// An index into `TONES`.
    Tone(usize),
    File(PathBuf),
}

/// What the settings ask for. "file" without a file, or a word of a later version: the first tone.
pub fn choice(setting: &str, file: &str) -> Choice {
    match setting {
        "" | "off" => Choice::Off,
        "file" if !file.trim().is_empty() => Choice::File(PathBuf::from(file.trim())),
        s => Choice::Tone(TONES.iter().position(|t| *t == s).unwrap_or(0)),
    }
}

const RATE: u32 = 44_100;

/// Adds one struck note: a short attack, then fading out over `len` seconds. `partials`: (multiple of
/// the frequency, strength).
fn note(out: &mut Vec<f32>, start: f32, freq: f32, len: f32, partials: &[(f32, f32)]) {
    let from = (start * RATE as f32) as usize;
    let n = (len * RATE as f32) as usize;
    if out.len() < from + n {
        out.resize(from + n, 0.0);
    }
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        // fades to nothing at the end, so the note never ends in a click
        let env = (t / 0.008).min(1.0) * (-5.0 * t / len).exp() * (1.0 - t / len);
        let v: f32 = partials.iter().map(|(mul, amp)| amp * (std::f32::consts::TAU * freq * mul * t).sin()).sum();
        out[from + i] += 0.2 * env * v;
    }
}

/// A built-in tone as mono samples at `RATE`.
pub fn tone(index: usize) -> Vec<f32> {
    let mut out = vec![];
    match index {
        // two notes upwards
        0 => {
            note(&mut out, 0.0, 659.26, 0.5, &[(1.0, 1.0), (2.0, 0.25)]);
            note(&mut out, 0.16, 880.0, 0.8, &[(1.0, 1.0), (2.0, 0.25)]);
        }
        // one bell
        1 => note(&mut out, 0.0, 1046.5, 1.5, &[(0.5, 0.3), (1.0, 1.0), (2.76, 0.35), (5.4, 0.15)]),
        // a chord, note after note
        _ => {
            for (i, f) in [523.25, 659.26, 783.99, 1046.5].into_iter().enumerate() {
                note(&mut out, i as f32 * 0.11, f, if i == 3 { 0.9 } else { 0.45 }, &[(1.0, 1.0), (3.0, 0.12)]);
            }
        }
    }
    out
}

/// Whether a sound file can be played; the reason if not.
pub fn check_file(path: &Path) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    rodio::Decoder::try_from(file).map(|_| ()).map_err(|e| e.to_string())
}

static PLAYING: AtomicBool = AtomicBool::new(false);

/// Plays the sound without waiting for it. While one sound plays, another is not started.
pub fn play(choice: Choice) {
    if choice == Choice::Off || PLAYING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let _ = play_now(&choice);
        PLAYING.store(false, Ordering::SeqCst);
    });
}

fn play_now(choice: &Choice) -> Result<(), String> {
    let mut sink = rodio::DeviceSinkBuilder::open_default_sink().map_err(|e| e.to_string())?;
    sink.log_on_drop(false);
    let player = rodio::Player::connect_new(sink.mixer());
    // a file that is gone or cannot be read: the first tone instead of silence
    let file = match choice {
        Choice::File(p) => std::fs::File::open(p).ok().and_then(|f| rodio::Decoder::try_from(f).ok()),
        _ => None,
    };
    match (file, choice) {
        (Some(source), _) => player.append(source),
        (None, Choice::Tone(i)) => player.append(buffer(*i)),
        (None, _) => player.append(buffer(0)),
    }
    player.sleep_until_end();
    Ok(())
}

fn buffer(index: usize) -> rodio::buffer::SamplesBuffer {
    let one = std::num::NonZero::<u16>::MIN;
    rodio::buffer::SamplesBuffer::new(one, std::num::NonZero::new(RATE).unwrap_or(std::num::NonZero::<u32>::MIN), tone(index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_names_off_a_tone_or_a_file() {
        assert_eq!(choice("off", "C:/a.wav"), Choice::Off);
        assert_eq!(choice("", ""), Choice::Off);
        assert_eq!(choice("bell", ""), Choice::Tone(1));
        assert_eq!(choice("file", " C:/a.wav "), Choice::File(PathBuf::from("C:/a.wav")));
        // no file picked yet, or a tone this version does not know: the first tone
        assert_eq!(choice("file", "  "), Choice::Tone(0));
        assert_eq!(choice("gong", ""), Choice::Tone(0));
    }

    #[test]
    fn every_tone_is_short_never_clips_and_ends_silent() {
        for i in 0..TONES.len() {
            let s = tone(i);
            let secs = s.len() as f32 / RATE as f32;
            assert!((0.5..=2.0).contains(&secs), "tone {i}: {secs} s");
            let peak = s.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
            assert!(peak > 0.1 && peak < 0.9, "tone {i}: peak {peak}");
            assert!(s[s.len() - 1].abs() < 0.001, "tone {i} ends with a click");
        }
    }

    /// By hand (`cargo test tones_play -- --ignored`): the three tones on this computer's sound device.
    #[test]
    #[ignore]
    fn tones_play_on_this_computer() {
        for i in 0..TONES.len() {
            play_now(&Choice::Tone(i)).unwrap();
        }
    }

    #[test]
    fn a_file_that_is_no_sound_is_refused() {
        let p = std::env::temp_dir().join(format!("osc-sound-{}.wav", std::process::id()));
        std::fs::write(&p, b"no sound in here").unwrap();
        assert!(check_file(&p).is_err());
        let _ = std::fs::remove_file(&p);
        assert!(check_file(Path::new("does/not/exist.wav")).is_err());
    }
}
