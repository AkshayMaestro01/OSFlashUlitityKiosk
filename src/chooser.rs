use std::ffi::{c_char, c_int, c_void, CStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

const ROOT: &str = "/mnt/usb-data";

#[link(name = "dl")]
extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub fn open() -> Option<PathBuf> {
    let result = std::process::Command::new(std::env::current_exe().ok()?)
        .arg("--file-chooser")
        .output()
        .ok()?;
    if !result.status.success() || result.stdout.is_empty() {
        if !result.stderr.is_empty() {
            eprintln!("{}", String::from_utf8_lossy(&result.stderr));
        }
        return None;
    }
    let path = PathBuf::from(OsString::from_vec(result.stdout));
    valid(&path).then_some(path)
}

fn valid(path: &Path) -> bool {
    let Ok(root) = Path::new(ROOT).canonicalize() else {
        return false;
    };
    let Ok(path) = path.canonicalize() else {
        return false;
    };
    path.starts_with(root)
        && path.is_file()
        && path
            .extension()
            .is_some_and(|ext| ext.as_bytes().eq_ignore_ascii_case(b"img"))
}

pub fn run_dialog() {
    // Refuse to browse an empty directory if DATA was not mounted at boot.
    let mounted = std::fs::read_to_string("/proc/self/mountinfo")
        .unwrap_or_default()
        .lines()
        .any(|line| line.split_whitespace().nth(4) == Some(ROOT));
    if !mounted {
        eprintln!("DATA is not mounted at {ROOT}");
        return;
    }
    unsafe {
        let lib = dlopen(c"libgtk-3.so.0".as_ptr(), 2);
        if lib.is_null() {
            eprintln!("GTK 3 is required for the file chooser.");
            return;
        }
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let p = dlsym(lib, concat!($name, "\0").as_ptr().cast());
                if p.is_null() {
                    eprintln!("Missing GTK function {}", $name);
                    return;
                }
                std::mem::transmute::<*mut c_void, $ty>(p)
            }};
        }
        let init = symbol!(
            "gtk_init_check",
            unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int
        );
        let create = symbol!(
            "gtk_file_chooser_dialog_new",
            unsafe extern "C" fn(
                *const c_char,
                *mut c_void,
                c_int,
                *const c_char,
                ...
            ) -> *mut c_void
        );
        let folder = symbol!(
            "gtk_file_chooser_set_current_folder",
            unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int
        );
        let hidden = symbol!(
            "gtk_file_chooser_set_show_hidden",
            unsafe extern "C" fn(*mut c_void, c_int)
        );
        let fullscreen = symbol!("gtk_window_fullscreen", unsafe extern "C" fn(*mut c_void));
        let show = symbol!("gtk_widget_show_all", unsafe extern "C" fn(*mut c_void));
        let run = symbol!("gtk_dialog_run", unsafe extern "C" fn(*mut c_void) -> c_int);
        let filename = symbol!(
            "gtk_file_chooser_get_filename",
            unsafe extern "C" fn(*mut c_void) -> *mut c_char
        );
        let free = symbol!("g_free", unsafe extern "C" fn(*mut c_void));
        let destroy = symbol!("gtk_widget_destroy", unsafe extern "C" fn(*mut c_void));
        let message = symbol!(
            "gtk_message_dialog_new",
            unsafe extern "C" fn(
                *mut c_void,
                c_int,
                c_int,
                c_int,
                *const c_char,
                ...
            ) -> *mut c_void
        );
        if init(null_mut(), null_mut()) == 0 {
            eprintln!("Cannot initialize GTK on the kiosk display.");
            return;
        }
        // No file filter is installed, so every file and directory is visible.
        let dialog = create(
            c"Browse DATA".as_ptr(),
            null_mut(),
            0,
            c"Cancel".as_ptr(),
            -6 as c_int,
            c"Select".as_ptr(),
            -3 as c_int,
            null::<c_char>(),
        );
        if dialog.is_null() {
            return;
        }
        folder(dialog, c"/mnt/usb-data".as_ptr());
        hidden(dialog, 1);
        fullscreen(dialog);
        show(dialog);
        loop {
            if run(dialog) != -3 {
                break;
            }
            let ptr = filename(dialog);
            let path = if ptr.is_null() {
                None
            } else {
                let bytes = CStr::from_ptr(ptr).to_bytes().to_vec();
                free(ptr.cast());
                Some(PathBuf::from(OsString::from_vec(bytes)))
            };
            if let Some(path) = path {
                if valid(&path) {
                    use std::io::Write;
                    let _ = std::io::stdout().write_all(path.as_os_str().as_bytes());
                    break;
                }
            }
            let error = message(
                dialog,
                1,
                3,
                2,
                c"Select an .img file inside the DATA partition.".as_ptr(),
            );
            run(error);
            destroy(error);
        }
        destroy(dialog);
    }
}

