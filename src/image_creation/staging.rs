//! Session-owned staging. Publication requires an explicit verification callback.
use super::ImageName;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

pub struct Staging {
    catalog: PathBuf,
    path: PathBuf,
    name: ImageName,
    published: bool,
}
impl Staging {
    pub fn create(catalog: &Path, name: ImageName) -> Result<Self, String> {
        let catalog = catalog.canonicalize().map_err(|e| e.to_string())?;
        name.check_available(&catalog)?;
        for _ in 0..100 {
            let path = catalog.join(format!(
                ".capture-{}-{}.partial",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    return Ok(Self {
                        catalog,
                        path,
                        name,
                        published: false,
                    })
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("Unable to create unique staging directory".into())
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn publish(
        mut self,
        verify: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        verify(&self.path)?;
        self.name.check_available(&self.catalog)?;
        let dest = self.catalog.join(self.name.stem());
        rename_no_replace(&self.path, &dest)?;
        self.published = true;
        // A failure after rename leaves the complete image in place.
        sync_dir(&self.catalog)?;
        Ok(dest)
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
#[cfg(target_os = "linux")]
fn rename_no_replace(from: &Path, to: &Path) -> Result<(), String> {
    use std::ffi::CString;
    extern "C" {
        fn renameat2(a: i32, b: *const i8, c: i32, d: *const i8, flags: u32) -> i32;
    }
    let a = CString::new(from.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    let b = CString::new(to.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    // AT_FDCWD and RENAME_NOREPLACE. Fail closed if unsupported.
    if unsafe { renameat2(-100, a.as_ptr(), -100, b.as_ptr(), 1) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn rename_no_replace(from: &Path, to: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        fs::rename(from, to).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = (from, to);
        Err("Atomic publication is unsupported".into())
    }
}
fn sync_dir(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        fs::File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_verification_cleans_only_session() {
        let root =
            std::env::temp_dir().join(format!("osflash-staging-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("keep"), "existing").unwrap();
        let stage = Staging::create(&root, ImageName::parse("test").unwrap()).unwrap();
        let path = stage.path().to_owned();
        fs::write(path.join("file.partial"), "test").unwrap();
        assert!(stage
            .publish(|_| Err("verification failed".into()))
            .is_err());
        assert!(!path.exists());
        assert!(root.join("keep").exists());
        let stage = Staging::create(&root, ImageName::parse("test").unwrap()).unwrap();
        let dest = stage.publish(|_| Ok(())).unwrap();
        assert!(dest.is_dir());
        assert!(Staging::create(&root, ImageName::parse("TEST").unwrap()).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
