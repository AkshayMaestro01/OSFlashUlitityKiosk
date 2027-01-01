use crate::{
    command_runner::{checked, Runner},
    json::{self, Value},
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    pub path: String,
    pub kernel: String,
    pub major_minor: String,
    pub model: String,
    pub serial: String,
    pub wwn: String,
    pub bytes: u64,
    pub kind: String,
    pub transport: String,
    pub logical: u64,
    pub physical: u64,
    pub readonly: bool,
    pub raid_uuid: String,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub disk: Disk,
    pub parents: BTreeSet<String>,
    pub mounts: Vec<String>,
    pub fs: String,
}
pub type Topology = BTreeMap<String, Node>;

fn text(v: &Value, key: &str) -> String {
    v.get(key).str().unwrap_or("").trim().to_owned()
}
fn devname(s: &str) -> String {
    if s.starts_with("/dev/") {
        s.to_owned()
    } else {
        format!("/dev/{s}")
    }
}

pub fn topology(r: &dyn Runner) -> Result<Topology, String> {
    let output = checked(r,"lsblk",&["--json","--bytes","--paths","--output",
        "NAME,KNAME,PKNAME,MAJ:MIN,TYPE,SIZE,MODEL,SERIAL,WWN,TRAN,RM,RO,LOG-SEC,PHY-SEC,PTTYPE,FSTYPE,PARTUUID,MOUNTPOINTS"],30)?;
    parse_topology(&output)
}

pub fn parse_topology(output: &str) -> Result<Topology, String> {
    fn visit(v: &Value, parent: Option<&str>, nodes: &mut Topology) -> Result<(), String> {
        let path = text(v, "name");
        if !path.starts_with("/dev/") {
            return Err("invalid lsblk device path".into());
        }
        let kernel = text(v, "kname");
        let major_minor = text(v, "maj:min");
        let kind = text(v, "type");
        if kernel.is_empty() || major_minor.is_empty() || kind.is_empty() {
            return Err("incomplete lsblk identity".into());
        }
        let disk = Disk {
            path: path.clone(),
            kernel: kernel.trim_start_matches("/dev/").into(),
            major_minor,
            model: text(v, "model"),
            serial: text(v, "serial"),
            wwn: text(v, "wwn"),
            bytes: v.get("size").u64().ok_or("missing disk size")?,
            kind,
            transport: text(v, "tran"),
            logical: v.get("log-sec").u64().unwrap_or(0),
            physical: v.get("phy-sec").u64().unwrap_or(0),
            readonly: v.get("ro").bool().ok_or("missing read-only status")?,
            raid_uuid: String::new(),
        };
        let mounts = v
            .get("mountpoints")
            .array()
            .unwrap_or(&[])
            .iter()
            .filter_map(Value::str)
            .map(str::to_owned)
            .collect();
        let node = nodes.entry(path.clone()).or_insert(Node {
            disk,
            parents: BTreeSet::new(),
            mounts,
            fs: text(v, "fstype"),
        });
        if let Some(p) = parent {
            node.parents.insert(p.to_owned());
        }
        let pk = text(v, "pkname");
        if !pk.is_empty() {
            node.parents.insert(devname(&pk));
        }
        if let Some(children) = v.get("children").array() {
            for child in children {
                visit(child, Some(&path), nodes)?;
            }
        }
        Ok(())
    }
    let value = json::parse(output)?;
    let roots = value
        .get("blockdevices")
        .array()
        .ok_or("missing blockdevices")?;
    let mut nodes = Topology::new();
    for v in roots {
        visit(v, None, &mut nodes)?;
    }
    if nodes.is_empty() {
        return Err("empty block topology".into());
    }
    Ok(nodes)
}

pub fn ancestors(nodes: &Topology, path: &str) -> Result<BTreeSet<String>, String> {
    fn walk(
        nodes: &Topology,
        p: &str,
        seen: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if !active.insert(p.into()) {
            return Err("block topology cycle".into());
        }
        let node = nodes
            .get(p)
            .ok_or_else(|| format!("unknown block device {p}"))?;
        seen.insert(p.into());
        for parent in &node.parents {
            walk(nodes, parent, seen, active)?;
        }
        active.remove(p);
        Ok(())
    }
    let mut seen = BTreeSet::new();
    walk(nodes, path, &mut seen, &mut BTreeSet::new())?;
    Ok(seen)
}

