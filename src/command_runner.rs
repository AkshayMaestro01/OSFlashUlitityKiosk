use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

pub trait Runner {
    fn run(&self, program: &str, args: &[String], timeout: Duration) -> Result<Output, String>;
}

pub struct SystemRunner {
    pub cancelled: Arc<AtomicBool>,
}

fn read_pipe(mut pipe: impl Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    pipe.by_ref()
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("command output limit exceeded".into());
    }
    String::from_utf8(bytes).map_err(|_| "command output is not UTF-8".into())
}

impl Runner for SystemRunner {
    fn run(&self, program: &str, args: &[String], timeout: Duration) -> Result<Output, String> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        let stdout = child.stdout.take().ok_or("missing stdout pipe")?;
        let stderr = child.stderr.take().ok_or("missing stderr pipe")?;
        let out = std::thread::spawn(move || read_pipe(stdout));
        let err = std::thread::spawn(move || read_pipe(stderr));
        let start = Instant::now();
        let status = loop {
            if self.cancelled.load(Ordering::Relaxed) || start.elapsed() >= timeout {
                let reason = if self.cancelled.load(Ordering::Relaxed) {
                    "cancelled"
                } else {
                    "timed out"
                };
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} {reason}"));
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => std::thread::sleep(Duration::from_millis(30)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e.to_string());
                }
            }
        };
        Ok(Output {
            stdout: out.join().map_err(|_| "stdout reader failed")??,
            stderr: err.join().map_err(|_| "stderr reader failed")??,
            code: status.code(),
        })
    }
}

pub fn checked(
    r: &dyn Runner,
    program: &str,
    args: &[&str],
    seconds: u64,
) -> Result<String, String> {
    let args = args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let out = r.run(program, &args, Duration::from_secs(seconds))?;
    if out.code != Some(0) {
        return Err(format!(
            "{program} exited {:?}: {}",
            out.code,
            out.stderr.trim()
        ));
    }
    let stderr = out.stderr.to_ascii_lowercase();
    if ["error", "failed", "corrupt", "warning"]
        .iter()
        .any(|word| stderr.contains(word))
    {
        return Err(format!("{program}: {}", out.stderr.trim()));
    }
    Ok(out.stdout)
}