pub fn select_target() -> Option<PathBuf> {
    let result = std::process::Command::new(std::env::current_exe().ok()?)
        .arg("--target-chooser")
        .output()
        .ok()?;
    if !result.status.success() || result.stdout.is_empty() {
        return None;
    }
    Some(PathBuf::from(OsString::from_vec(result.stdout)))
}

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

fn devices() -> Vec<(String, String)> {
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
            if kind != "disk" && kind != "part" {
                return None;
            }
            let name = fields.get("NAME")?.clone();
            let size = fields.get("SIZE")?.parse::<u64>().ok()?;
            let model = fields.get("MODEL").map(String::as_str).unwrap_or("").trim();
            let label = fields.get("LABEL").map(String::as_str).unwrap_or("").trim();
            let description = format!(
                "{}   |   {}   |   {:.2} GiB   |   {}{}",
                name,
                kind,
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

pub fn run_target_dialog() {
    let devices = devices();
    unsafe {
        let lib = dlopen(c"libgtk-3.so.0".as_ptr(), 2);
        if lib.is_null() {
            eprintln!("GTK 3 is required.");
            return;
        }
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let p = dlsym(lib, concat!($name, "\0").as_ptr().cast());
                if p.is_null() {
                    eprintln!("Missing GTK function {}", $name);
                    return;
                }
                std::mem::transmute::<*mut c_void, $ty>(p)
            }};
        }
        let init = symbol!(
            "gtk_init_check",
            unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int
        );
        let create = symbol!("gtk_dialog_new", unsafe extern "C" fn() -> *mut c_void);
        let title = symbol!(
            "gtk_window_set_title",
            unsafe extern "C" fn(*mut c_void, *const c_char)
        );
        let button = symbol!(
            "gtk_dialog_add_button",
            unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> *mut c_void
        );
        let content = symbol!(
            "gtk_dialog_get_content_area",
            unsafe extern "C" fn(*mut c_void) -> *mut c_void
        );
        let combo = symbol!(
            "gtk_combo_box_text_new",
            unsafe extern "C" fn() -> *mut c_void
        );
        let append = symbol!(
            "gtk_combo_box_text_append_text",
            unsafe extern "C" fn(*mut c_void, *const c_char)
        );
        let active = symbol!(
            "gtk_combo_box_set_active",
            unsafe extern "C" fn(*mut c_void, c_int)
        );
        let get_active = symbol!(
            "gtk_combo_box_get_active",
            unsafe extern "C" fn(*mut c_void) -> c_int
        );
        let label = symbol!(
            "gtk_label_new",
            unsafe extern "C" fn(*const c_char) -> *mut c_void
        );
        let pack = symbol!(
            "gtk_box_pack_start",
            unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, c_int, u32)
        );
        let fullscreen = symbol!("gtk_window_fullscreen", unsafe extern "C" fn(*mut c_void));
        let show = symbol!("gtk_widget_show_all", unsafe extern "C" fn(*mut c_void));
        let run = symbol!("gtk_dialog_run", unsafe extern "C" fn(*mut c_void) -> c_int);
        let destroy = symbol!("gtk_widget_destroy", unsafe extern "C" fn(*mut c_void));
        if init(null_mut(), null_mut()) == 0 {
            return;
        }
        let dialog = create();
        title(dialog, c"Select target drive".as_ptr());
        button(dialog, c"Cancel".as_ptr(), -6);
        button(dialog, c"Select target".as_ptr(), -3);
        let area = content(dialog);
        pack(
            area,
            label(c"Select a target drive or partition".as_ptr()),
            0,
            0,
            24,
        );
        pack(
            area,
            label(c"Devices are shown for inspection. No disk writes are performed.".as_ptr()),
            0,
            0,
            12,
        );
        let list = combo();
        for (_, description) in &devices {
            if let Ok(text) = std::ffi::CString::new(description.as_str()) {
                append(list, text.as_ptr());
            }
        }
        active(list, -1);
        pack(area, list, 0, 0, 24);
        fullscreen(dialog);
        show(dialog);
        loop {
            if run(dialog) != -3 {
                break;
            }
            let index = get_active(list);
            if index >= 0 {
                if let Some((path, _)) = devices.get(index as usize) {
                    use std::io::Write;
                    let _ = std::io::stdout().write_all(path.as_bytes());
                    break;
                }
            }
        }
        destroy(dialog);
    }
}
