#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod ui;

#[cfg(target_os = "linux")]
mod chooser;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod command_runner;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod disk;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod image_catalog;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod json;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod partition_plan;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod validation;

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
            XSelectInput(d, w, (1 << 2) | (1 << 6) | (1 << 15) | (1 << 17));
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
            let mut design = super::ui::render();
            let mut step = 0usize;
            let mut disks: Vec<(String, String)> = Vec::new();
            let mut identities: Vec<super::disk::Disk> = Vec::new();
            let mut target: Option<usize> = None;
            let mut expanded = false;
            let mut offset: usize = 0;
            let mut manager = Manager::new();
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
                    if step == 1 && !discovery_error.is_empty() {
                        view.progress = discovery_error.clone();
                    }
                    design =
                        super::ui::render_home(step, &disks, target, expanded, offset, Some(&view));
                    animate = $animated;
                    XClearArea(d, w, 0, 0, 0, 0, 1);
                }};
            }
            XMapWindow(d, w);
            loop {
                let mut changed = false;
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
                        let back = step > 0
                            && (219.0..267.0).contains(&px)
                            && (655.0..697.0).contains(&py);
                        let card = step == 0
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
                        let count = disks.len().saturating_sub(offset).min(6);
                        let option = step == 1
                            && expanded
                            && (350.0..850.0).contains(&px)
                            && py >= 510.0
                            && py < 510.0 + count as f64 * 38.0;
                        if event.kind == 6 {
                            let active = back
                                || card
                                || dropdown
                                || select
                                || validate
                                || next
                                || mode_button
                                || option;
                            if active != pointing {
                                pointing = active;
                                XDefineCursor(d, w, if active { hand } else { arrow });
                            }
                            continue;
                        }
                        let before = (step, target, expanded, offset, scroll, mode == Mode::Full);
                        if input.button == 1 && back {
                            if step >= 2 {
                                manager.invalidate();
                                checks.clear();
                                report = None;
                                scroll = 0;
                            }
                            step -= 1;
                            expanded = false;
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
                                    target: disk,
                                    mode,
                                }) {
                                    checks.clear();
                                    report = None;
                                    scroll = 0;
                                }
                            }
                        } else if input.button == 1 && next {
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
                        if before != (step, target, expanded, offset, scroll, mode == Mode::Full)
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
                    33 if (*(std::ptr::addr_of!(event).cast::<ClientMessage>())).data[0]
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
