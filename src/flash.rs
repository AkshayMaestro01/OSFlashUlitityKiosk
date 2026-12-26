use crate::{
    image_catalog::{self, Image},
    validation::Report,
};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
    device: u64,
    inode: u64,
}
impl FileStamp {
    fn read(path: &Path) -> Result<Self, String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("source is not a regular file".into());
        }
        #[cfg(unix)]
        let (device, inode) = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        };
        #[cfg(not(unix))]
        let (device, inode) = (0, 0);
        Ok(Self {
            path,
            len: meta.len(),
            modified: meta.modified().map_err(|e| e.to_string())?,
            device,
            inode,
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceStamp {
    manifest: Vec<u8>,
    raw: FileStamp,
    backup: Option<FileStamp>,
}
impl SourceStamp {
    pub fn capture(image: &Image) -> Result<Self, String> {
        let manifest =
            std::fs::read(image.directory.join("manifest.json")).map_err(|e| e.to_string())?;
        let raw = FileStamp::read(&image_catalog::checked_file(
            image,
            &image.raw,
            image.raw_bytes,
        )?)?;
        let backup = image
            .backup
            .as_ref()
            .map(|b| FileStamp::read(&image_catalog::checked_file(image, &b.filename, b.bytes)?))
            .transpose()?;
        Ok(Self {
            manifest,
            raw,
            backup,
        })
    }
}

pub fn authorize(confirmed: bool, approved: &Report, fresh: &Report) -> Result<(), String> {
    if !confirmed {
        return Err("explicit destructive confirmation required".into());
    }
    if !approved.passed() || !fresh.passed() {
        return Err("validation failed".into());
    }
    if approved.target != fresh.target {
        return Err("target identity changed".into());
    }
    if approved.source_stamp.is_none() || approved.source_stamp != fresh.source_stamp {
        return Err("source identity changed or unavailable".into());
    }
    if approved.plan != fresh.plan || !fresh.plan.as_ref().is_some_and(|p| p.valid()) {
        return Err("approved plan changed or obsolete".into());
    }
    if approved.mode != fresh.mode || approved.data_mode != fresh.data_mode {
        return Err("validation policy changed".into());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    AwaitingConfirmation,
    PreflightValidation,
    PreparingTarget,
    WritingRawImage,
    VerifyingRawImage,
    RepairingGpt,
    BackingUpSystemPartitions,
    ReallocatingPartitions,
    RestoringRecovery,
    ExpandingWindows,
    ProvisioningData,
    VerifyingPartitions,
    VerifyingFilesystems,
    ConfiguringBoot,
    FinalSynchronization,
    SavingReport,
    Completed,
    Failed,
    ShutdownRequested,
}
impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::AwaitingConfirmation => "AwaitingConfirmation",
            Self::PreflightValidation => "PreflightValidation",
            Self::PreparingTarget => "PreparingTarget",
            Self::WritingRawImage => "WritingRawImage",
            Self::VerifyingRawImage => "VerifyingRawImage",
            Self::RepairingGpt => "RepairingGpt",
            Self::BackingUpSystemPartitions => "BackingUpSystemPartitions",
            Self::ReallocatingPartitions => "ReallocatingPartitions",
            Self::RestoringRecovery => "RestoringRecovery",
            Self::ExpandingWindows => "ExpandingWindows",
            Self::ProvisioningData => "ProvisioningData",
            Self::VerifyingPartitions => "VerifyingPartitions",
            Self::VerifyingFilesystems => "VerifyingFilesystems",
            Self::ConfiguringBoot => "ConfiguringBoot",
            Self::FinalSynchronization => "FinalSynchronization",
            Self::SavingReport => "SavingReport",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::ShutdownRequested => "ShutdownRequested",
        }
    }
}
pub const STAGES: &[Stage] = &[
    Stage::PreparingTarget,
    Stage::WritingRawImage,
    Stage::VerifyingRawImage,
    Stage::RepairingGpt,
    Stage::BackingUpSystemPartitions,
    Stage::ReallocatingPartitions,
    Stage::RestoringRecovery,
    Stage::ExpandingWindows,
    Stage::ProvisioningData,
    Stage::VerifyingPartitions,
    Stage::VerifyingFilesystems,
    Stage::ConfiguringBoot,
    Stage::FinalSynchronization,
];

