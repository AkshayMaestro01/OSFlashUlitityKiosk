use crate::disk::Disk;

pub fn label(d: &Disk) -> String {
    format!(
        "{} | {:.1} GiB | {}",
        d.path,
        d.bytes as f64 / 1_073_741_824.0,
        if d.model.is_empty() {
            "Unknown model"
        } else {
            &d.model
        }
    )
}