fn by_major(nodes: &Topology, mm: &str) -> Option<String> {
    nodes
        .values()
        .find(|n| n.disk.major_minor == mm)
        .map(|n| n.disk.path.clone())
}

pub fn protected(
    r: &dyn Runner,
    nodes: &Topology,
    paths: &[&Path],
) -> Result<BTreeSet<String>, String> {
    fn resolve(
        r: &dyn Runner,
        nodes: &Topology,
        path: &Path,
        depth: usize,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if depth > 12 {
            return Err("mount ancestry recursion limit".into());
        }
        let p = path.to_str().ok_or("non-UTF8 mount path")?;
        let out = checked(
            r,
            "findmnt",
            &[
                "--json",
                "--target",
                p,
                "--output",
                "SOURCE,TARGET,MAJ:MIN,FSTYPE,OPTIONS",
            ],
            30,
        )?;
        let v = json::parse(&out)?;
        let fs = v
            .get("filesystems")
            .array()
            .and_then(|a| a.first())
            .ok_or("missing mount information")?;
        // RAM filesystems have no physical disk to protect. This is needed
        // for a read-only root overlay with a tmpfs upper layer.
        if matches!(text(fs, "fstype").as_str(), "tmpfs" | "ramfs") {
            return Ok(());
        }
        let mm = text(fs, "maj:min");
        if let Some(device) = by_major(nodes, &mm) {
            let ancestry = ancestors(nodes, &device)?;
            if !ancestry
                .iter()
                .any(|p| matches!(nodes[p].disk.kind.as_str(), "disk" | "loop"))
            {
                return Err(format!("no physical backing disk for {p}"));
            }
            for a in ancestry {
                let n = &nodes[&a];
                if n.disk.kind == "loop" {
                    let backing = std::fs::read_to_string(format!(
                        "/sys/class/block/{}/loop/backing_file",
                        n.disk.kernel
                    ))
                    .map_err(|_| "cannot resolve loop backing file")?;
                    resolve(r, nodes, Path::new(backing.trim()), depth + 1, seen)?;
                } else if n.disk.kind == "disk" {
                    seen.insert(a);
                }
            }
            if seen.is_empty() {
                return Err(format!("no physical backing disk for {p}"));
            }
            return Ok(());
        }
        if text(fs, "fstype") == "overlay" {
            let opts = text(fs, "options");
            let mut found = false;
            for opt in opts.split(',') {
                if let Some(value) = opt
                    .strip_prefix("lowerdir=")
                    .or_else(|| opt.strip_prefix("upperdir="))
                {
                    for dir in value.split(':') {
                        if dir.starts_with('/') {
                            resolve(r, nodes, Path::new(dir), depth + 1, seen)?;
                            found = true;
                        }
                    }
                }
            }
            if found {
                return Ok(());
            }
        }
        Err(format!("cannot establish physical backing for {p} ({mm})"))
    }
    let mut result = BTreeSet::new();
    for p in paths {
        resolve(r, nodes, p, 0, &mut result)?;
    }
    Ok(result)
}

pub fn identity(r: &dyn Runner, mut disk: Disk) -> Result<Disk, String> {
    if disk.kind == "raid1" {
        let export = checked(r, "mdadm", &["--detail", "--export", &disk.path], 30)?;
        disk.raid_uuid = export
            .lines()
            .find_map(|s| s.strip_prefix("MD_UUID="))
            .unwrap_or("")
            .into();
        if disk.raid_uuid.is_empty() {
            return Err("missing RAID UUID".into());
        }
    } else if disk.serial.is_empty() && disk.wwn.is_empty() {
        return Err("disk has no serial or WWN; reliable identity unavailable".into());
    }
    Ok(disk)
}

