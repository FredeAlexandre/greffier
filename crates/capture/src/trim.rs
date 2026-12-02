//! [`MacTrimmer`]: a recording cut by `AVAssetExportSession` without re-encoding ("passthrough"
//! preset, with a time range), like the MP4 muxing of imported media: every track (the video and
//! the three audio tracks) is copied as is into an MP4. The original is only read. The export
//! carries the medium's metadata over, and the file keeps the original's creation date (the
//! core then writes the original's MP4 creation date into the boxes, see
//! `greffier_core::trim`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use greffier_core::adapters::{BoxedTask, Task, TaskProgress, TrimRequest, Trimmer};
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{AVAssetExportPresetPassthrough, AVAssetExportSession, AVAssetExportSessionStatus, AVFileTypeMPEG4, AVURLAsset};
use objc2_core_media::{CMTime, CMTimeRange};
use objc2_foundation::{NSDate, NSDictionary, NSFileCreationDate, NSFileManager, NSString, NSURL};

/// The timescale of the range given to the export: 600, a multiple of the usual frame rates.
const TIMESCALE: i32 = 600;

pub struct MacTrimmer;

fn url(p: &Path) -> Result<Retained<NSURL>, String> {
    p.to_str().map(|s| NSURL::fileURLWithPath(&NSString::from_str(s))).ok_or_else(|| format!("chemin illisible : {}", p.display()))
}

/// Exports the part of `request.from` between `start` and `end` into `request.to`, waiting for
/// the end; `progress` receives the export's (0 to 1), `stop` cancels it.
pub fn trim_here(request: &TrimRequest, stop: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), String> {
    let (source, target) = (url(&request.from)?, url(&request.to)?);
    // SAFETY: AVFoundation objects created and held here; the block captures only a Sender, and
    // we wait for it to finish before reading the session's status.
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&source, None);
        let session = AVAssetExportSession::initWithAsset_presetName(AVAssetExportSession::alloc(), &asset, AVAssetExportPresetPassthrough)
            .ok_or_else(|| format!("{} : AVFoundation ne sait pas le recopier", request.from.display()))?;
        session.setOutputURL(Some(&target));
        session.setOutputFileType(AVFileTypeMPEG4);
        let start = CMTime::with_seconds(request.start, TIMESCALE);
        let duration = CMTime::with_seconds(request.end - request.start, TIMESCALE);
        session.setTimeRange(CMTimeRange { start, duration });
        // The medium's metadata items (creation date, recording software…) are kept.
        session.setMetadata(Some(&asset.metadata()));
        let (on_done, wait) = mpsc::channel::<()>();
        let block = RcBlock::new(move || {
            let _ = on_done.send(());
        });
        session.exportAsynchronouslyWithCompletionHandler(&block);
        let mut cancelled = false;
        loop {
            match wait.recv_timeout(Duration::from_millis(100)) {
                Ok(()) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    progress(f64::from(session.progress()));
                    if !cancelled && stop.load(Ordering::Relaxed) {
                        session.cancelExport();
                        cancelled = true;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("recadrage interrompu".into()),
            }
        }
        if cancelled {
            let _ = std::fs::remove_file(&request.to);
            return Err("arrêté".into());
        }
        if session.status() != AVAssetExportSessionStatus::Completed {
            return Err(session.error().map_or_else(|| format!("{} : recadrage impossible", request.from.display()), |e| e.localizedDescription().to_string()));
        }
    }
    keep_creation_date(&request.from, &request.to);
    Ok(())
}

/// Gives `to` the file creation date of `from` (the Finder's « Créé le »), which a new file does
/// not have. A failure changes nothing else: the trimmed file is still good.
fn keep_creation_date(from: &Path, to: &Path) {
    let Ok(created) = std::fs::metadata(from).and_then(|m| m.created()) else { return };
    let Ok(since_1970) = created.duration_since(std::time::UNIX_EPOCH) else { return };
    let Some(path) = to.to_str() else { return };
    let date = NSDate::dateWithTimeIntervalSince1970(since_1970.as_secs_f64());
    // SAFETY: a dictionary of one documented file attribute, whose value is an NSDate as the
    // key requires; `setAttributes` only changes that attribute.
    unsafe {
        let value: &AnyObject = date.as_ref();
        let attributes = NSDictionary::from_slices(&[NSFileCreationDate], &[value]);
        let _ = NSFileManager::defaultManager().setAttributes_ofItemAtPath_error(&attributes, &NSString::from_str(path));
    }
}

#[derive(Default)]
struct State {
    progress: f64,
    result: Option<Result<(), String>>,
}

struct Trimming {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    /// The file being written, removed if the trim is abandoned.
    to: PathBuf,
}

impl Task<()> for Trimming {
    fn poll(&mut self, _: f64) -> TaskProgress<()> {
        let mut e = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match e.result.take() {
            Some(Ok(())) => TaskProgress::Done(()),
            Some(Err(m)) => TaskProgress::Failed(m),
            None => TaskProgress::Running(e.progress),
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.to);
    }
}

impl Trimmer for MacTrimmer {
    fn trim(&mut self, request: TrimRequest) -> BoxedTask<()> {
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let to = request.to.clone();
        let (e, a) = (state.clone(), stop.clone());
        let spawned = std::thread::Builder::new().name("trim".into()).spawn(move || {
            let mut progress = |p: f64| e.lock().unwrap_or_else(|e| e.into_inner()).progress = p.clamp(0.0, 1.0);
            let r = trim_here(&request, &a, &mut progress);
            e.lock().unwrap_or_else(|e| e.into_inner()).result = Some(r);
        });
        if let Err(err) = spawned {
            state.lock().unwrap_or_else(|e| e.into_inner()).result = Some(Err(format!("Impossible de lancer le recadrage : {err}")));
        }
        Box::new(Trimming { state, stop, to })
    }
}