#[derive(Clone, Debug)]
pub struct Progress {
    pub stage: Stage,
    pub bytes: u64,
    pub total: Option<u64>,
    pub elapsed_ms: u128,
}
#[derive(Clone, Debug)]
pub struct Outcome {
    pub stage: Stage,
    pub modified: bool,
    pub reason: Option<String>,
}
pub trait Backend {
    fn checkpoint(
        &mut self,
        stage: Stage,
        modified: bool,
        reason: Option<&str>,
    ) -> Result<(), String>;
    fn perform(&mut self, stage: Stage, progress: &dyn Fn(Progress)) -> Result<(), String>;
}

// The backend must revalidate its bound target before each destructive stage.
// Authorization is checked before this function is called.
pub fn execute(backend: &mut dyn Backend, progress: &dyn Fn(Progress)) -> Outcome {
    let mut modified = false;
    for &stage in STAGES {
        // Persist intent before the first possible write, so a crash is classified conservatively.
        let intent_modified = modified || stage == Stage::PreparingTarget;
        if let Err(e) = backend.checkpoint(stage, intent_modified, None) {
            return Outcome {
                stage: Stage::Failed,
                modified,
                reason: Some(format!("journal: {e}")),
            };
        }
        modified = intent_modified;
        progress(Progress {
            stage,
            bytes: 0,
            total: None,
            elapsed_ms: 0,
        });
        if let Err(e) = backend.perform(stage, progress) {
            let reason = match backend.checkpoint(Stage::Failed, modified, Some(&e)) {
                Ok(()) => e,
                Err(j) => format!("{e}; journal failure: {j}"),
            };
            return Outcome {
                stage: Stage::Failed,
                modified,
                reason: Some(reason),
            };
        }
    }
    if let Err(e) = backend.checkpoint(Stage::SavingReport, modified, None) {
        return Outcome {
            stage: Stage::Failed,
            modified,
            reason: Some(e),
        };
    }
    if let Err(e) = backend.checkpoint(Stage::Completed, modified, None) {
        return Outcome {
            stage: Stage::Failed,
            modified,
            reason: Some(e),
        };
    }
    Outcome {
        stage: Stage::Completed,
        modified,
        reason: None,
    }
}

// Bounded binary copying and read-back comparison, also usable with disposable test streams.
pub fn copy_exact<R: std::io::Read, W: std::io::Write>(
    input: &mut R,
    output: &mut W,
    size: u64,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    let mut buf = vec![0u8; 1024 * 1024];
    let mut done = 0u64;
    while done < size {
        let n = (size - done).min(buf.len() as u64) as usize;
        input
            .read_exact(&mut buf[..n])
            .map_err(|e| format!("source read at {done}: {e}"))?;
        output
            .write_all(&buf[..n])
            .map_err(|e| format!("destination write at {done}: {e}"))?;
        done += n as u64;
        progress(done);
    }
    output.flush().map_err(|e| e.to_string())
}
pub fn compare_exact<A: std::io::Read, B: std::io::Read>(
    a: &mut A,
    b: &mut B,
    size: u64,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    let mut x = vec![0u8; 1024 * 1024];
    let mut y = vec![0u8; x.len()];
    let mut done = 0;
    while done < size {
        let n = (size - done).min(x.len() as u64) as usize;
        a.read_exact(&mut x[..n]).map_err(|e| e.to_string())?;
        b.read_exact(&mut y[..n]).map_err(|e| e.to_string())?;
        if x[..n] != y[..n] {
            return Err(format!("read-back mismatch near byte {done}"));
        }
        done += n as u64;
        progress(done);
    }
    Ok(())
}

