use super::*;
use crate::{
    command_runner::{Runner, SystemRunner},
    disk::{self, Disk},
    partition_plan::{DataMode, PartitionPlan, Role},
    validation::{self, Request},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};

fn command(r: &dyn Runner, program: &str, args: &[String]) -> Result<String, String> {
    let out = r.run(program, args, Duration::from_secs(86400))?;
    if out.code != Some(0) {
        return Err(format!(
            "{program} {:?}: {} {}",
            args, out.stdout, out.stderr
        ));
    }
    let stdout = out.stdout.trim_end();
    let stderr = out.stderr.trim_end();
    Ok(if stderr.is_empty() {
        stdout.to_owned()
    } else {
        format!("{stdout}\n{stderr}")
    })
}
fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).into()).collect()
}
fn read_num(p: impl AsRef<Path>) -> Result<u64, String> {
    fs::read_to_string(p)
        .map_err(|e| e.to_string())?
        .trim()
        .parse()
        .map_err(|e: std::num::ParseIntError| e.to_string())
}
fn dev_id(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.rdev()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}
fn same_fs(a: &Path, b: &Path) -> Result<(), String> {
    let ma = fs::symlink_metadata(a).map_err(|e| e.to_string())?;
    let mb = fs::symlink_metadata(b).map_err(|e| e.to_string())?;
    if mb.file_type().is_symlink() {
        return Err("symlink in report storage".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if ma.dev() != mb.dev() {
            return Err("report storage crosses filesystem".into());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = ma;
    }
    Ok(())
}
fn durable_dir(p: &Path) -> Result<(), String> {
    File::open(p)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}
fn safe_dir(root: &Path, components: &[&str]) -> Result<PathBuf, String> {
    let mut p = root.to_path_buf();
    for c in components {
        p.push(c);
        if !p.exists() {
            fs::create_dir(&p).map_err(|e| e.to_string())?;
            durable_dir(p.parent().ok_or("missing parent")?)?;
        }
        same_fs(root, &p)?;
        if !p.is_dir()
            || !p
                .canonicalize()
                .map_err(|e| e.to_string())?
                .starts_with(root)
        {
            return Err("unsafe report directory".into());
        }
    }
    Ok(p)
}

pub struct Linux {
    runner: SystemRunner,
    target: Disk,
    plan: PartitionPlan,
    image: Image,
    stamp: SourceStamp,
    disk: File,
    rdev: u64,
    diskseq: u64,
    raw: File,
    sparse: Option<File>,
    raw_digest: Option<[u8; 32]>,
    source_guid: String,
    data_guid: String,
    journal: File,
    artifact: PathBuf,
    workspace_root: PathBuf,
    id: String,
    validation_id: String,
    started: Instant,
    stage_started: Option<(Stage, Instant)>,
    pub diagnostics: Vec<String>,
    pub boot_notice: Option<String>,
}
impl Linux {
    pub fn open(
        approved: &Report,
        confirmed: bool,
        notify: &dyn Fn(Progress),
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        if !confirmed || !approved.passed() {
            return Err("confirmation and passed validation required".into());
        }
        notify(Progress {
            stage: Stage::PreflightValidation,
            bytes: 0,
            total: None,
            elapsed_ms: 0,
        });
        let runner = SystemRunner {
            cancelled: cancel.clone(),
        };
        let root = image_catalog::data_dir();
        let fresh = validation::run(
            Request {
                image_root: root.clone(),
                image_directory: approved.image_directory.clone(),
                target: approved.target.clone(),
                mode: approved.mode,
            },
            &runner,
            &cancel,
            &|_| {},
        );
        authorize(confirmed, approved, &fresh)?;
        let image = image_catalog::load_named(&root, &approved.image_directory)?;
        let mut tools = vec![
            "sgdisk",
            "blockdev",
            "lsblk",
            "findmnt",
            "swapon",
            "wipefs",
            "partprobe",
            "ntfsresize",
            "ntfsinfo",
            "ntfsls",
            "ntfsfix",
            "mount",
            "umount",
            "systemctl",
            "sync",
            "df",
            "blkid",
            "efibootmgr",
        ];
        match image.policy.data_mode {
            DataMode::CreateEmpty => tools.push("mkfs.ntfs"),
            DataMode::RestoreBackup => tools.push("ntfsclone"),
        }
        if image.windows_backup.is_some() && !tools.contains(&"ntfsclone") {
            tools.push("ntfsclone");
        }
        for tool in tools {
            if !std::env::var_os("PATH")
                .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
            {
                return Err(format!("required utility missing: {tool}"));
            }
        }
        let stamp = SourceStamp::capture(&image)?;
        if Some(&stamp) != fresh.source_stamp.as_ref() {
            return Err("source changed after preflight".into());
        }
        if std::env::var_os("OSFLASH_ALLOW_SCHEDULED_NTFS_CHECK").as_deref()
            == Some(std::ffi::OsStr::new("1"))
            && image.raw_sha.is_none()
        {
            return Err("scheduled-check approval requires a trusted manifest image SHA-256; target untouched".into());
        }
        let raw_path = image_catalog::checked_file(&image, &image.raw, image.raw_bytes)?;
        let raw = File::open(&raw_path).map_err(|e| e.to_string())?;
        let sparse = if std::env::var_os("OSFLASH_USE_SPARSE").as_deref()
            == Some(std::ffi::OsStr::new("1"))
        {
            let expected = image
                .raw_sha
                .as_ref()
                .ok_or("sparse mode requires trusted manifest image SHA-256")?;
            let bundle_path = PathBuf::from(format!("{}.osfs", raw_path.display()))
                .canonicalize()
                .map_err(|e| format!("sparse bundle: {e}"))?;
            if !bundle_path.starts_with(&image.directory) || !bundle_path.is_file() {
                return Err(
                    "sparse bundle must be a regular file inside the image directory".into(),
                );
            }
            let mut file = File::open(bundle_path).map_err(|e| e.to_string())?;
            let mut reader = SparseReader::new(
                file.try_clone().map_err(|e| e.to_string())?,
                image.raw_bytes,
            )
            .map_err(|e| e.to_string())?;
            let digest = read_digest(&mut reader, image.raw_bytes, |_| {
                if runner.cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                    Err("cancelled".into())
                } else {
                    Ok(())
                }
            })?;
            let actual = digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            if !actual.eq_ignore_ascii_case(expected) {
                return Err("sparse bundle SHA-256 differs from manifest; target untouched".into());
            }
            drop(reader);
            file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            Some(file)
        } else {
            None
        };
        let target = approved.target.clone();
        let plan = approved.plan.clone().ok_or("missing plan")?;
        let sys = PathBuf::from("/sys/dev/block").join(&target.major_minor);
        let diskseq = read_num(sys.join("diskseq"))?;
        let disk = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&target.path)
            .map_err(|e| e.to_string())?;
        let meta = disk.metadata().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            if !meta.file_type().is_block_device() {
                return Err("target is not a block device".into());
            }
            unsafe extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            use std::os::fd::AsRawFd;
            if unsafe { flock(disk.as_raw_fd(), 2 | 4) } != 0 {
                return Err("target lock unavailable".into());
            }
        }
        let rdev = dev_id(&meta);
        let print = command(
            &runner,
            "sgdisk",
            &["--print".into(), raw_path.display().to_string()],
        )?;
        let source_guid = print
            .lines()
            .find_map(|l| l.strip_prefix("Disk identifier (GUID):"))
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| crate::partition_plan::valid_guid(s))
            .ok_or("source disk GUID unavailable")?;
        let workspace_root = crate::workspace::report_root(&image.root, &runner)?;
        let dir = safe_dir(&workspace_root, &["Backups", "FlashReports"])?;
        // Scratch includes raw system partitions plus room for metadata and reports.
        let required = image
            .partitions
            .iter()
            .filter(|p| p.name != "Windows C")
            .try_fold(64 * 1024 * 1024u64, |sum, p| {
                p.end
                    .checked_sub(p.start)?
                    .checked_add(1)?
                    .checked_mul(512)?
                    .checked_add(sum)
            })
            .ok_or("scratch size overflow")?;
        crate::workspace::check_memory(required)?;
        let free = command(
            &runner,
            "df",
            &[
                "-B1".into(),
                "--output=avail".into(),
                dir.display().to_string(),
            ],
        )?
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .parse::<u64>()
        .map_err(|_| "invalid free space")?;
        if free < required {
            return Err("insufficient durable scratch space".into());
        }
        let id = run_id();
        let artifact = dir.join(&id);
        fs::create_dir(&artifact).map_err(|e| e.to_string())?;
        durable_dir(&dir)?;
        let journal = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(artifact.join("journal.jsonl"))
            .map_err(|e| e.to_string())?;
        durable_dir(&artifact)?;
        let manifest = artifact.join("source-manifest.json");
        let mut manifest_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(manifest)
            .map_err(|e| e.to_string())?;
        manifest_file
            .write_all(&stamp.manifest)
            .and_then(|_| manifest_file.sync_all())
            .map_err(|e| e.to_string())?;
        let snapshot = artifact.join("approved-validation.json");
        let mut saved = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(snapshot)
            .map_err(|e| e.to_string())?;
        saved
            .write_all(approved.json().as_bytes())
            .and_then(|_| saved.sync_all())
            .map_err(|e| e.to_string())?;
        durable_dir(&artifact)?;
        let data_guid = fs::read_to_string("/proc/sys/kernel/random/uuid")
            .map_err(|e| e.to_string())?
            .trim()
            .to_ascii_uppercase();
        if !crate::partition_plan::valid_guid(&data_guid)
            || plan
                .partitions
                .iter()
                .any(|p| p.unique_guid.as_ref() == Some(&data_guid))
        {
            return Err("unable to allocate unique Data GUID".into());
        }
        let mut identities = std::collections::BTreeSet::new();
        identities.insert(source_guid.clone());
        if !identities.insert(data_guid.clone()) {
            return Err("Data GUID conflicts with source disk GUID".into());
        }
        for p in plan.partitions.iter().filter(|p| p.role != Role::Data) {
            let guid = p
                .unique_guid
                .as_ref()
                .ok_or("source GPT identity unavailable")?;
            let name = p.gpt_name.as_ref().ok_or("source GPT name unavailable")?;
            if !crate::partition_plan::valid_guid(guid)
                || !identities.insert(guid.to_ascii_uppercase())
                || !name.is_ascii()
                || name.len() > 36
                || name.bytes().any(|b| b < 32 || b == 127)
            {
                return Err("unsupported or duplicate source GPT identity/name".into());
            }
        }
        let mut this = Self {
            runner,
            target,
            plan,
            image,
            stamp,
            disk,
            rdev,
            diskseq,
            raw,
            sparse,
            raw_digest: None,
            source_guid,
            data_guid,
            journal,
            artifact,
            workspace_root,
            id,
            validation_id: approved.id.clone(),
            started: Instant::now(),
            stage_started: None,
            diagnostics: Vec::new(),
            boot_notice: None,
        };
        this.guard()?;
        this.duplicates()?;
        this.checkpoint(Stage::PreflightValidation, false, None)?;
        Ok(this)
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn artifact(&self) -> &Path {
        &self.artifact
    }
    fn guard(&self) -> Result<(), String> {
        if crate::workspace::report_root(&self.image.root, &self.runner)? != self.workspace_root {
            return Err("report workspace changed".into());
        }
        let meta = fs::metadata(&self.target.path).map_err(|e| e.to_string())?;
        if dev_id(&meta) != self.rdev
            || read_num(
                PathBuf::from("/sys/dev/block")
                    .join(&self.target.major_minor)
                    .join("diskseq"),
            )? != self.diskseq
        {
            return Err("target device changed".into());
        }
        let nodes = disk::topology(&self.runner)?;
        disk::verify_identity(&self.runner, &nodes, &self.target)?;
        if !disk::eligible(&nodes, &std::collections::BTreeSet::new())
            .iter()
            .any(|d| d.path == self.target.path)
        {
            return Err("target no longer eligible".into());
        }
        let protected = disk::protected(
            &self.runner,
            &nodes,
            &[
                Path::new("/"),
                self.image.root.as_path(),
                self.image.directory.as_path(),
            ],
        )?;
        if !disk::eligible(&nodes, &protected)
            .iter()
            .any(|d| d.path == self.target.path)
        {
            return Err("protected target".into());
        }
        disk::active_use(&self.runner, &nodes, &self.target)?;
        validation::raid(&self.runner, &self.target)?;
        validation::controller(&nodes, &self.target, &self.image)?;
        Ok(())
    }
    fn duplicates(&self) -> Result<(), String> {
        let out = command(
            &self.runner,
            "lsblk",
            &args(&["--json", "--paths", "--output", "NAME,PTUUID,PARTUUID"]),
        )?;
        let v = crate::json::parse(out.trim())?;
        let nodes = disk::topology(&self.runner)?;
        let mut ids = vec![self.source_guid.to_ascii_lowercase()];
        ids.push(self.data_guid.to_ascii_lowercase());
        ids.extend(
            self.plan
                .partitions
                .iter()
                .filter_map(|p| p.unique_guid.as_ref().map(|g| g.to_ascii_lowercase())),
        );
        fn check(
            v: &crate::json::Value,
            n: &disk::Topology,
            target: &str,
            ids: &[String],
        ) -> Result<(), String> {
            let path = v.get("name").str().unwrap_or("");
            let own = disk::ancestors(n, path).is_ok_and(|a| a.contains(target));
            if !own {
                for key in ["ptuuid", "partuuid"] {
                    if v.get(key)
                        .str()
                        .is_some_and(|id| ids.iter().any(|x| x.eq_ignore_ascii_case(id)))
                    {
                        return Err(format!("duplicate clone identity on {path}; shut down and disconnect conflicting disk"));
                    }
                }
            }
            if let Some(children) = v.get("children").array() {
                for c in children {
                    check(c, n, target, ids)?;
                }
            }
            Ok(())
        }
        for node in v
            .get("blockdevices")
            .array()
            .ok_or("missing disk identities")?
        {
            check(node, &nodes, &self.target.path, &ids)?;
        }
        Ok(())
    }
    fn cmd(&mut self, p: &str, a: Vec<String>) -> Result<String, String> {
        let out = command(&self.runner, p, &a);
        self.diagnostics.push(format!(
            "{p} {a:?}: {}",
            out.as_ref().map_or_else(|e| e.as_str(), |s| s.as_str())
        ));
        out
    }
    fn target_cmd(&mut self, p: &str, mut a: Vec<String>) -> Result<String, String> {
        a.push(self.target.path.clone());
        self.cmd(p, a)
    }
    fn sync(&mut self) -> Result<(), String> {
        self.disk.sync_all().map_err(|e| e.to_string())?;
        self.cmd("sync", vec![])?;
        Ok(())
    }
    fn refresh(&mut self) -> Result<(), String> {
        let path = self.target.path.clone();
        if self
            .cmd("blockdev", vec!["--rereadpt".into(), path.clone()])
            .is_err()
        {
            self.guard()?;
            self.cmd("partprobe", vec![path])?;
        }
        // A global udev settle can wait on unrelated devices indefinitely.
        // Callers instead wait for the selected target's exact geometry.
        Ok(())
    }
    fn wait_partitions(&self, expected: &[(usize, u64, u64)]) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let missing = expected
                .iter()
                .find_map(|&(number, start, end)| self.partition_path(number, start, end).err());
            match missing {
                None => return Ok(()),
                Some(error) if Instant::now() >= deadline => {
                    return Err(format!("target partition discovery timed out: {error}"));
                }
                Some(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    }
    fn partition_path(&self, number: usize, start: u64, end: u64) -> Result<String, String> {
        let nodes = disk::topology(&self.runner)?;
        for n in nodes.values() {
            if n.disk.kind != "part" || !n.parents.contains(&self.target.path) {
                continue;
            }
            let sys = PathBuf::from("/sys/class/block").join(&n.disk.kernel);
            if read_num(sys.join("partition"))? == number as u64
                && read_num(sys.join("start"))? == start
                && read_num(sys.join("size"))? == end - start + 1
                && n.disk.bytes == (end - start + 1) * 512
                && n.mounts.is_empty()
            {
                return Ok(n.disk.path.clone());
            }
        }
        Err(format!(
            "partition {number} kernel geometry or parent mismatch"
        ))
    }
    fn role_path(&self, role: Role) -> Result<String, String> {
        let p = self
            .plan
            .partition(role)
            .ok_or("missing planned partition")?;
        self.partition_path(p.number, p.start, p.end)
    }
    fn transfer(
        &mut self,
        from: &mut File,
        to: &mut File,
        size: u64,
        stage: Stage,
        notify: &dyn Fn(Progress),
    ) -> Result<(), String> {
        let t = Instant::now();
        copy_exact(from, to, size, |bytes| {
            notify(Progress {
                stage,
                bytes,
                total: Some(size),
                elapsed_ms: t.elapsed().as_millis(),
            })
        })?;
        to.sync_all().map_err(|e| e.to_string())
    }
    fn compare(
        &self,
        mut a: File,
        mut b: File,
        size: u64,
        stage: Stage,
        notify: &dyn Fn(Progress),
    ) -> Result<(), String> {
        let t = Instant::now();
        let mut last = Instant::now();
        compare_exact(&mut a, &mut b, size, |bytes| {
            if last.elapsed() < Duration::from_millis(250) && bytes != size {
                return;
            }
            last = Instant::now();
            notify(Progress {
                stage,
                bytes,
                total: Some(size),
                elapsed_ms: t.elapsed().as_millis(),
            })
        })
    }
    fn backup_path(&self, role: Role) -> PathBuf {
        self.artifact
            .join(format!("{}.raw", role.name().replace(' ', "-")))
    }
    fn source_part(&self, index: usize) -> Result<String, String> {
        let p = &self.image.partitions[index];
        self.partition_path(index + 1, p.start, p.end)
    }
    fn save_system(&mut self, notify: &dyn Fn(Progress)) -> Result<(), String> {
        let backup = self.artifact.join("source-gpt.bin");
        self.target_cmd("sgdisk", vec![format!("--backup={}", backup.display())])?;
        File::open(&backup)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        for (idx, role) in [(0, Role::Efi), (1, Role::Msr), (3, Role::Recovery)] {
            let path = self.source_part(idx)?;
            let p = &self.image.partitions[idx];
            let size = (p.end - p.start + 1) * 512;
            let dest = self.backup_path(role);
            let mut src = File::open(&path).map_err(|e| e.to_string())?;
            let mut dst = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)
                .map_err(|e| e.to_string())?;
            self.transfer(
                &mut src,
                &mut dst,
                size,
                Stage::BackingUpSystemPartitions,
                notify,
            )?;
            self.compare(
                File::open(path).map_err(|e| e.to_string())?,
                File::open(dest).map_err(|e| e.to_string())?,
                size,
                Stage::BackingUpSystemPartitions,
                notify,
            )?;
        }
        durable_dir(&self.artifact)
    }
    fn layout_args(&self) -> Result<Vec<String>, String> {
        let mut a = vec!["--delete=3".into(), "--delete=4".into()];
        for p in self.plan.partitions.iter().filter(|p| p.number >= 3) {
            a.push(format!("--new={}:{}:{}", p.number, p.start, p.end));
            a.push(format!("--typecode={}:{}", p.number, p.type_guid));
            let name = p.gpt_name.as_deref().ok_or("missing GPT name")?;
            a.push(format!("--change-name={}:{}", p.number, name));
            if let Some(g) = &p.unique_guid {
                a.push(format!("--partition-guid={}:{}", p.number, g));
            } else if p.role == Role::Data {
                a.push(format!("--partition-guid={}:{}", p.number, self.data_guid));
            } else {
                return Err("missing original partition GUID".into());
            }
            if let Some(flags) = p.attributes {
                a.push(format!("--attributes={}:=:0x{flags:016x}", p.number));
            }
        }
        Ok(a)
    }
    fn verify_table(&self, pretend: bool) -> Result<(), String> {
        let base = if pretend {
            self.layout_args()?
        } else {
            Vec::new()
        };
        for p in &self.plan.partitions {
            let mut a = base.clone();
            if pretend {
                a.insert(0, "--pretend".into());
            }
            a.push(format!("--info={}", p.number));
            a.push(self.target.path.clone());
            let out = command(&self.runner, "sgdisk", &a)?;
            let num = |prefix: &str| {
                out.lines()
                    .find_map(|l| l.strip_prefix(prefix))
                    .and_then(|v| v.split_whitespace().next())
                    .and_then(|v| v.parse::<u64>().ok())
            };
            let field = |prefix: &str| {
                out.lines()
                    .find_map(|l| l.strip_prefix(prefix))
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase()
            };
            if num("First sector:") != Some(p.start)
                || num("Last sector:") != Some(p.end)
                || field("Partition GUID code:").split_whitespace().next()
                    != Some(p.type_guid.as_str())
                || (p.role == Role::Data && field("Partition unique GUID:") != self.data_guid)
                || p.unique_guid
                    .as_ref()
                    .is_some_and(|g| field("Partition unique GUID:") != *g)
                || p.gpt_name.as_ref().is_some_and(|name| {
                    field("Partition name:")
                        != format!(
                            "{}{}{}",
                            char::from(39),
                            name.to_ascii_uppercase(),
                            char::from(39)
                        )
                })
                || p.attributes.is_some_and(|f| {
                    u64::from_str_radix(&field("Attribute flags:"), 16).ok() != Some(f)
                })
            {
                return Err(format!(
                    "GPT geometry or identity mismatch at partition {} (preview={pretend}); expected {}..{} type {}, observed: {out}",
                    p.number, p.start, p.end, p.type_guid
                ));
            }
        }
        Ok(())
    }
    fn ntfs_geometry(&self, path: &str, capacity: u64, expanded: bool) -> Result<(), String> {
        let mut f = File::open(path).map_err(|e| e.to_string())?;
        let mut b = [0u8; 512];
        f.read_exact(&mut b).map_err(|e| e.to_string())?;
        if &b[3..11] != b"NTFS    "
            || u16::from_le_bytes([b[11], b[12]]) != 512
            || b[510..] != [0x55, 0xaa]
        {
            return Err("invalid NTFS boot sector".into());
        }
        let sectors = u64::from_le_bytes(b[40..48].try_into().map_err(|_| "NTFS size")?);
        let bytes = sectors
            .checked_add(1)
            .and_then(|n| n.checked_mul(512))
            .ok_or("NTFS size overflow")?;
        if bytes > capacity || bytes == 0 || (expanded && capacity - bytes > 1048576) {
            return Err("NTFS geometry mismatch".into());
        }
        Ok(())
    }
}

