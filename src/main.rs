#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod ui;

#[cfg(target_os = "linux")]
mod chooser;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod command_runner;
#[cfg(target_os = "linux")]
mod creation_wizard;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod disk;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod flash;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod image_catalog;
#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
mod image_creation;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod json;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod partition_plan;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod validation;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod workspace;

#[cfg(target_os = "windows")]
mod platform {
    use std::cell::OnceCell;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    type Handle = *mut c_void;
    thread_local! { static DESIGN: OnceCell<Vec<u32>> = const { OnceCell::new() }; }
    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    struct Paint {
        dc: Handle,
        erase: i32,
        rect: Rect,
        restore: i32,
        inc: i32,
        reserved: [u8; 32],
    }
    #[repr(C)]
    struct WindowClass {
        style: u32,
        proc: Option<unsafe extern "system" fn(Handle, u32, usize, isize) -> isize>,
        class_extra: i32,
        window_extra: i32,
        instance: Handle,
        icon: Handle,
        cursor: Handle,
        background: Handle,
        menu: *const u16,
        name: *const u16,
    }
    #[repr(C)]
    struct Message {
        hwnd: Handle,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        x: i32,
        y: i32,
        private: u32,
    }
    #[repr(C)]
    struct BitmapHeader {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bits: u16,
        compression: u32,
        image_size: u32,
        xppm: i32,
        yppm: i32,
        used: u32,
        important: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(context: Handle) -> i32;
        fn RegisterClassW(class: *const WindowClass) -> u16;
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: Handle,
            menu: Handle,
            instance: Handle,
            param: Handle,
        ) -> Handle;
        fn DefWindowProcW(hwnd: Handle, msg: u32, w: usize, l: isize) -> isize;
        fn ShowWindow(hwnd: Handle, cmd: i32) -> i32;
        fn GetMessageW(msg: *mut Message, hwnd: Handle, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Message) -> i32;
        fn DispatchMessageW(msg: *const Message) -> isize;
        fn PostQuitMessage(code: i32);
        fn BeginPaint(hwnd: Handle, paint: *mut Paint) -> Handle;
        fn EndPaint(hwnd: Handle, paint: *const Paint) -> i32;
        fn GetClientRect(hwnd: Handle, rect: *mut Rect) -> i32;
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn StretchDIBits(
            dc: Handle,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            sx: i32,
            sy: i32,
            sw: i32,
            sh: i32,
            bits: *const c_void,
            info: *const BitmapHeader,
            usage: u32,
            rop: u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    unsafe extern "system" fn window_proc(hwnd: Handle, msg: u32, w: usize, l: isize) -> isize {
        match msg {
            0x0014 => 1, // Background is painted with the frame.
            0x000f => {
                let mut paint: Paint = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut paint);
                let mut rect: Rect = std::mem::zeroed();
                GetClientRect(hwnd, &mut rect);
                let (width, height) = (rect.right, rect.bottom);
                if width > 0 && height > 0 {
                    DESIGN.with(|design| {
                        let pixels = super::ui::fit(
                            design.get_or_init(super::ui::render),
                            width as usize,
                            height as usize,
                        );
                        let header = BitmapHeader {
                            size: 40,
                            width,
                            height: -height,
                            planes: 1,
                            bits: 32,
                            compression: 0,
                            image_size: 0,
                            xppm: 0,
                            yppm: 0,
                            used: 0,
                            important: 0,
                        };
                        StretchDIBits(
                            dc,
                            0,
                            0,
                            width,
                            height,
                            0,
                            0,
                            width,
                            height,
                            pixels.as_ptr().cast(),
                            &header,
                            0,
                            0x00cc0020,
                        );
                    });
                }
                EndPaint(hwnd, &paint);
                0
            }
            0x0002 => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
    pub fn run() {
        unsafe {
            // Render at the monitor's native pixel density on Windows 11.
            SetProcessDpiAwarenessContext(-4isize as Handle);
            let instance = GetModuleHandleW(null());
            let name = wide("OsFlashUtilityWindow");
            let class = WindowClass {
                style: 3,
                proc: Some(window_proc),
                class_extra: 0,
                window_extra: 0,
                instance,
                icon: null_mut(),
                cursor: null_mut(),
                background: null_mut(),
                menu: null(),
                name: name.as_ptr(),
            };
            assert_ne!(RegisterClassW(&class), 0, "Unable to register window class");
            let title = wide("OS Flash Utility");
            let hwnd = CreateWindowExW(
                0,
                name.as_ptr(),
                title.as_ptr(),
                0x00cf0000,
                i32::MIN,
                i32::MIN,
                1200,
                760,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            );
            assert!(!hwnd.is_null(), "Unable to create window");
            ShowWindow(hwnd, 3);
            let mut msg: Message = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
    use std::ptr::{null, null_mut};
    type Display = c_void;
    type Window = c_ulong;
    #[repr(C)]
    union Event {
        kind: c_int,
        data: [c_long; 24],
    }
    #[repr(C)]
    struct ClientMessage {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        window: Window,
        message_type: c_ulong,
        format: c_int,
        data: [c_long; 5],
    }
    #[repr(C)]
    struct ButtonEvent {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut Display,
        window: Window,
        root: Window,
        subwindow: Window,
        time: c_ulong,
        x: c_int,
        y: c_int,
        x_root: c_int,
        y_root: c_int,
        state: c_uint,
        button: c_uint,
        same_screen: c_int,
    }
    #[link(name = "X11")]
    extern "C" {
        fn XOpenDisplay(name: *const c_char) -> *mut Display;
        fn XDefaultScreen(d: *mut Display) -> c_int;
        fn XDefaultVisual(d: *mut Display, screen: c_int) -> *mut c_void;
        fn XDefaultDepth(d: *mut Display, screen: c_int) -> c_int;
        fn XRootWindow(d: *mut Display, screen: c_int) -> Window;
        fn XCreateSimpleWindow(
            d: *mut Display,
            parent: Window,
            x: c_int,
            y: c_int,
            w: c_uint,
            h: c_uint,
            border: c_uint,
            bc: c_ulong,
            bg: c_ulong,
        ) -> Window;
        fn XStoreName(d: *mut Display, w: Window, name: *const c_char) -> c_int;
        fn XSelectInput(d: *mut Display, w: Window, mask: c_long) -> c_int;
        fn XSetWindowBackgroundPixmap(d: *mut Display, w: Window, pixmap: c_ulong) -> c_int;
        fn XCreateFontCursor(d: *mut Display, shape: c_uint) -> c_ulong;
        fn XDefineCursor(d: *mut Display, w: Window, cursor: c_ulong) -> c_int;
        fn XFreeCursor(d: *mut Display, cursor: c_ulong) -> c_int;
        fn XInternAtom(d: *mut Display, name: *const c_char, only: c_int) -> c_ulong;
        fn XSetWMProtocols(d: *mut Display, w: Window, atoms: *mut c_ulong, count: c_int) -> c_int;
        fn XChangeProperty(
            d: *mut Display,
            w: Window,
            property: c_ulong,
            kind: c_ulong,
            format: c_int,
            mode: c_int,
            data: *const u8,
            count: c_int,
        ) -> c_int;
        fn XMapWindow(d: *mut Display, w: Window) -> c_int;
        fn XCreateGC(d: *mut Display, w: Window, mask: c_ulong, values: *mut c_void)
            -> *mut c_void;
        fn XPending(d: *mut Display) -> c_int;
        fn XNextEvent(d: *mut Display, event: *mut Event) -> c_int;
        fn XLookupString(
            event: *mut Event,
            buffer: *mut c_char,
            length: c_int,
            keysym: *mut c_ulong,
            compose: *mut c_void,
        ) -> c_int;
        fn XGetGeometry(
            d: *mut Display,
            w: Window,
            root: *mut Window,
            x: *mut c_int,
            y: *mut c_int,
            width: *mut c_uint,
            height: *mut c_uint,
            border: *mut c_uint,
            depth: *mut c_uint,
        ) -> c_int;
        fn XCreateImage(
            d: *mut Display,
            visual: *mut c_void,
            depth: c_uint,
            format: c_int,
            offset: c_int,
            data: *mut c_char,
            w: c_uint,
            h: c_uint,
            pad: c_int,
            stride: c_int,
        ) -> *mut c_void;
        fn XPutImage(
            d: *mut Display,
            w: Window,
            gc: *mut c_void,
            image: *mut c_void,
            sx: c_int,
            sy: c_int,
            dx: c_int,
            dy: c_int,
            width: c_uint,
            height: c_uint,
        ) -> c_int;
        fn XDestroyImage(image: *mut c_void) -> c_int;
        fn XFreeGC(d: *mut Display, gc: *mut c_void) -> c_int;
        fn XCloseDisplay(d: *mut Display) -> c_int;
        fn XFlush(d: *mut Display) -> c_int;
        fn XClearArea(
            d: *mut Display,
            w: Window,
            x: c_int,
            y: c_int,
            width: c_uint,
            height: c_uint,
            exposures: c_int,
        ) -> c_int;
    }
    extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }
    pub fn run() {
        unsafe {
            let d = XOpenDisplay(null());
            assert!(
                !d.is_null(),
                "Cannot open X display. Run in an X11 or XWayland session."
            );
            let screen = XDefaultScreen(d);
            let visual = XDefaultVisual(d, screen);
            let depth = XDefaultDepth(d, screen);
            assert_eq!(depth, 24, "A 24-bit TrueColor X display is required");
            let w = XCreateSimpleWindow(d, XRootWindow(d, screen), 0, 0, 1200, 760, 0, 0, 0x06162c);
            XSetWindowBackgroundPixmap(d, w, 0);
            XStoreName(d, w, c"OS Flash Utility".as_ptr());
            XSelectInput(d, w, (1 << 0) | (1 << 2) | (1 << 6) | (1 << 15) | (1 << 17));
            let hand = XCreateFontCursor(d, 60);
            let arrow = XCreateFontCursor(d, 68);
            XDefineCursor(d, w, arrow);
            let mut pointing = false;
            let mut close = XInternAtom(d, c"WM_DELETE_WINDOW".as_ptr(), 0);
            XSetWMProtocols(d, w, &mut close, 1);
            // Request fullscreen from an EWMH-compatible window manager.
            let state = XInternAtom(d, c"_NET_WM_STATE".as_ptr(), 0);
            let fullscreen = XInternAtom(d, c"_NET_WM_STATE_FULLSCREEN".as_ptr(), 0);
            XChangeProperty(
                d,
                w,
                state,
                4,
                32,
                0,
                (&fullscreen as *const c_ulong).cast(),
                1,
            );
            let gc = XCreateGC(d, w, 0, null_mut());
            use super::validation::{self, Manager, Mode, Update};
            let mut design = super::ui::creation_menu(false);
            let mut images = super::image_catalog::list(&super::image_catalog::data_dir());
            let image_names = |directories: &[String]| -> Vec<String> {
                let root = super::image_catalog::data_dir();
                directories
                    .iter()
                    .map(|dir| {
                        super::image_catalog::display_name(&root, dir)
                            .unwrap_or_else(|_| "Image unavailable".into())
                    })
                    .collect()
            };
            let mut display_names = image_names(&images);
            let mut image_index = 0usize;
            let mut image_expanded = false;
            let mut image_offset = 0usize;
            let mut step = 4usize;
            let mut creation = super::creation_wizard::Wizard::new();
            let mut disks: Vec<(String, String)> = Vec::new();
            let mut identities: Vec<super::disk::Disk> = Vec::new();
            let mut target: Option<usize> = None;
            let mut expanded = false;
            let mut offset: usize = 0;
            let mut manager = Manager::new();
            use super::flash::{
                self,
                service::{Event as FlashEvent, Manager as FlashManager},
            };
            let mut flasher = FlashManager::new();
            let mut confirmed = false;
            let mut flash_view: Option<super::ui::FlashView> = None;
            let mut artifact: Option<std::path::PathBuf> = None;
            let mut checks: Vec<validation::Check> = Vec::new();
            let mut report: Option<validation::Report> = None;
            let mut mode = Mode::Quick;
            let mut scroll = 0usize;
            let mut discovery_error = String::new();
            let mut previous_frame: Option<(u32, u32, Vec<u32>)> = None;
            let mut animate = false;
            macro_rules! redraw {
                ($animated:expr) => {{
                    let mut view = validation::view(
                        target.and_then(|i| identities.get(i)),
                        &checks,
                        report.as_ref(),
                        manager.running(),
                        mode,
                        scroll,
                    );
                    let image_name = display_names
                        .get(image_index)
                        .map(String::as_str)
                        .unwrap_or("No image selected");
                    if !view.summary.is_empty() {
                        view.summary[0] = format!("Image: {image_name}");
                    }
                    if step == 3 {
                        view.flash = flash_view.as_ref().map(|f| super::ui::FlashView {
                            confirmed: f.confirmed,
                            busy: f.busy,
                            completed: f.completed,
                            failed: f.failed,
                            status: f.status.clone(),
                            detail: f.detail.clone(),
                            progress: f.progress.clone(),
                            stages: f.stages.clone(),
                        });
                    }
                    if step == 1 && !discovery_error.is_empty() {
                        view.progress = discovery_error.clone();
                    }
                    design = if step >= 5 {
                        super::ui::creation_wizard(step, &creation)
                    } else if step == 4 {
                        super::ui::creation_menu(false)
                    } else {
                        let frame = super::ui::render_home(
                            step,
                            &disks,
                            target,
                            expanded,
                            offset,
                            Some(&view),
                            image_name,
                        );
                        if step == 0 {
                            super::ui::menu_back(super::ui::catalog_picker(
                                frame,
                                &display_names,
                                image_index,
                                image_expanded,
                                image_offset,
                            ))
                        } else {
                            frame
                        }
                    };
                    animate = $animated;
                    XClearArea(d, w, 0, 0, 0, 0, 1);
                }};
            }
            XMapWindow(d, w);
            loop {
                let mut changed = false;
                if (creation.poll() || creation.tick()) && step >= 5 {
                    redraw!(false);
                }
                for update in manager.poll() {
                    match update {
                        Update::Check(c) => {
                            if let Some(old) = checks.iter_mut().find(|x| x.id == c.id) {
                                *old = c;
                            } else {
                                checks.push(c);
                            }
                        }
                        Update::Finished(r) => {
                            report = Some(*r);
                        }
                        Update::Aborted => {
                            checks.push(validation::Check {
                                id: "worker".into(),
                                title: "Validation worker".into(),
                                category: "Runtime".into(),
                                mandatory: true,
                                status: validation::Status::Failed,
                                description: "Worker failed".into(),
                                expected: "completion".into(),
                                actual: String::new(),
                                reason: "Worker terminated unexpectedly".into(),
                                millis: 0,
                            });
                        }
                    }
                    changed = true;
                }
                for event in flasher.poll() {
                    if let Some(v) = flash_view.as_mut() {
                        match event {
                            FlashEvent::Progress(p) => {
                                v.status = p.stage.name().into();
                                v.progress = if let Some(total) = p.total {
                                    let seconds = (p.elapsed_ms as f64 / 1000.0).max(0.001);
                                    let speed = p.bytes as f64 / seconds;
                                    let eta = if speed > 0.0 {
                                        total.saturating_sub(p.bytes) as f64 / speed
                                    } else {
                                        0.0
                                    };
                                    format!(
                                        "{:.1}% | {} / {} bytes | {:.1} MiB/s | ETA {:.0}s",
                                        100.0 * p.bytes as f64 / total.max(1) as f64,
                                        p.bytes,
                                        total,
                                        speed / 1048576.0,
                                        eta
                                    )
                                } else {
                                    "Working...".into()
                                };
                                v.stages.insert(0, p.stage.name().into());
                                v.stages.dedup();
                                v.stages.truncate(5);
                            }
                            FlashEvent::Done(outcome, record) => {
                                v.busy = false;
                                v.completed = outcome.stage == flash::Stage::Completed;
                                v.failed = !v.completed;
                                artifact = record.as_ref().map(|(_, p)| p.clone());
                                if v.completed {
                                    v.status = "OS installation completed successfully.".into();
                                    v.detail = outcome.reason.unwrap_or_else(|| "Offline installation verification completed. Windows will complete its first-boot checks when powered on.".into());
                                    if let Some(r) = report.as_ref() {
                                        if let Some(plan) = r.plan.as_ref() {
                                            v.stages = vec![
                                                display_names.get(image_index).cloned().unwrap_or_else(|| "Image unavailable".into()),
                                                format!("Target: {} {}", r.target.path, r.target.model),
                                                format!("Windows C {:.2} GiB | Data D {:.2} GiB", plan.planned_windows_bytes as f64 / 1073741824.0, plan.planned_data_bytes as f64 / 1073741824.0),
                                                format!("Recovery: partition 5 | {}", plan.data_mode.name()),
                                                "Offline verification complete; WinRE check pending".into(),
                                            ];
                                        }
                                    }
                                    v.progress = record
                                        .map(|(id, _)| format!("Report: {id}"))
                                        .unwrap_or_default();
                                } else {
                                    v.status = if outcome.modified {
                                        "Installation incomplete"
                                    } else {
                                        "Preflight failed"
                                    }
                                    .into();
                                    v.detail =
                                        outcome.reason.unwrap_or_else(|| "Unknown failure".into());
                                    v.progress = if outcome.modified {
                                        "Target may be unbootable. Review the journal.".into()
                                    } else {
                                        "No target write started.".into()
                                    };
                                }
                            }
                            FlashEvent::Shutdown(result) => {
                                v.busy = false;
                                v.status = if result.is_ok() {
                                    "Shutdown requested"
                                } else {
                                    "Shutdown failed - retry available"
                                }
                                .into();
                                if let Err(e) = result {
                                    v.detail = e;
                                }
                            }
                        }
                        changed = true;
                    }
                }
                if changed && step == 3 {
                    redraw!(false);
                }
                if changed && step == 2 {
                    redraw!(false);
                }
                if XPending(d) == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    continue;
                }
                let mut event = Event { data: [0; 24] };
                XNextEvent(d, &mut event);
                match event.kind {
                    2 if step == 6 => {
                        let mut buffer = [0 as c_char; 32];
                        let mut keysym = 0;
                        let count = XLookupString(
                            &mut event,
                            buffer.as_mut_ptr(),
                            32,
                            &mut keysym,
                            null_mut(),
                        );
                        let bytes: Vec<u8> = buffer[..count.clamp(0, 32) as usize]
                            .iter()
                            .map(|b| *b as u8)
                            .collect();
                        creation.edit(&bytes, keysym);
                        redraw!(false);
                    }
                    6 | 4 => {
                        let input = &*std::ptr::addr_of!(event).cast::<ButtonEvent>();
                        let (
                            mut root,
                            mut x,
                            mut y,
                            mut width,
                            mut height,
                            mut border,
                            mut depth_out,
                        ) = (0, 0, 0, 0, 0, 0, 0);
                        XGetGeometry(
                            d,
                            w,
                            &mut root,
                            &mut x,
                            &mut y,
                            &mut width,
                            &mut height,
                            &mut border,
                            &mut depth_out,
                        );
                        let scale = (width as f64 / 1200.0).min(height as f64 / 760.0);
                        if scale <= 0.0 {
                            continue;
                        }
                        let px = (input.x as f64 - (width as f64 - 1200.0 * scale) / 2.0) / scale;
                        let py = (input.y as f64 - (height as f64 - 760.0 * scale) / 2.0) / scale;
                        if step >= 5 {
                            let back = (step != 9 || !creation.busy)
                                && (219.0..267.0).contains(&px)
                                && (655.0..697.0).contains(&py);
                            let next = (645.0..880.0).contains(&px)
                                && (630.0..672.0).contains(&py)
                                && match step {
                                    5 => creation.selected.is_some() && !creation.busy,
                                    6 => creation.valid_name(),
                                    7 => !creation.busy,
                                    8 => creation.can_create(),
                                    9 => creation.busy,
                                    _ => false,
                                };
                            let row = step == 5
                                && (320.0..880.0).contains(&px)
                                && (380.0..575.0).contains(&py);
                            if event.kind == 6 {
                                XDefineCursor(d, w, if back || next || row { hand } else { arrow });
                                continue;
                            }
                            if input.button == 1 && back {
                                if step == 9 || step == 5 {
                                    creation.reset();
                                    step = 4;
                                } else {
                                    if step == 7 {
                                        creation.cancel_work();
                                    }
                                    step -= 1;
                                }
                                redraw!(true);
                            } else if input.button == 1 && next {
                                if step == 8 {
                                    creation.start_capture();
                                    step = 9;
                                } else if step == 9 {
                                    creation.cancel_capture();
                                } else if step == 7 && !creation.validation_passed() {
                                    creation.validate();
                                } else {
                                    step += 1;
                                }
                                if step == 7 {
                                    creation.validate();
                                }
                                redraw!(true);
                            } else if input.button == 1 && row {
                                let i = creation.offset + ((py - 380.0) / 39.0) as usize;
                                if i < creation.disks.len() {
                                    creation.selected = Some(i);
                                    redraw!(false);
                                }
                            } else if step == 5 && (input.button == 4 || input.button == 5) {
                                creation.offset = if input.button == 4 {
                                    creation.offset.saturating_sub(1)
                                } else {
                                    (creation.offset + 1)
                                        .min(creation.disks.len().saturating_sub(5))
                                };
                                redraw!(false);
                            } else if step >= 7 && (input.button == 4 || input.button == 5) {
                                let limit = if step == 9 {
                                    super::ui::creation_detail_lines(&creation.log)
                                        .len()
                                        .saturating_sub(4)
                                } else {
                                    super::ui::creation_detail_lines(&creation.lines)
                                        .len()
                                        .saturating_sub(8)
                                };
                                creation.detail_offset = if input.button == 4 && step == 9 {
                                    (creation.detail_offset + 1).min(limit)
                                } else if (input.button == 5 && step == 9) || input.button == 4 {
                                    creation.detail_offset.saturating_sub(1)
                                } else {
                                    (creation.detail_offset + 1).min(limit)
                                };
                                redraw!(false);
                            }
                            continue;
                        }
                        if step >= 4 || step == 0 {
                            let flash_menu = step == 4
                                && (350.0..850.0).contains(&px)
                                && (365.0..455.0).contains(&py);
                            let create_menu = step == 4
                                && (350.0..850.0).contains(&px)
                                && (475.0..565.0).contains(&py);
                            let menu_return = (step == 0 || step == 5)
                                && (219.0..267.0).contains(&px)
                                && (655.0..697.0).contains(&py);
                            if event.kind == 6 && step >= 4 {
                                XDefineCursor(
                                    d,
                                    w,
                                    if flash_menu || create_menu || menu_return {
                                        hand
                                    } else {
                                        arrow
                                    },
                                );
                                continue;
                            }
                            if input.button == 1 && (flash_menu || create_menu || menu_return) {
                                step = if flash_menu {
                                    0
                                } else if create_menu {
                                    creation.discover();
                                    5
                                } else {
                                    4
                                };
                                redraw!(true);
                                continue;
                            }
                            if step >= 4 {
                                continue;
                            }
                        }
                        let back = step > 0
                            && (step != 3
                                || flash_view.as_ref().is_some_and(|v| !v.busy && !v.completed))
                            && (219.0..267.0).contains(&px)
                            && (655.0..697.0).contains(&py);
                        let image_picker = step == 0
                            && !images.is_empty()
                            && images.len() > 1
                            && (350.0..850.0).contains(&px)
                            && (560.0..604.0).contains(&py);
                        let image_count = images.len().saturating_sub(image_offset).min(6);
                        let image_top = 610.0 - image_count as f64 * 38.0;
                        let image_option = step == 0
                            && image_expanded
                            && (350.0..850.0).contains(&px)
                            && (image_top..610.0).contains(&py);
                        let card = step == 0
                            && !image_expanded
                            && (350.0..850.0).contains(&px)
                            && (400.0..550.0).contains(&py);
                        let dropdown = step == 1
                            && (350.0..850.0).contains(&px)
                            && (458.0..506.0).contains(&py);
                        let select = step == 1
                            && target.is_some()
                            && !expanded
                            && (494.0..706.0).contains(&px)
                            && (538.0..587.0).contains(&py);
                        let validate = step == 2
                            && !manager.running()
                            && (300.0..560.0).contains(&px)
                            && (606.0..646.0).contains(&py);
                        let next = step == 2
                            && report.as_ref().is_some_and(|r| r.passed())
                            && (590.0..880.0).contains(&px)
                            && (606.0..646.0).contains(&py);
                        let mode_button = step == 2
                            && !manager.running()
                            && (770.0..935.0).contains(&px)
                            && (655.0..697.0).contains(&py);
                        let confirm_box = step == 3
                            && flash_view
                                .as_ref()
                                .is_some_and(|v| !v.busy && !v.completed && !v.failed)
                            && (300.0..570.0).contains(&px)
                            && (580.0..615.0).contains(&py);
                        let start_flash = step == 3
                            && confirmed
                            && flash_view
                                .as_ref()
                                .is_some_and(|v| !v.busy && !v.completed && !v.failed)
                            && (590.0..880.0).contains(&px)
                            && (620.0..662.0).contains(&py);
                        let cancel_preflight = step == 3
                            && flash_view.as_ref().is_some_and(|v| {
                                v.busy && v.status == flash::Stage::PreflightValidation.name()
                            })
                            && (590.0..880.0).contains(&px)
                            && (620.0..662.0).contains(&py);
                        let shutdown = step == 3
                            && artifact.is_some()
                            && flash_view.as_ref().is_some_and(|v| v.completed && !v.busy)
                            && (590.0..880.0).contains(&px)
                            && (620.0..662.0).contains(&py);
                        let count = disks.len().saturating_sub(offset).min(6);
                        let option = step == 1
                            && expanded
                            && (350.0..850.0).contains(&px)
                            && py >= 510.0
                            && py < 510.0 + count as f64 * 38.0;
                        if event.kind == 6 {
                            let active = back
                                || (step == 0
                                    && (219.0..267.0).contains(&px)
                                    && (655.0..697.0).contains(&py))
                                || image_picker
                                || image_option
                                || card
                                || dropdown
                                || select
                                || validate
                                || next
                                || mode_button
                                || option
                                || confirm_box
                                || start_flash
                                || shutdown
                                || cancel_preflight;
                            if active != pointing {
                                pointing = active;
                                XDefineCursor(d, w, if active { hand } else { arrow });
                            }
                            continue;
                        }
                        let before = (
                            step,
                            target,
                            expanded,
                            offset,
                            scroll,
                            mode == Mode::Full,
                            image_index,
                            image_expanded,
                            image_offset,
                        );
                        if input.button == 1 && image_option {
                            image_index = image_offset + ((py - image_top) / 38.0) as usize;
                            image_expanded = false;
                        } else if input.button == 1 && image_picker {
                            image_expanded = !image_expanded;
                            image_offset = 0;
                        } else if step == 0
                            && image_expanded
                            && (input.button == 4 || input.button == 5)
                        {
                            if input.button == 4 {
                                image_offset = image_offset.saturating_sub(1);
                            } else {
                                image_offset =
                                    (image_offset + 1).min(images.len().saturating_sub(6));
                            }
                        } else if input.button == 1 && cancel_preflight {
                            if flasher.cancel_preflight() {
                                if let Some(v) = flash_view.as_mut() {
                                    v.status = "Cancelling preflight".into();
                                }
                                redraw!(false);
                            }
                        } else if input.button == 1 && confirm_box {
                            confirmed = !confirmed;
                            if let Some(v) = flash_view.as_mut() {
                                v.confirmed = confirmed;
                            }
                            redraw!(true);
                        } else if input.button == 1 && start_flash {
                            if let Some(r) = report.clone() {
                                if flasher.start(r, confirmed).is_ok() {
                                    if let Some(v) = flash_view.as_mut() {
                                        v.busy = true;
                                        v.status = "PreflightValidation".into();
                                    }
                                    confirmed = false;
                                    redraw!(true);
                                }
                            }
                        } else if input.button == 1 && shutdown {
                            if let Some(path) = artifact.clone() {
                                if let Some(v) = flash_view.as_mut() {
                                    v.status = "Shutting down".into();
                                    v.detail = flash::shutdown::instruction().into();
                                    v.progress = "Then remove USB and power on manually.".into();
                                    v.busy = true;
                                }
                                redraw!(false);
                                let _ = flasher.shutdown(path);
                            }
                        } else if input.button == 1 && back {
                            if step >= 2 {
                                manager.invalidate();
                                checks.clear();
                                report = None;
                                scroll = 0;
                            }
                            if step == 3 {
                                flash_view = None;
                                confirmed = false;
                                artifact = None;
                            }
                            step -= 1;
                            expanded = false;
                            if step == 0 {
                                images =
                                    super::image_catalog::list(&super::image_catalog::data_dir());
                                display_names = image_names(&images);
                                image_index = 0;
                                image_expanded = false;
                                image_offset = 0;
                            }
                        } else if input.button == 1 && card {
                            manager.invalidate();
                            checks.clear();
                            report = None;
                            target = None;
                            scroll = 0;
                            offset = 0;
                            match validation::discover() {
                                Ok(ds) => {
                                    identities = ds;
                                    discovery_error.clear();
                                }
                                Err(e) => {
                                    identities.clear();
                                    eprintln!("Disk discovery: {e}");
                                    discovery_error = e;
                                }
                            }
                            disks = identities
                                .iter()
                                .map(|d| (d.path.clone(), super::chooser::label(d)))
                                .collect();
                            step = 1;
                        } else if input.button == 1 && dropdown {
                            expanded = !expanded;
                        } else if step == 1 && expanded && (input.button == 4 || input.button == 5)
                        {
                            if input.button == 4 {
                                offset = offset.saturating_sub(1);
                            } else {
                                offset = (offset + 1).min(disks.len().saturating_sub(6));
                            }
                        } else if input.button == 1 && step == 1 && expanded {
                            if option {
                                target = Some(offset + ((py - 510.0) / 38.0) as usize);
                                manager.invalidate();
                                checks.clear();
                                report = None;
                            }
                            expanded = false;
                        } else if input.button == 1 && select {
                            step = 2;
                        } else if input.button == 1 && validate {
                            if let Some(disk) = target.and_then(|i| identities.get(i)).cloned() {
                                if manager.start(validation::Request {
                                    image_root: super::image_catalog::data_dir(),
                                    image_directory: images
                                        .get(image_index)
                                        .cloned()
                                        .unwrap_or_else(|| "Windows11IoTEnterpriseLTSC".into()),
                                    target: disk,
                                    mode,
                                }) {
                                    checks.clear();
                                    report = None;
                                    scroll = 0;
                                }
                            }
                        } else if input.button == 1 && next {
                            confirmed = false;
                            artifact = None;
                            let r = report.as_ref().expect("validated report");
                            let plan = r.plan.as_ref().expect("validated plan");
                            flash_view=Some(super::ui::FlashView {
                                confirmed:false,busy:false,completed:false,failed:false,
                                status:flash::Stage::AwaitingConfirmation.name().into(),
                                detail:"WARNING: All existing partitions and data on the selected target disk will be permanently overwritten.".into(),
                                progress:format!("{} | {} | {} bytes | {}",r.target.path,r.target.model,r.target.bytes,plan.selected_profile),
                                stages:vec![format!("{} | {}",display_names.get(image_index).map(String::as_str).unwrap_or("Image unavailable"),plan.data_mode.name()),
                                    format!("Serial/RAID: {} | {} | {}",r.target.serial,r.target.raid_uuid,r.target.kind),
                                    format!("RAID: {}",r.raid),
                                    "EFI | MSR | Windows C | Data D | Recovery".into(),
                                    format!("C {:.2} GiB | D {:.2} GiB | Recovery 5",plan.planned_windows_bytes as f64/1073741824.0,plan.planned_data_bytes as f64/1073741824.0)],
                            });
                            step = 3;
                        } else if input.button == 1 && mode_button {
                            mode = if mode == Mode::Quick {
                                Mode::Full
                            } else {
                                Mode::Quick
                            };
                            manager.invalidate();
                            checks.clear();
                            report = None;
                            scroll = 0;
                        } else if step == 2 && (input.button == 4 || input.button == 5) {
                            if input.button == 4 {
                                scroll = scroll.saturating_sub(1);
                            } else {
                                scroll = scroll
                                    .saturating_add(1)
                                    .min(checks.len().saturating_mul(3).saturating_add(10));
                            }
                        }
                        if before
                            != (
                                step,
                                target,
                                expanded,
                                offset,
                                scroll,
                                mode == Mode::Full,
                                image_index,
                                image_expanded,
                                image_offset,
                            )
                            || (input.button == 1 && validate)
                        {
                            redraw!(true);
                        }
                    }
                    12 | 22 => {
                        let (
                            mut root,
                            mut x,
                            mut y,
                            mut width,
                            mut height,
                            mut border,
                            mut depth_out,
                        ) = (0, 0, 0, 0, 0, 0, 0);
                        XGetGeometry(
                            d,
                            w,
                            &mut root,
                            &mut x,
                            &mut y,
                            &mut width,
                            &mut height,
                            &mut border,
                            &mut depth_out,
                        );
                        if width == 0 || height == 0 {
                            continue;
                        }
                        let pixels = super::ui::fit(&design, width as usize, height as usize);
                        let old = previous_frame
                            .as_ref()
                            .filter(|(w, h, _)| animate && *w == width && *h == height);
                        let frames = if old.is_some() { 8 } else { 1 };
                        for frame in 1..=frames {
                            let blended;
                            let current =
                                if let Some((_, _, previous)) = old.filter(|_| frame < frames) {
                                    let t = frame as f32 / frames as f32;
                                    let weight = ((t * t * (3.0 - 2.0 * t)) * 256.0) as u32;
                                    blended = previous
                                        .iter()
                                        .zip(&pixels)
                                        .map(|(&a, &b)| super::ui::mix(a, b, weight))
                                        .collect::<Vec<_>>();
                                    &blended
                                } else {
                                    &pixels
                                };
                            let bytes = current.len() * 4;
                            let data = malloc(bytes);
                            if data.is_null() {
                                break;
                            }
                            std::ptr::copy_nonoverlapping(
                                current.as_ptr().cast::<u8>(),
                                data.cast::<u8>(),
                                bytes,
                            );
                            let image = XCreateImage(
                                d,
                                visual,
                                depth as c_uint,
                                2,
                                0,
                                data.cast(),
                                width,
                                height,
                                32,
                                0,
                            );
                            if !image.is_null() {
                                XPutImage(d, w, gc, image, 0, 0, 0, 0, width, height);
                                XDestroyImage(image);
                                XFlush(d);
                            } else {
                                extern "C" {
                                    fn free(ptr: *mut c_void);
                                }
                                free(data);
                                break;
                            }
                            if frame < frames {
                                std::thread::sleep(std::time::Duration::from_millis(16));
                            }
                        }
                        previous_frame = Some((width, height, pixels));
                        animate = false;
                    }
                    33 if !flasher.running()
                        && (*(std::ptr::addr_of!(event).cast::<ClientMessage>())).data[0]
                            as c_ulong
                            == close =>
                    {
                        break
                    }
                    _ => {}
                }
            }
            XFreeGC(d, gc);
            XFreeCursor(d, hand);
            XFreeCursor(d, arrow);
            XCloseDisplay(d);
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn main() {
    platform::run();
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn main() {
    eprintln!("This application supports Windows and Linux.");
}
