use std::{
    fs::OpenOptions,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
pub fn request(artifact: &Path) -> Result<(), String> {
    let record =
        std::fs::read_to_string(artifact.join("outcome.json")).map_err(|e| e.to_string())?;
    validate_record(&record)?;
    let mut journal = OpenOptions::new()
        .append(true)
        .open(artifact.join("journal.jsonl"))
        .map_err(|e| e.to_string())?;
    journal
        .write_all(
            format!(
                "{{\"stage\":{}}}\n",
                crate::json::quote(crate::flash::Stage::ShutdownRequested.name())
            )
            .as_bytes(),
        )
        .and_then(|_| journal.sync_all())
        .map_err(|e| e.to_string())?;
    let status = Command::new("systemctl")
        .args(["--no-block", "poweroff"])
        .stdin(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        let _ = journal.write_all(b"{\"stage\":\"ShutdownRequestFailed\"}\n");
        let _ = journal.sync_all();
        return Err(format!("systemctl poweroff returned {status}"));
    }
    Ok(())
}
pub fn instruction() -> &'static str {
    "Keep the USB connected until the machine has completely powered off. Then remove it and power on manually."
}

fn validate_record(text: &str) -> Result<(), String> {
    let record = crate::json::parse(text)?;
    if record.get("stage").str() != Some("Completed") || record.get("modified").bool() != Some(true)
    {
        return Err("verified completion record missing".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_requires_completed_modified_record() {
        assert!(validate_record(r#"{"stage":"Completed","modified":true}"#).is_ok());
        assert!(validate_record(r#"{"stage":"Failed","modified":true}"#).is_err());
        assert!(validate_record(r#"{"stage":"Completed","modified":false}"#).is_err());
        assert!(validate_record("invalid").is_err());
    }

    #[test]
    fn removal_instruction_requires_full_poweroff() {
        assert!(instruction().contains("completely powered off"));
    }
}