impl Backend for Linux {
    fn checkpoint(
        &mut self,
        stage: Stage,
        modified: bool,
        reason: Option<&str>,
    ) -> Result<(), String> {
        let q = crate::json::quote;
        if let Some((previous, start)) = self.stage_started.take() {
            let status = if stage == Stage::Failed {
                "Failed"
            } else {
                "Completed"
            };
            let line = format!(
                "{{\"run_id\":{},\"stage\":{},\"status\":{},\"duration_ms\":{}}}\n",
                q(&self.id),
                q(previous.name()),
                q(status),
                start.elapsed().as_millis()
            );
            self.journal
                .write_all(line.as_bytes())
                .and_then(|_| self.journal.sync_all())
                .map_err(|e| e.to_string())?;
        }
        let line=format!("{{\"run_id\":{},\"validation_id\":{},\"stage\":{},\"status\":\"Started\",\"target\":{},\"target_serial\":{},\"raid_uuid\":{},\"planner_version\":{},\"data_mode\":{},\"modified\":{},\"elapsed_ms\":{},\"reason\":{},\"diagnostics\":{}}}\n",
            q(&self.id),q(&self.validation_id),q(stage.name()),q(&self.target.path),q(&self.target.serial),
            q(&self.target.raid_uuid),self.plan.planner_version,q(self.plan.data_mode.name()),modified,
            self.started.elapsed().as_millis(),reason.map_or("null".into(),q),q(&self.diagnostics.join("\n")));
        self.journal
            .write_all(line.as_bytes())
            .and_then(|_| self.journal.sync_all())
            .map_err(|e| e.to_string())?;
        self.diagnostics.clear();
        if matches!(stage, Stage::Completed | Stage::Failed) {
            let summary=format!("{{\"run_id\":{},\"validation_id\":{},\"stage\":{},\"modified\":{},\"target\":{},\"planner_version\":{},\"data_mode\":{},\"duration_ms\":{},\"reason\":{},\"windows_first_boot\":\"Not tested\",\"winre\":\"Verification pending\",\"windows_consistency_check\":\"Verify on first boot\"}}\n",
                q(&self.id),q(&self.validation_id),q(stage.name()),modified,q(&self.target.path),
                self.plan.planner_version,q(self.plan.data_mode.name()),self.started.elapsed().as_millis(),reason.map_or("null".into(),q));
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.artifact.join("outcome.json"))
                .map_err(|e| e.to_string())?;
            file.write_all(summary.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|e| e.to_string())?;
            durable_dir(&self.artifact)?;
        } else {
            self.stage_started = Some((stage, Instant::now()));
        }
        Ok(())
    }
    fn perform(&mut self, stage: Stage, notify: &dyn Fn(Progress)) -> Result<(), String> {
        self.guard()?;
        match stage {
            Stage::PreparingTarget => {
                if SourceStamp::capture(&self.image)? != self.stamp {
                    return Err("source changed".into());
                }
                self.duplicates()?;
                self.cmd("wipefs", vec!["--no-act".into(), self.target.path.clone()])?;
                let probe = self.runner.run(
                    "sgdisk",
                    &["--print".into(), self.target.path.clone()],
                    Duration::from_secs(60),
                )?;
                if !matches!(probe.code, Some(0 | 2 | 3))
                    || probe
                        .stderr
                        .to_ascii_lowercase()
                        .contains("input/output error")
                {
                    return Err(format!("target GPT inspection failed: {}", probe.stderr));
                }
                if probe.code == Some(0)
                    && probe.stdout.contains("Disk identifier (GUID):")
                    && !probe.stderr.to_ascii_lowercase().contains("invalid")
                {
                    let file = self.artifact.join("previous-gpt.bin");
                    self.target_cmd("sgdisk", vec![format!("--backup={}", file.display())])?;
                    File::open(file)
                        .and_then(|f| f.sync_all())
                        .map_err(|e| e.to_string())?;
                }
                self.guard()?;
                self.target_cmd("sgdisk", args(&["--zap-all"]))?;
                self.sync()?;
                self.target_cmd("blockdev", args(&["--rereadpt"]))?;
            }
            Stage::WritingRawImage => {
                self.raw
                    .seek(SeekFrom::Start(0))
                    .map_err(|e| e.to_string())?;
                self.disk
                    .seek(SeekFrom::Start(0))
                    .map_err(|e| e.to_string())?;
                let size = self.image.raw_bytes;
                let source: Box<dyn Read + Send> = if let Some(bundle) = self.sparse.as_mut() {
                    bundle.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
                    Box::new(
                        SparseReader::new(bundle.try_clone().map_err(|e| e.to_string())?, size)
                            .map_err(|e| e.to_string())?,
                    )
                } else {
                    Box::new(self.raw.try_clone().map_err(|e| e.to_string())?)
                };
                let t = Instant::now();
                let mut last = Instant::now();
                let digest = stream_digest(source, size, |block, offset| {
                    self.disk
                        .write_all(block)
                        .map_err(|e| format!("target write at {offset}: {e}"))?;
                    let done = offset + block.len() as u64;
                    if last.elapsed() >= Duration::from_secs(2) || done == size {
                        self.guard()?;
                        notify(Progress {
                            stage,
                            bytes: done,
                            total: Some(size),
                            elapsed_ms: t.elapsed().as_millis(),
                        });
                        last = Instant::now();
                    }
                    Ok(())
                })?;
                self.sync()?;
                if let Some(expected) = &self.image.raw_sha {
                    let actual = digest
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>();
                    if !actual.eq_ignore_ascii_case(expected) {
                        return Err("written source SHA-256 differs from manifest".into());
                    }
                }
                self.diagnostics.push(format!(
                    "RAW source SHA-256: {}",
                    digest
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                ));
                self.raw_digest = Some(digest);
            }
            Stage::VerifyingRawImage => {
                let expected = self.raw_digest.ok_or("missing source digest")?;
                let mut target = self.disk.try_clone().map_err(|e| e.to_string())?;
                target.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
                let t = Instant::now();
                let mut last = Instant::now();
                let actual = read_digest(&mut target, self.image.raw_bytes, |bytes| {
                    if last.elapsed() >= Duration::from_secs(2) || bytes == self.image.raw_bytes {
                        self.guard()?;
                        notify(Progress {
                            stage,
                            bytes,
                            total: Some(self.image.raw_bytes),
                            elapsed_ms: t.elapsed().as_millis(),
                        });
                        last = Instant::now();
                    }
                    Ok(())
                })?;
                if actual != expected {
                    return Err("target read-back SHA-256 mismatch".into());
                }
                self.diagnostics
                    .push("Full target read-back SHA-256 matched source stream".into());
            }
            Stage::RepairingGpt => {
                self.target_cmd("sgdisk", args(&["--move-second-header"]))?;
                self.sync()?;
                let verify = self.target_cmd("sgdisk", args(&["--verify"]))?;
                if !verify.contains("No problems found") {
                    return Err(verify);
                }
                self.refresh()?;
                let expected = self
                    .image
                    .partitions
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i + 1, p.start, p.end))
                    .collect::<Vec<_>>();
                self.wait_partitions(&expected)?;
            }
            Stage::BackingUpSystemPartitions => self.save_system(notify)?,
            Stage::ReallocatingPartitions => {
                let a = self.layout_args()?;
                self.verify_table(true)?;
                self.guard()?;
                self.target_cmd("sgdisk", a)?;
                self.sync()?;
                let verify = self.target_cmd("sgdisk", args(&["--verify"]))?;
                if !verify.contains("No problems found") {
                    return Err(verify);
                }
                self.refresh()?;
                let expected = self
                    .plan
                    .partitions
                    .iter()
                    .map(|p| (p.number, p.start, p.end))
                    .collect::<Vec<_>>();
                self.wait_partitions(&expected)?;
                self.verify_table(false)?;
            }
            Stage::RestoringRecovery => {
                let path = self.role_path(Role::Recovery)?;
                let size = self
                    .plan
                    .partition(Role::Recovery)
                    .ok_or("recovery")?
                    .size_bytes;
                let mut src =
                    File::open(self.backup_path(Role::Recovery)).map_err(|e| e.to_string())?;
                let mut dst = OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .map_err(|e| e.to_string())?;
                self.transfer(&mut src, &mut dst, size, stage, notify)?;
                self.compare(
                    File::open(self.backup_path(Role::Recovery)).map_err(|e| e.to_string())?,
                    File::open(path).map_err(|e| e.to_string())?,
                    size,
                    stage,
                    notify,
                )?;
                for role in [Role::Efi, Role::Msr] {
                    let size = self
                        .plan
                        .partition(role)
                        .ok_or("system partition")?
                        .size_bytes;
                    self.compare(
                        File::open(self.backup_path(role)).map_err(|e| e.to_string())?,
                        File::open(self.role_path(role)?).map_err(|e| e.to_string())?,
                        size,
                        stage,
                        notify,
                    )?;
                }
            }
            Stage::ExpandingWindows => {
                let path = self.role_path(Role::Windows)?;
                let size = self.plan.planned_windows_bytes;
                if let Some(win) = &self.image.windows_backup {
                    if size < win.minimum_partition_bytes {
                        return Err("Windows target is smaller than the captured filesystem".into());
                    }
                    let src = image_catalog::checked_file(&self.image, &win.filename, win.bytes)?;
                    self.guard()?;
                    self.role_path(Role::Windows)?;
                    self.cmd(
                        "ntfsclone",
                        vec![
                            "--restore-image".into(),
                            "--overwrite".into(),
                            path.clone(),
                            src.display().to_string(),
                        ],
                    )?;
                    self.sync()?;
                    if self.ntfs_geometry(&path, size, true).is_ok() {
                        self.cmd("ntfsinfo", vec!["-m".into(), path])?;
                        return Ok(());
                    }
                }
                self.ntfs_geometry(&path, size, false)?;
                let info = self.cmd("ntfsinfo", vec!["-m".into(), path.clone()]);
                let scheduled = match info {
                    Ok(_) => false,
                    Err(ref error) if scheduled_check_allowed(
                        error,
                        std::env::var_os("OSFLASH_ALLOW_SCHEDULED_NTFS_CHECK").as_deref() == Some(std::ffi::OsStr::new("1")),
                        self.image.raw_sha.as_deref(),
                        self.raw_digest,
                    ) => {
                        self.diagnostics.push("Operator approved scheduled-check image; read-only resize checks required".into());
                        self.cmd("ntfsinfo", vec!["--force".into(), "-m".into(), path.clone()])?;
                        true
                    }
                    Err(error) => return Err(format!("{error}. Verify and recapture a clean Windows image, or review the documented scheduled-check policy")),
                };
                let mut info_args = vec!["--info".into(), "--no-action".into()];
                if scheduled {
                    info_args.push("--force".into());
                }
                info_args.push(path.clone());
                self.cmd("ntfsresize", info_args)?;
                let mut test_args = vec!["--no-action".into(), "--size".into(), size.to_string()];
                if scheduled {
                    test_args.push("--force".into());
                }
                test_args.push(path.clone());
                self.cmd("ntfsresize", test_args)?;
                self.guard()?;
                self.role_path(Role::Windows)?;
                let mut resize_args = vec!["--force".into()];
                // A dirty volume consumes one force flag for the check and
                // another for the noninteractive confirmation.
                if scheduled {
                    resize_args.push("--force".into());
                }
                resize_args.extend(["--size".into(), size.to_string(), path.clone()]);
                self.cmd("ntfsresize", resize_args)?;
                self.sync()?;
                self.ntfs_geometry(&path, size, true)?;
            }
            Stage::ProvisioningData => {
                let path = self.role_path(Role::Data)?;
                self.cmd("wipefs", vec!["--no-act".into(), path.clone()])?;
                self.guard()?;
                self.role_path(Role::Data)?;
                match self.plan.data_mode {
                    DataMode::CreateEmpty => {
                        self.cmd("wipefs", vec!["--all".into(), path.clone()])?;
                        self.cmd(
                            "mkfs.ntfs",
                            vec![
                                "-Q".into(),
                                "-L".into(),
                                self.image.policy.data_label.clone(),
                                path.clone(),
                            ],
                        )?;
                    }
                    DataMode::RestoreBackup => {
                        let b = self.image.backup.as_ref().ok_or("backup missing")?;
                        if self.plan.planned_data_bytes < b.minimum_partition_bytes {
                            return Err("Data too small".into());
                        }
                        let src = image_catalog::checked_file(&self.image, &b.filename, b.bytes)?;
                        self.cmd(
                            "ntfsclone",
                            vec![
                                "--restore-image".into(),
                                "--overwrite".into(),
                                path.clone(),
                                src.display().to_string(),
                            ],
                        )?;
                        self.ntfs_geometry(&path, self.plan.planned_data_bytes, false)?;
                        if self
                            .ntfs_geometry(&path, self.plan.planned_data_bytes, true)
                            .is_ok()
                        {
                            self.sync()?;
                            return Ok(());
                        }
                        self.cmd(
                            "ntfsresize",
                            vec![
                                "--no-action".into(),
                                "--size".into(),
                                self.plan.planned_data_bytes.to_string(),
                                path.clone(),
                            ],
                        )?;
                        self.guard()?;
                        self.role_path(Role::Data)?;
                        self.cmd(
                            "ntfsresize",
                            vec![
                                "--force".into(),
                                "--size".into(),
                                self.plan.planned_data_bytes.to_string(),
                                path.clone(),
                            ],
                        )?;
                    }
                }
                self.sync()?;
                self.ntfs_geometry(&path, self.plan.planned_data_bytes, true)?;
            }
            Stage::VerifyingPartitions => {
                self.verify_table(false)?;
                for p in &self.plan.partitions {
                    self.partition_path(p.number, p.start, p.end)?;
                }
            }
            Stage::VerifyingFilesystems => {
                let win = self.role_path(Role::Windows)?;
                let data = self.role_path(Role::Data)?;
                self.ntfs_geometry(&win, self.plan.planned_windows_bytes, true)?;
                self.ntfs_geometry(&data, self.plan.planned_data_bytes, true)?;
                for (dir, name) in [
                    ("/Windows/System32/config", "SYSTEM"),
                    ("/Windows/System32", "winload.efi"),
                ] {
                    // Read-only listing after a successful resize may encounter its scheduled check.
                    let out = self.cmd(
                        "ntfsls",
                        vec![
                            "--force".into(),
                            "-a".into(),
                            "-s".into(),
                            "-p".into(),
                            dir.into(),
                            win.clone(),
                        ],
                    )?;
                    if !out.lines().any(|l| l.trim().eq_ignore_ascii_case(name)) {
                        return Err(format!("missing Windows file {name}"));
                    }
                }
                if self.plan.data_mode == DataMode::CreateEmpty {
                    let label = self.cmd(
                        "blkid",
                        vec![
                            "-p".into(),
                            "-s".into(),
                            "LABEL".into(),
                            "-o".into(),
                            "value".into(),
                            data.clone(),
                        ],
                    )?;
                    if label.trim() != self.image.policy.data_label {
                        return Err("Data filesystem label mismatch".into());
                    }
                }
                self.cmd("ntfsfix", vec!["--no-action".into(), data])?;
            }
            Stage::ConfiguringBoot => {
                // Read-only inspection. Firmware changes require an explicit deployment policy.
                let efi = self.role_path(Role::Efi)?;
                let mount = PathBuf::from("/run").join(format!("osflash-efi-{}", self.id));
                fs::create_dir(&mount).map_err(|e| e.to_string())?;
                let mounted = self.cmd(
                    "mount",
                    vec![
                        "-t".into(),
                        "vfat".into(),
                        "-o".into(),
                        "ro,nosuid,nodev,noexec".into(),
                        efi,
                        mount.display().to_string(),
                    ],
                );
                if let Err(e) = mounted {
                    let _ = fs::remove_dir(&mount);
                    return Err(e);
                }
                let ok = mount.join("EFI/Microsoft/Boot/bootmgfw.efi").is_file()
                    && mount.join("EFI/Microsoft/Boot/BCD").is_file();
                let fallback = mount.join("EFI/BOOT/BOOTX64.EFI").is_file();
                let unmount = self.cmd("umount", vec![mount.display().to_string()]);
                if unmount.is_ok() {
                    let _ = fs::remove_dir(&mount);
                }
                unmount?;
                if !ok {
                    return Err("Windows EFI boot files missing".into());
                }
                let entries = self.cmd("efibootmgr", args(&["-v"]));
                let guid = self
                    .plan
                    .partition(Role::Efi)
                    .and_then(|p| p.unique_guid.as_ref())
                    .ok_or("EFI GUID missing")?;
                let found = entries.as_ref().is_ok_and(|s| {
                    s.lines().any(|line| {
                        let line = line.to_ascii_lowercase();
                        line.contains(&guid.to_ascii_lowercase()) && line.contains("bootmgfw.efi")
                    })
                });
                if !found {
                    let notice = format!("Select Windows Boot Manager in firmware if needed. EFI fallback present: {fallback}.");
                    self.diagnostics.push(notice.clone());
                    self.boot_notice = Some(notice);
                }
            }
            Stage::FinalSynchronization => {
                self.sync()?;
                self.verify_table(false)?;
                for p in &self.plan.partitions {
                    self.partition_path(p.number, p.start, p.end)?;
                }
            }
            _ => return Err("invalid execution stage".into()),
        }
        Ok(())
    }
}
