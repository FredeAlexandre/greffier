//! The levels of a media's "Mac audio only" and "microphone only" tracks, where the core looks
//! for the meeting's end (`greffier_core::trim::meeting_end`): one RMS level in dBFS per 100 ms
//! window.
//!
//! A media captured by Greffier carries three audio tracks: the mix, the microphone only, then the Mac
//! audio only (see [`crate::audio`]). AVFoundation decodes a track as floats at its own sample
//! rate and channels, as for the transcription: its sample rate converter, asked for 8 kHz,
//! shifts the sound later by about 0.05 % (1.8 s an hour), which a four-hour media cannot
//! afford. Each frame goes to the window of its presentation time, so the levels stay on the
//! media's clock whatever the decoder hands over: a track that starts late or has a gap is
//! silence there. The two tracks are read side by side on threads of their own
//! ([`MacAudioLevels`]), so the UI does not wait for them.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use greffier_core::adapters::{AudioLevels, BoxedTask, LevelsRequest, RecordingLevels, Task, TaskProgress};
use greffier_core::trim::LEVEL_WINDOW;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVMediaTypeAudio, AVURLAsset};
use objc2_core_media::CMTimeFlags;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

/// The microphone track: the second audio track of a media captured by Greffier.
pub const MICROPHONE_TRACK: usize = 1;
/// The Mac-audio track: the third audio track of a media captured by Greffier.
pub const MAC_AUDIO_TRACK: usize = 2;

/// The level given to a window of digital silence (the log of 0 has none), or without a sample,
/// in dBFS.
pub const FLOOR_DB: f32 = -120.0;

/// The keys from AVAudioSettings.h (their values are their names).
const AV_FORMAT_ID: &str = "AVFormatIDKey";
const AV_LINEAR_PCM_BIT_DEPTH: &str = "AVLinearPCMBitDepthKey";
const AV_LINEAR_PCM_IS_FLOAT: &str = "AVLinearPCMIsFloatKey";
const AV_LINEAR_PCM_IS_BIG_ENDIAN: &str = "AVLinearPCMIsBigEndianKey";
const AV_LINEAR_PCM_IS_NON_INTERLEAVED: &str = "AVLinearPCMIsNonInterleaved";
/// kAudioFormatLinearPCM, "lpcm".
const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");

/// AudioStreamBasicDescription (CoreAudioTypes.h).
#[repr(C)]
struct StreamDescription {
    sample_rate: f64,
    format: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits_per_channel: u32,
    reserve: u32,
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMAudioFormatDescriptionGetStreamBasicDescription(description: *const c_void) -> *const StreamDescription;
}

/// The energy of each window: the sum of the squared samples and their count.
#[derive(Default)]
pub struct Windows {
    sums: Vec<f64>,
    counts: Vec<u32>,
}

impl Windows {
    /// Adds interleaved frames of `channels` samples, the first one at `start` seconds, at
    /// `rate` frames per second: each frame goes to the window of its own time.
    pub fn add(&mut self, frames: &[f32], channels: usize, start: f64, rate: f64) {
        let channels = channels.max(1);
        for (k, frame) in frames.chunks_exact(channels).enumerate() {
            let t = start + k as f64 / rate;
            if t < 0.0 {
                continue;
            }
            let w = (t / LEVEL_WINDOW) as usize;
            if w >= self.sums.len() {
                self.sums.resize(w + 1, 0.0);
                self.counts.resize(w + 1, 0);
            }
            self.sums[w] += frame.iter().map(|s| f64::from(*s) * f64::from(*s)).sum::<f64>();
            self.counts[w] += channels as u32;
        }
    }

    /// The RMS level of each window, in dBFS; a window without a sample is silence.
    pub fn levels(&self) -> Vec<f32> {
        self.sums.iter().zip(&self.counts).map(|(sum, count)| if *count == 0 { FLOOR_DB } else { db((sum / f64::from(*count)).sqrt()) }).collect()
    }
}

fn db(rms: f64) -> f32 {
    if rms > 0.0 { (20.0 * rms.log10()).max(f64::from(FLOOR_DB)) as f32 } else { FLOOR_DB }
}