pub fn verify_identity(r: &dyn Runner, nodes: &Topology, selected: &Disk) -> Result<Disk, String> {
    let node = nodes.get(&selected.path).ok_or("target disconnected")?;
    let current = identity(r, node.disk.clone())?;
    if &current != selected {
        return Err("target identity changed; reselect disk".into());
    }
    Ok(current)
}

pub fn eligible(nodes: &Topology, protected: &BTreeSet<String>) -> Vec<Disk> {
    nodes
        .values()
        .filter(|n| {
            if !matches!(n.disk.kind.as_str(), "disk" | "raid1") {
                return false;
            }
            let Ok(anc) = ancestors(nodes, &n.disk.path) else {
                return false;
            };
            if !anc.is_disjoint(protected) {
                return false;
            }
            // Physical members and metadata containers are never selectable.
            if n.disk.kind == "disk"
                && nodes.values().any(|other| {
                    other.disk.path != n.disk.path
                        && other.disk.kind != "part"
                        && ancestors(nodes, &other.disk.path)
                            .is_ok_and(|a| a.contains(&n.disk.path))
                })
            {
                return false;
            }
            !matches!(
                n.fs.as_str(),
                "linux_raid_member" | "LVM2_member" | "crypto_LUKS"
            )
        })
        .map(|n| n.disk.clone())
        .collect()
}

pub fn active_use(r: &dyn Runner, nodes: &Topology, disk: &Disk) -> Result<(), String> {
    active_use_with(r, nodes, disk, |d| {
        let base = Path::new("/sys/class/block")
            .join(&d.kernel)
            .join("holders");
        Ok(std::fs::read_dir(base)
            .map_err(|e| format!("cannot inspect holders: {e}"))?
            .next()
            .is_some())
    })
}

pub fn active_use_with(
    r: &dyn Runner,
    nodes: &Topology,
    disk: &Disk,
    holders: impl Fn(&Disk) -> Result<bool, String>,
) -> Result<(), String> {
    let mounts = checked(
        r,
        "findmnt",
        &["--json", "--output", "SOURCE,TARGET,MAJ:MIN"],
        30,
    )?;
    let mounts = json::parse(&mounts)?;
    let mut target_mms = BTreeSet::new();
    for n in nodes.values() {
        if ancestors(nodes, &n.disk.path)?.contains(&disk.path) {
            target_mms.insert(n.disk.major_minor.clone());
            if !n.mounts.is_empty() {
                return Err(format!("{} is mounted", n.disk.path));
            }
            if holders(&n.disk)? {
                return Err(format!("{} has active holders", n.disk.path));
            }
            if n.disk.path != disk.path && !matches!(n.disk.kind.as_str(), "part") {
                return Err(format!("{} is an active storage dependency", n.disk.path));
            }
        }
    }
    fn mounted(v: &Value, mms: &BTreeSet<String>) -> bool {
        mms.contains(&text(v, "maj:min"))
            || v.get("children")
                .array()
                .is_some_and(|a| a.iter().any(|c| mounted(c, mms)))
    }
    if mounts
        .get("filesystems")
        .array()
        .ok_or("missing findmnt filesystems")?
        .iter()
        .any(|v| mounted(v, &target_mms))
    {
        return Err("target or a dependent device is mounted".into());
    }
    let swap = checked(
        r,
        "swapon",
        &[
            "--show",
            "--bytes",
            "--noheadings",
            "--raw",
            "--output",
            "NAME,TYPE,SIZE,USED",
        ],
        30,
    )?;
    for line in swap.lines() {
        let name = line
            .split_whitespace()
            .next()
            .ok_or("invalid swap output")?;
        if nodes
            .get(name)
            .is_some_and(|n| target_mms.contains(&n.disk.major_minor))
        {
            return Err("target contains active swap".into());
        }
        if !name.starts_with("/dev/") {
            return Err("active swap file requires backing-device review".into());
        }
        if !nodes.contains_key(name) {
            return Err("unresolved active swap device".into());
        }
    }
    Ok(())
}
