#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

const WELCOME: &str = "Welcome to the world of OS Flashing Utility";

#[cfg(target_os = "windows")]
mod platform {
    use super::WELCOME;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    type Handle = *mut c_void;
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
    #[link(name = "user32")]
    extern "system" {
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
        fn FillRect(dc: Handle, rect: *const Rect, brush: Handle) -> i32;
        fn DrawTextW(dc: Handle, text: *const u16, len: i32, rect: *mut Rect, flags: u32) -> i32;
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn CreateSolidBrush(color: u32) -> Handle;
        fn DeleteObject(object: Handle) -> i32;
        fn SetTextColor(dc: Handle, color: u32) -> u32;
        fn SetBkMode(dc: Handle, mode: i32) -> i32;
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
            0x000F => {
                let mut paint: Paint = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut paint);
                let mut rect: Rect = std::mem::zeroed();
                GetClientRect(hwnd, &mut rect);
                let brush = CreateSolidBrush(0x241914);
                FillRect(dc, &rect, brush);
                DeleteObject(brush);
                SetTextColor(dc, 0xFAF0EB);
                SetBkMode(dc, 1);
                let text = wide(WELCOME);
                DrawTextW(dc, text.as_ptr(), -1, &mut rect, 0x0001 | 0x0004 | 0x0020);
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
            let title = wide("OS Flashing Utility");
            let hwnd = CreateWindowExW(
                0,
                name.as_ptr(),
                title.as_ptr(),
                0x00CF0000,
                i32::MIN,
                i32::MIN,
                900,
                540,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            );
            assert!(!hwnd.is_null(), "Unable to create window");
            ShowWindow(hwnd, 5);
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
    use super::WELCOME;
    use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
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
    #[link(name = "X11")]
    extern "C" {
        fn XOpenDisplay(name: *const c_char) -> *mut Display;
        fn XDefaultScreen(d: *mut Display) -> c_int;
        fn XRootWindow(d: *mut Display, screen: c_int) -> Window;
        fn XBlackPixel(d: *mut Display, screen: c_int) -> c_ulong;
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
        fn XInternAtom(d: *mut Display, name: *const c_char, only: c_int) -> c_ulong;
        fn XSetWMProtocols(d: *mut Display, w: Window, atoms: *mut c_ulong, count: c_int) -> c_int;
        fn XMapWindow(d: *mut Display, w: Window) -> c_int;
        fn XCreateGC(d: *mut Display, w: Window, mask: c_ulong, values: *mut c_void)
            -> *mut c_void;
        fn XSetForeground(d: *mut Display, gc: *mut c_void, color: c_ulong) -> c_int;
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
        fn XClearWindow(d: *mut Display, w: Window) -> c_int;
        fn XDrawString(
            d: *mut Display,
            w: Window,
            gc: *mut c_void,
            x: c_int,
            y: c_int,
            text: *const c_char,
            len: c_int,
        ) -> c_int;
        fn XFlush(d: *mut Display) -> c_int;
        fn XFreeGC(d: *mut Display, gc: *mut c_void) -> c_int;
        fn XCloseDisplay(d: *mut Display) -> c_int;
    }
    pub fn run() {
        unsafe {
            let d = XOpenDisplay(std::ptr::null());
            assert!(
                !d.is_null(),
                "Cannot open X display. Run in a desktop session with X11 or XWayland."
            );
            let screen = XDefaultScreen(d);
            let w = XCreateSimpleWindow(
                d,
                XRootWindow(d, screen),
                0,
                0,
                900,
                540,
                0,
                0,
                XBlackPixel(d, screen),
            );
            XStoreName(d, w, CString::new("OS Flashing Utility").unwrap().as_ptr());
            XSelectInput(d, w, (1 << 15) | (1 << 17));
            let mut close = XInternAtom(d, c"WM_DELETE_WINDOW".as_ptr(), 0);
            XSetWMProtocols(d, w, &mut close, 1);
            let gc = XCreateGC(d, w, 0, std::ptr::null_mut());
            XSetForeground(d, gc, 0xffffff);
            XMapWindow(d, w);
            loop {
                let mut event = Event { data: [0; 24] };
                XNextEvent(d, &mut event);
                match event.kind {
                    12 | 22 => {
                        let (mut root, mut x, mut y, mut width, mut height, mut border, mut depth) =
                            (0, 0, 0, 0, 0, 0, 0);
                        XGetGeometry(
                            d,
                            w,
                            &mut root,
                            &mut x,
                            &mut y,
                            &mut width,
                            &mut height,
                            &mut border,
                            &mut depth,
                        );
                        XClearWindow(d, w);
                        // Xlib's default fixed font is 6 pixels wide, with a 13-pixel height.
                        XDrawString(
                            d,
                            w,
                            gc,
                            (width as i32 - WELCOME.len() as i32 * 6) / 2,
                            height as i32 / 2 + 4,
                            WELCOME.as_ptr().cast(),
                            WELCOME.len() as c_int,
                        );
                        XFlush(d);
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
