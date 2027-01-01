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
    windows_backup: Option<FileStamp>,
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
        let windows_backup = image
            .windows_backup
            .as_ref()
            .map(|b| FileStamp::read(&image_catalog::checked_file(image, &b.filename, b.bytes)?))
            .transpose()?;
        Ok(Self {
            manifest,
            raw,
            backup,
            windows_backup,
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
    if approved.image_directory != fresh.image_directory
        || approved.source_stamp.is_none()
        || approved.source_stamp != fresh.source_stamp
    {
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
            let failure = format!("{}: {e}", stage.name());
            let reason = match backend.checkpoint(Stage::Failed, modified, Some(&failure)) {
                Ok(()) => failure,
                Err(j) => format!("{failure}; journal failure: {j}"),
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

// A dirty/check flag alone cannot establish that a volume is healthy.
// Permit the scheduled-check path only for an explicitly approved, independently
// hashed image. A successful read-only ntfsresize check is still mandatory.
pub fn scheduled_check_allowed(
    diagnostic: &str,
    approved: bool,
    expected: Option<&str>,
    written: Option<[u8; 32]>,
) -> bool {
    if !approved
        || [
            "hibernat",
            "corrupt",
            "inconsistent",
            "unclean",
            "bad sector",
            "input/output",
        ]
        .iter()
        .any(|word| diagnostic.to_ascii_lowercase().contains(word))
        || !diagnostic
            .lines()
            .any(|line| line.trim() == "Volume is scheduled for check.")
    {
        return false;
    }
    let (Some(expected), Some(written)) = (expected, written) else {
        return false;
    };
    let actual = written
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    expected.len() == 64 && expected.eq_ignore_ascii_case(&actual)
}

// Optional offline bundle format. Each 1 MiB block is stored as either a
// zero marker or a literal block. The reconstructed stream is checked against
// the independently recorded RAW SHA-256 before proceeding.
pub struct SparseReader<R> {
    input: R,
    remaining: u64,
    block: Vec<u8>,
    offset: usize,
}
impl<R: std::io::Read> SparseReader<R> {
    pub fn new(mut input: R, expected_size: u64) -> std::io::Result<Self> {
        use std::io::{Error, ErrorKind};
        let mut header = [0u8; 16];
        input.read_exact(&mut header)?;
        if &header[..8] != b"OSFSB001"
            || u64::from_le_bytes(header[8..].try_into().unwrap()) != expected_size
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "invalid sparse bundle header or size",
            ));
        }
        Ok(Self {
            input,
            remaining: expected_size,
            block: Vec::new(),
            offset: 0,
        })
    }
}
impl<R: std::io::Read> std::io::Read for SparseReader<R> {
    fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Error, ErrorKind};
        if dst.is_empty() {
            return Ok(0);
        }
        if self.offset == self.block.len() {
            if self.remaining == 0 {
                return Ok(0);
            }
            let n = self.remaining.min(1024 * 1024) as usize;
            let mut tag = [0];
            self.input.read_exact(&mut tag)?;
            self.block.resize(n, 0);
            match tag[0] {
                0 => self.block.fill(0),
                1 => self.input.read_exact(&mut self.block)?,
                _ => {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "invalid sparse block tag",
                    ))
                }
            }
            self.remaining -= n as u64;
            self.offset = 0;
            if self.remaining == 0 {
                let mut extra = [0];
                if self.input.read(&mut extra)? != 0 {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "trailing sparse bundle data",
                    ));
                }
            }
        }
        let n = dst.len().min(self.block.len() - self.offset);
        dst[..n].copy_from_slice(&self.block[self.offset..self.offset + n]);
        self.offset += n;
        Ok(n)
    }
}

// Read ahead from slow source media while the target is being written.
// A bounded queue keeps memory use predictable on small IPCs.
pub fn stream_digest<R: std::io::Read + Send>(
    mut input: R,
    size: u64,
    mut consume: impl FnMut(&[u8], u64) -> Result<(), String>,
) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    use std::sync::mpsc::sync_channel;
    std::thread::scope(|scope| {
        let (tx, rx) = sync_channel::<Vec<u8>>(2);
        let reader = scope.spawn(move || -> Result<[u8; 32], String> {
            let mut hash = Sha256::new();
            let mut done = 0;
            while done < size {
                let mut block = vec![0; (size - done).min(8 * 1024 * 1024) as usize];
                input
                    .read_exact(&mut block)
                    .map_err(|e| format!("source read at {done}: {e}"))?;
                hash.update(&block);
                done += block.len() as u64;
                tx.send(block)
                    .map_err(|_| "target writer stopped".to_string())?;
            }
            Ok(hash.finalize().into())
        });
        let result = (|| -> Result<(), String> {
            let mut done = 0;
            for block in &rx {
                consume(&block, done)?;
                done += block.len() as u64;
            }
            if done != size {
                return Err(format!("source ended at {done} of {size} bytes"));
            }
            Ok(())
        })();
        drop(rx);
        let digest = reader
            .join()
            .map_err(|_| "source reader terminated".to_string())?;
        if let Err(e) = &digest {
            if e.starts_with("source read") {
                return Err(e.clone());
            }
        }
        result?;
        digest
    })
}

// Hash an exact-length stream without rereading the source image.
pub fn read_digest<R: std::io::Read>(
    input: &mut R,
    size: u64,
    mut progress: impl FnMut(u64) -> Result<(), String>,
) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut buf = vec![0; 8 * 1024 * 1024];
    let mut done = 0;
    while done < size {
        let n = (size - done).min(buf.len() as u64) as usize;
        input
            .read_exact(&mut buf[..n])
            .map_err(|e| format!("read-back at {done}: {e}"))?;
        hash.update(&buf[..n]);
        done += n as u64;
        progress(done)?;
    }
    Ok(hash.finalize().into())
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
        windows_backup: None,
    }
}