pub fn run_id() -> String {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{}-{}-{}",
        t.as_secs(),
        std::process::id(),
        t.subsec_nanos()
    )
}

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(test)]
mod tests;
#[cfg(target_os = "linux")]
pub mod service {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc, Arc,
    };
    pub enum Event {
        Progress(Progress),
        Done(Outcome, Option<(String, PathBuf)>),
        Shutdown(Result<(), String>),
    }
    pub struct Manager {
        rx: Option<mpsc::Receiver<Event>>,
        gate: Arc<AtomicU8>,
        cancel: Arc<AtomicBool>,
    }
    impl Manager {
        pub fn new() -> Self {
            Self {
                rx: None,
                gate: Arc::new(AtomicU8::new(0)),
                cancel: Arc::new(AtomicBool::new(false)),
            }
        }
        pub fn running(&self) -> bool {
            self.rx.is_some()
        }
        pub fn start(&mut self, report: Report, confirmed: bool) -> Result<(), String> {
            if self.running() || !confirmed || !report.passed() {
                return Err("flashing not authorized".into());
            }
            self.gate = Arc::new(AtomicU8::new(0));
            self.cancel = Arc::new(AtomicBool::new(false));
            let gate = self.gate.clone();
            let cancel = self.cancel.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let notify = |p| {
                        let _ = tx.send(Event::Progress(p));
                    };
                    let mut backend = match linux::Linux::open(&report, confirmed, &notify, cancel)
                    {
                        Ok(b) => b,
                        Err(e) => {
                            return (
                                Outcome {
                                    stage: Stage::Failed,
                                    modified: false,
                                    reason: Some(e),
                                },
                                None,
                            )
                        }
                    };
                    if gate
                        .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        return (
                            Outcome {
                                stage: Stage::Failed,
                                modified: false,
                                reason: Some("Cancelled before writing".into()),
                            },
                            None,
                        );
                    }
                    let id = backend.id().to_owned();
                    let path = backend.artifact().to_path_buf();
                    let mut outcome = execute(&mut backend, &notify);
                    if outcome.stage == Stage::Completed {
                        outcome.reason = backend.boot_notice.clone();
                    }
                    (outcome, Some((id, path)))
                }));
                let (outcome, artifact) = result.unwrap_or_else(|_| {
                    (
                        Outcome {
                            stage: Stage::Failed,
                            modified: true,
                            reason: Some("worker terminated; target may be incomplete".into()),
                        },
                        None,
                    )
                });
                let _ = tx.send(Event::Done(outcome, artifact));
            });
            self.rx = Some(rx);
            Ok(())
        }
        pub fn cancel_preflight(&self) -> bool {
            if self.running()
                && self
                    .gate
                    .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                self.cancel.store(true, Ordering::SeqCst);
                true
            } else {
                false
            }
        }
        pub fn shutdown(&mut self, artifact: PathBuf) -> Result<(), String> {
            if self.running() {
                return Err("operation active".into());
            }
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let result = super::shutdown::request(&artifact);
                let _ = tx.send(Event::Shutdown(result));
            });
            self.rx = Some(rx);
            Ok(())
        }
        pub fn poll(&mut self) -> Vec<Event> {
            let mut events = Vec::new();
            let mut done = false;
            if let Some(rx) = &self.rx {
                while let Ok(e) = rx.try_recv() {
                    done = matches!(e, Event::Done(..) | Event::Shutdown(..));
                    events.push(e);
                    if done {
                        break;
                    }
                }
            }
            if done {
                self.rx = None;
            }
            events
        }
    }
}
#[cfg(any(target_os = "linux", test))]
pub(crate) mod shutdown;

#[cfg(test)]
pub(crate) fn test_stamp(n: u8) -> SourceStamp {
    let file = FileStamp {
        path: "test-image".into(),
        len: 1,
        modified: UNIX_EPOCH,
        device: 1,
        inode: 1,
    };
    SourceStamp {
        manifest: vec![n],
        raw: file,
        backup: None,
    }
}
