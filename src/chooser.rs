fn decode_field(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if i + 3 < bytes.len() && bytes[i] == b'\\' && bytes[i + 1] == b'x' {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 4]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    decoded.push(byte);
                    i += 4;
                    continue;
                }
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

pub fn devices() -> Vec<(String, String)> {
    let Ok(output) = std::process::Command::new("lsblk")
        .args([
            "--bytes",
            "--pairs",
            "--paths",
            "--output",
            "NAME,TYPE,SIZE,MODEL,LABEL",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = std::collections::HashMap::new();
            for pair in line.split('"').collect::<Vec<_>>().chunks(2) {
                if pair.len() == 2 {
                    if let Some(key) = pair[0].trim().strip_suffix('=') {
                        fields.insert(key.to_owned(), decode_field(pair[1]));
                    }
                }
            }
            let kind = fields.get("TYPE")?;
            if kind != "disk" {
                return None;
            }
            let name = fields.get("NAME")?.clone();
            let size = fields.get("SIZE")?.parse::<u64>().ok()?;
            let model = fields.get("MODEL").map(String::as_str).unwrap_or("").trim();
            let label = fields.get("LABEL").map(String::as_str).unwrap_or("").trim();
            let description = format!(
                "{} | {:.2} GiB | {}{}",
                name,
                size as f64 / 1_073_741_824.0,
                model,
                if label.is_empty() {
                    String::new()
                } else {
                    format!("   [{}]", label)
                }
            );
            Some((name, description))
        })
        .collect()
}