/// The levels of `media`'s audio track number `track` (from 0), one per [`LEVEL_WINDOW`] of the
/// media's time. `Ok(None)` if the medium has fewer audio tracks. `progress` receives the
/// share read (0 to 1); `stop` interrupts the reading (returns `Err("arrêté")`).
pub fn track_levels(media: &Path, track: usize, stop: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<Option<Vec<f32>>, String> {
    if !media.exists() {
        return Err(format!("L'enregistrement est introuvable ({}).", media.display()));
    }
    // SAFETY: documented AVFoundation and CoreMedia calls, on objects created here and kept alive
    // by their `Retained`; the destination buffer of `copy_data_bytes` has the requested size;
    // the stream description belongs to the buffer, read while it is alive.
    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&media.to_string_lossy()));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let audio = AVMediaTypeAudio.ok_or("AVFoundation sans type audio")?;
        #[allow(deprecated)]
        let tracks = asset.tracksWithMediaType(audio);
        if tracks.count() <= track {
            return Ok(None);
        }
        let track = tracks.objectAtIndex(track);
        let duration = {
            let d = asset.duration();
            if d.timescale > 0 { d.value as f64 / d.timescale as f64 } else { 0.0 }
        };

        // Interleaved 32-bit floats; original sample rate and channels (left unspecified).
        let keys = [AV_FORMAT_ID, AV_LINEAR_PCM_BIT_DEPTH, AV_LINEAR_PCM_IS_FLOAT, AV_LINEAR_PCM_IS_BIG_ENDIAN, AV_LINEAR_PCM_IS_NON_INTERLEAVED].map(NSString::from_str);
        let values: [Retained<NSNumber>; 5] = [NSNumber::new_u32(LINEAR_PCM), NSNumber::new_u32(32), NSNumber::new_bool(true), NSNumber::new_bool(false), NSNumber::new_bool(false)];
        let key_refs: Vec<&NSString> = keys.iter().map(|c| &**c).collect();
        let value_refs: Vec<&AnyObject> = values.iter().map(|v| -> &AnyObject { v.as_ref() }).collect();
        let settings = NSDictionary::from_slices(&key_refs, &value_refs);

        let reader = AVAssetReader::initWithAsset_error(AVAssetReader::alloc(), &asset).map_err(|e| format!("Le média est illisible : {}", e.localizedDescription()))?;
        let output = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(&track, Some(&settings));
        if !reader.canAddOutput(&output) {
            return Err("AVFoundation ne sait pas décoder ce son.".into());
        }
        reader.addOutput(&output);
        if !reader.startReading() {
            let e = reader.error().map(|e| e.localizedDescription().to_string()).unwrap_or_default();
            return Err(format!("Le média est illisible : {e}"));
        }

        let mut windows = Windows::default();
        let mut format: Option<(f64, usize)> = None;
        let mut frames: Vec<f32> = Vec::new();
        // Where the next buffer starts when it has no presentation time: right after this one.
        let mut next = 0.0;
        while let Some(buffer) = output.copyNextSampleBuffer() {
            if stop.load(Ordering::Relaxed) {
                reader.cancelReading();
                return Err("arrêté".into());
            }
            if format.is_none() {
                let description = buffer.format_description().ok_or("Son sans description.")?;
                let d = CMAudioFormatDescriptionGetStreamBasicDescription((&*description as *const _) as *const c_void);
                let d = d.as_ref().ok_or("Son sans description.")?;
                if d.sample_rate < 1.0 || d.channels == 0 {
                    return Err("Son de format inconnu.".into());
                }
                format = Some((d.sample_rate, d.channels as usize));
            }
            let (rate, channels) = format.expect("format read");
            let pts = buffer.presentation_time_stamp();
            let (value, timescale, flags) = (pts.value, pts.timescale, pts.flags);
            let start = if flags.contains(CMTimeFlags::Valid) && timescale > 0 { value as f64 / f64::from(timescale) } else { next };
            let Some(block) = buffer.data_buffer() else { continue };
            let n = block.data_length() / 4;
            frames.clear();
            frames.resize(n, 0.0);
            if n > 0 {
                let status = block.copy_data_bytes(0, n * 4, NonNull::new(frames.as_mut_ptr().cast::<c_void>()).expect("buffer"));
                if status != 0 {
                    return Err(format!("Lecture du son impossible (CoreMedia {status})."));
                }
            }
            windows.add(&frames, channels, start, rate);
            next = start + (n / channels) as f64 / rate;
            if duration > 0.0 {
                progress((next / duration).clamp(0.0, 1.0));
            }
        }
        if reader.status() != AVAssetReaderStatus::Completed {
            let e = reader.error().map(|e| e.localizedDescription().to_string()).unwrap_or_default();
            return Err(format!("La lecture du son s'est arrêtée : {e}"));
        }
        Ok(Some(windows.levels()))
    }
}

/// The Mac-audio and microphone tracks' levels, read by AVFoundation side by side, on threads
/// of their own.
pub struct MacAudioLevels;

#[derive(Default)]
struct State {
    /// The share read of each track.
    progress: [f64; 2],
    result: Option<Result<Option<RecordingLevels>, String>>,
}

struct Reading {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Task<Option<RecordingLevels>> for Reading {
    fn poll(&mut self, _: f64) -> TaskProgress<Option<RecordingLevels>> {
        let mut e = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match e.result.take() {
            Some(Ok(levels)) => TaskProgress::Done(levels),
            Some(Err(m)) => TaskProgress::Failed(m),
            None => TaskProgress::Running((e.progress[0] + e.progress[1]) / 2.0),
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Both tracks' levels: the Mac audio's, and the microphone's (empty if it cannot be read: the
/// Mac audio alone still tells the end).
pub fn recording_levels(media: &Path, stop: &AtomicBool, progress: &(dyn Fn(usize, f64) + Sync)) -> Result<Option<RecordingLevels>, String> {
    std::thread::scope(|scope| {
        let microphone = std::thread::Builder::new().name("microphone-levels".into()).spawn_scoped(scope, || track_levels(media, MICROPHONE_TRACK, stop, &mut |p| progress(1, p)));
        let mac_audio = track_levels(media, MAC_AUDIO_TRACK, stop, &mut |p| progress(0, p));
        let microphone = microphone.ok().and_then(|h| h.join().ok()).and_then(Result::ok).flatten().unwrap_or_default();
        Ok(mac_audio?.map(|mac_audio| RecordingLevels { window: LEVEL_WINDOW, mac_audio, microphone }))
    })
}

impl AudioLevels for MacAudioLevels {
    fn mac_audio_levels(&mut self, request: LevelsRequest) -> BoxedTask<Option<RecordingLevels>> {
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (e, a) = (state.clone(), stop.clone());
        let spawned = std::thread::Builder::new().name("audio-levels".into()).spawn(move || {
            let progress = |i: usize, p: f64| e.lock().unwrap_or_else(|e| e.into_inner()).progress[i] = p.clamp(0.0, 1.0);
            let r = recording_levels(&request.media, &a, &progress);
            e.lock().unwrap_or_else(|e| e.into_inner()).result = Some(r);
        });
        if let Err(err) = spawned {
            state.lock().unwrap_or_else(|e| e.into_inner()).result = Some(Err(format!("Impossible de lire le son du Mac : {err}")));
        }
        Box::new(Reading { state, stop })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_scale_sine_is_about_minus_3_dbfs_and_digital_silence_is_the_floor() {
        let mut w = Windows::default();
        let sine: Vec<f32> = (0..4800).map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0).sin()).collect();
        w.add(&sine, 1, 0.0, 48_000.0);
        w.add(&[0.0; 4800], 1, 0.1, 48_000.0);
        let levels = w.levels();
        assert!((levels[0] + 3.01).abs() < 0.1, "{levels:?}");
        assert_eq!(levels[1], FLOOR_DB);
    }

    #[test]
    fn frames_go_to_the_window_of_their_presentation_time() {
        let mut w = Windows::default();
        // A stereo buffer that starts at 1 s, after a gap: the windows before it are silence.
        w.add(&[0.5; 9600], 2, 1.0, 48_000.0);
        let levels = w.levels();
        assert_eq!(levels.len(), 11);
        assert!(levels[..10].iter().all(|l| *l == FLOOR_DB));
        assert!(levels[10] > -7.0);
        // A buffer starting before the previous one's samples end is placed at its own time.
        w.add(&[0.5; 9600], 1, 1.05, 48_000.0);
        assert_eq!(w.levels().len(), 13, "1.05 s + 0.2 s ends in the 13th window");
    }
}
