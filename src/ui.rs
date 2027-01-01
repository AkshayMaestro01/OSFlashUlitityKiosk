use std::f32::consts::PI;

const W: usize = 1200;
const H: usize = 760;
// Render the design at 3x resolution before fitting it to the display.
const SCALE: usize = 3;
const PIXEL_W: usize = W * SCALE;
const PIXEL_H: usize = H * SCALE;
const WHITE: u32 = 0xeaf3ff;
const MUTED: u32 = 0xa9bfd9;
const BLUE: u32 = 0x16aaff;
const CARD: u32 = 0x0b2240;

struct Canvas {
    pixels: Vec<u32>,
}

fn blend(a: u32, b: u32, opacity: f32) -> u32 {
    let t = opacity.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let x = ((a >> shift) & 255) as f32;
        let y = ((b >> shift) & 255) as f32;
        (x + (y - x) * t).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

impl Canvas {
    fn pixel(&mut self, x: i32, y: i32, color: u32, alpha: f32) {
        if x >= 0 && y >= 0 && x < PIXEL_W as i32 && y < PIXEL_H as i32 && alpha > 0.0 {
            let index = y as usize * PIXEL_W + x as usize;
            self.pixels[index] = blend(self.pixels[index], color, alpha);
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32) {
        let s = SCALE as f32;
        let (x, y, w, h, radius) = (x * s, y * s, w * s, h * s, radius * s);
        let r = radius.min(w / 2.0).min(h / 2.0);
        for py in y.floor() as i32..(y + h).ceil() as i32 {
            for px in x.floor() as i32..(x + w).ceil() as i32 {
                let dx = ((px as f32 + 0.5 - x - w / 2.0).abs() - (w / 2.0 - r)).max(0.0);
                let dy = ((py as f32 + 0.5 - y - h / 2.0).abs() - (h / 2.0 - r)).max(0.0);
                let coverage = (r + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
                self.pixel(px, py, color, coverage);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn outline(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        thickness: f32,
        border: u32,
        fill: u32,
    ) {
        self.rect(x, y, w, h, r, border);
        self.rect(
            x + thickness,
            y + thickness,
            w - 2.0 * thickness,
            h - 2.0 * thickness,
            (r - thickness).max(0.0),
            fill,
        );
    }

    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: u32) {
        let s = SCALE as f32;
        let (x1, y1, x2, y2, width) = (x1 * s, y1 * s, x2 * s, y2 * s, width * s);
        let (dx, dy) = (x2 - x1, y2 - y1);
        let length = dx * dx + dy * dy;
        let pad = width / 2.0 + 1.0;
        for y in (y1.min(y2) - pad).floor() as i32..(y1.max(y2) + pad).ceil() as i32 {
            for x in (x1.min(x2) - pad).floor() as i32..(x1.max(x2) + pad).ceil() as i32 {
                let (px, py) = (x as f32 + 0.5 - x1, y as f32 + 0.5 - y1);
                let t = if length > 0.0 {
                    ((px * dx + py * dy) / length).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let distance = (px - t * dx).hypot(py - t * dy);
                self.pixel(x, y, color, (width / 2.0 + 0.5 - distance).clamp(0.0, 1.0));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ellipse(
        &mut self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        width: f32,
        color: u32,
        start: f32,
        end: f32,
    ) {
        let mut previous = (cx + rx * start.cos(), cy + ry * start.sin());
        for i in 1..=48 {
            let t = start + (end - start) * i as f32 / 48.0;
            let next = (cx + rx * t.cos(), cy + ry * t.sin());
            self.line(previous.0, previous.1, next.0, next.1, width, color);
            previous = next;
        }
    }

    fn disk(&mut self, x: f32, y: f32, scale: f32, color: u32) {
        let (rx, ry) = (20.0 * scale, 7.0 * scale);
        let width = 2.8 * scale;
        self.ellipse(x, y - 10.0 * scale, rx, ry, width, color, 0.0, 2.0 * PI);
        for offset in [-1.0, 8.0] {
            self.ellipse(x, y + offset * scale, rx, ry, width, color, 0.0, PI);
        }
        self.line(
            x - rx,
            y - 10.0 * scale,
            x - rx,
            y + 8.0 * scale,
            width,
            color,
        );
        self.line(
            x + rx,
            y - 10.0 * scale,
            x + rx,
            y + 8.0 * scale,
            width,
            color,
        );
    }

    fn text(&mut self, sprite: &[u8], x: i32, y: i32, color: u32, centered: bool) {
        let w = u16::from_le_bytes([sprite[0], sprite[1]]) as i32;
        let h = u16::from_le_bytes([sprite[2], sprite[3]]) as i32;
        let x = x * SCALE as i32;
        let y = y * SCALE as i32;
        let left = if centered { x - w / 2 } else { x };
        for py in 0..h {
            for px in 0..w {
                let alpha = sprite[4 + (py * w + px) as usize] as f32 / 255.0;
                self.pixel(left + px, y + py, color, alpha);
            }
        }
    }

    fn mono(&mut self, text: &str, x: i32, y: i32, color: u32, max_chars: usize) {
        let atlas = include_bytes!("../assets/ascii.alpha");
        let cw = u16::from_le_bytes([atlas[0], atlas[1]]) as usize;
        let ch = u16::from_le_bytes([atlas[2], atlas[3]]) as usize;
        for (index, byte) in text.bytes().take(max_chars).enumerate() {
            let glyph = if (32..=126).contains(&byte) {
                (byte - 32) as usize
            } else {
                31
            };
            for py in 0..ch {
                for px in 0..cw {
                    let alpha = atlas[4 + glyph * cw * ch + py * cw + px] as f32 / 255.0;
                    self.pixel(
                        x * SCALE as i32 + (index * cw + px) as i32,
                        y * SCALE as i32 + py as i32,
                        color,
                        alpha,
                    );
                }
            }
        }
    }
}

// Wrap at glyph boundaries, preferring spaces for readable card text.
fn wrap_card_text(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    if width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let chars = word
            .chars()
            .map(|c| if c.is_ascii() { c } else { '?' })
            .collect::<Vec<_>>();
        if !line.is_empty() && line.len() + 1 + chars.len() <= width {
            line.push(' ');
            line.extend(chars);
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        for chunk in chars.chunks(width) {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line.extend(chunk);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        let last = lines.last_mut().unwrap();
        last.truncate(width.saturating_sub(3));
        last.push_str(&"..."[..width.min(3)]);
    }
    lines
}

fn card_text_width() -> usize {
    let atlas = include_bytes!("../assets/ascii.alpha");
    let glyph_width = u16::from_le_bytes([atlas[0], atlas[1]]) as usize;
    // Leave a right margin inside the kiosk panel.
    (930 - 300) * SCALE / glyph_width
}

#[cfg(target_os = "linux")]
pub fn creation_detail_lines(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| wrap_card_text(line, 50, usize::MAX))
        .collect()
}

#[cfg(target_os = "windows")]
pub fn render() -> Vec<u32> {
    render_state(0, &[], None, false, 0, None, "No image selected")
}

#[cfg(target_os = "linux")]
pub fn creation_menu(unavailable: bool) -> Vec<u32> {
    let mut c = Canvas {
        pixels: base_pixels().to_vec(),
    };
    if unavailable {
        c.outline(300.0, 340.0, 600.0, 260.0, 16.0, 2.0, 0x396a98, CARD);
        c.mono("Create OS Image", 350, 365, BLUE, 40);
        c.mono(
            "Physical capture is currently disabled.",
            350,
            415,
            WHITE,
            45,
        );
        c.mono(
            "Disposable Linux NTFS integration tests",
            350,
            450,
            MUTED,
            45,
        );
        c.mono(
            "and source validation are required first.",
            350,
            478,
            MUTED,
            45,
        );
        c.outline(219.0, 655.0, 48.0, 42.0, 8.0, 1.5, BLUE, CARD);
        c.mono("<", 235, 664, WHITE, 1);
    } else {
        for (y, title, detail) in [
            (
                365.0,
                "Flash OS Image",
                "Deploy an existing image to a target disk",
            ),
            (
                475.0,
                "Create OS Image",
                "Prepare an image from a Windows IPC",
            ),
        ] {
            c.outline(350.0, y, 500.0, 90.0, 12.0, 2.0, BLUE, CARD);
            c.mono(title, 380, y as i32 + 14, WHITE, 40);
            c.mono(detail, 380, y as i32 + 45, MUTED, 42);
        }
    }
    c.pixels
}

#[cfg(target_os = "linux")]
pub fn creation_wizard(step: usize, w: &crate::creation_wizard::Wizard) -> Vec<u32> {
    let mut c = Canvas {
        pixels: base_pixels().to_vec(),
    };
    let labels: [&[u8]; 4] = [
        include_bytes!("../assets/create-source.alpha"),
        include_bytes!("../assets/create-configure.alpha"),
        include_bytes!("../assets/validate.alpha"),
        include_bytes!("../assets/create-verify.alpha"),
    ];
    step_indicator(&mut c, step.saturating_sub(5).min(3), labels);
    c.outline(300.0, 330.0, 600.0, 290.0, 14.0, 2.0, 0x396a98, CARD);
    match step {
        5 => {
            c.mono("Select a source disk", 325, 345, BLUE, 45);
            for (i, disk) in w.disks.iter().enumerate().skip(w.offset).take(5) {
                let y = 380 + (i - w.offset) as i32 * 39;
                if w.selected == Some(i) {
                    c.rect(320.0, y as f32, 560.0, 37.0, 5.0, 0x205781);
                }
                c.mono(
                    &format!(
                        "{}  {}  {:.1} GiB",
                        disk.path,
                        disk.model,
                        disk.bytes as f64 / 1073741824.0
                    ),
                    330,
                    y + 8,
                    WHITE,
                    55,
                );
            }
            if w.disks.is_empty() {
                for (i, line) in w.lines.iter().take(4).enumerate() {
                    c.mono(line, 325, 390 + i as i32 * 24, MUTED, 55);
                }
            }
            if let Some(d) = w.selected.and_then(|i| w.disks.get(i)) {
                c.mono(
                    &format!("Serial: {}  WWN: {}", d.serial, d.wwn),
                    325,
                    590,
                    MUTED,
                    55,
                );
            }
        }
        6 => {
            c.mono("Image Name", 325, 360, BLUE, 40);
            c.outline(325.0, 395.0, 550.0, 45.0, 7.0, 1.5, BLUE, 0x081b33);
            c.mono(&format!("{}|", w.name), 337, 407, WHITE, 43);
            let filename = crate::image_creation::ImageName::parse(&w.name)
                .map(|n| n.filename())
                .unwrap_or_else(|_| "Enter a valid, unused name".into());
            c.mono(&filename, 325, 460, MUTED, 55);
            if let Some(d) = w.selected.and_then(|i| w.disks.get(i)) {
                c.mono(
                    &format!("Source: {}  {}", d.path, d.model),
                    325,
                    510,
                    MUTED,
                    55,
                );
                c.mono(
                    &format!("Bus: {}  Sector: {}/{}", d.transport, d.logical, d.physical),
                    325,
                    536,
                    MUTED,
                    55,
                );
            }
        }
        7 | 8 => {
            c.mono(
                if step == 7 {
                    if !w.busy && !w.validation_passed() {
                        "Source validation failed"
                    } else {
                        "Read-only source inspection"
                    }
                } else {
                    "Review image creation"
                },
                325,
                345,
                BLUE,
                50,
            );
            let lines = creation_detail_lines(&w.lines);
            for (i, line) in lines.iter().skip(w.detail_offset).take(8).enumerate() {
                c.mono(line, 325, 375 + i as i32 * 25, MUTED, 55);
            }
            if step == 8 {
                c.mono(
                    if w.is_fixture() {
                        "Disposable virtual disk only."
                    } else {
                        "Source remains read-only. Output goes to DATA."
                    },
                    325,
                    585,
                    WHITE,
                    55,
                );
            }
        }
        9 => {
            c.mono(
                if w.completed {
                    "OS Image Created Successfully"
                } else if w.busy {
                    "Creating and verifying image"
                } else {
                    "Creation stopped"
                },
                325,
                345,
                BLUE,
                55,
            );
            for (i, line) in creation_detail_lines(&w.lines).iter().take(2).enumerate() {
                c.mono(line, 325, 380 + i as i32 * 25, WHITE, 50);
            }
            let log = creation_detail_lines(&w.log);
            let start = log.len().saturating_sub(4 + w.detail_offset);
            for (i, line) in log.iter().skip(start).take(4).enumerate() {
                c.mono(line, 325, 435 + i as i32 * 23, MUTED, 50);
            }
            if let Some(started) = w.started {
                c.mono(&w.free_storage, 325, 525, MUTED, 55);
                c.mono(&w.storage, 325, 549, MUTED, 55);
                c.mono(
                    &format!("Elapsed: {:.1}s", started.elapsed().as_secs_f64()),
                    325,
                    580,
                    MUTED,
                    40,
                );
            }
        }
        _ => {}
    }
    if step < 8 || (step == 8 && w.can_create()) || (step == 9 && w.busy) {
        c.outline(645.0, 630.0, 235.0, 42.0, 8.0, 1.5, 0x396a98, CARD);
        c.mono(
            match step {
                5 => "Configure Image",
                6 => "Validate",
                7 if !w.validation_passed() && !w.busy => "Retry validation",
                8 if w.is_fixture() => "Create Test Image",
                8 => "Create Image",
                9 => "Cancel",
                _ => "Review",
            },
            662,
            639,
            BLUE,
            23,
        );
    }
    c.outline(219.0, 655.0, 48.0, 42.0, 8.0, 1.5, BLUE, CARD);
    c.mono("<", 235, 664, WHITE, 1);
    c.pixels
}

#[cfg(target_os = "linux")]
pub fn menu_back(pixels: Vec<u32>) -> Vec<u32> {
    let mut c = Canvas { pixels };
    c.outline(219.0, 655.0, 48.0, 42.0, 8.0, 1.5, BLUE, CARD);
    c.mono("<", 235, 664, WHITE, 1);
    c.pixels
}

#[cfg(target_os = "linux")]
pub fn catalog_picker(
    pixels: Vec<u32>,
    names: &[String],
    selected: usize,
    expanded: bool,
    offset: usize,
) -> Vec<u32> {
    let mut c = Canvas { pixels };
    if names.len() <= 1 {
        return c.pixels;
    }
    c.rect(355.0, 480.0, 490.0, 55.0, 0.0, 0x102d50);
    c.mono(
        names
            .get(selected)
            .map(String::as_str)
            .unwrap_or("No image selected"),
        375,
        495,
        WHITE,
        38,
    );
    c.outline(350.0, 560.0, 500.0, 44.0, 8.0, 1.5, 0x396a98, CARD);
    c.mono("Choose image", 370, 570, BLUE, 30);
    if expanded {
        let count = names.len().saturating_sub(offset).min(6);
        c.outline(
            350.0,
            610.0 - count as f32 * 38.0,
            500.0,
            count as f32 * 38.0,
            6.0,
            1.5,
            0x396a98,
            0x102b49,
        );
        for i in 0..count {
            let y = 610.0 - count as f32 * 38.0 + i as f32 * 38.0;
            if selected == offset + i {
                c.rect(353.0, y + 1.0, 494.0, 36.0, 4.0, 0x205781);
            }
            c.mono(&names[offset + i], 365, y as i32 + 7, WHITE, 40);
        }
    }
    c.pixels
}

pub struct FlashView {
    pub confirmed: bool,
    pub busy: bool,
    pub completed: bool,
    pub failed: bool,
    pub status: String,
    pub detail: String,
    pub progress: String,
    pub stages: Vec<String>,
}
pub struct ValidationView {
    pub flash: Option<FlashView>,
    pub summary: Vec<String>,
    pub layout_preview: Vec<String>,
    pub rows: Vec<(String, u32)>,
    pub progress: String,
    pub running: bool,
    pub passed: bool,
    pub finished: bool,
    pub full: bool,
}

#[cfg(target_os = "linux")]
pub fn render_home(
    step: usize,
    disks: &[(String, String)],
    selected: Option<usize>,
    expanded: bool,
    offset: usize,
    validation: Option<&ValidationView>,
    image_name: &str,
) -> Vec<u32> {
    render_state(
        step, disks, selected, expanded, offset, validation, image_name,
    )
}

fn render_state(
    step: usize,
    disks: &[(String, String)],
    selected: Option<usize>,
    expanded: bool,
    offset: usize,
    validation: Option<&ValidationView>,
    image_name: &str,
) -> Vec<u32> {
    let mut c = Canvas {
        pixels: base_pixels().to_vec(),
    };
    let labels: [&[u8]; 4] = [
        include_bytes!("../assets/step1.alpha"),
        include_bytes!("../assets/choose.alpha"),
        include_bytes!("../assets/validate.alpha"),
        include_bytes!("../assets/flash.alpha"),
    ];
    step_indicator(&mut c, step.min(3), labels);
    match step {
        0 => {
            c.outline(350.0, 400.0, 500.0, 150.0, 16.0, 2.0, BLUE, 0x102d50);
            // Windows-style four-pane icon.
            for (x, y) in [(579., 421.), (602., 421.), (579., 444.), (602., 444.)] {
                c.rect(x, y, 19.0, 19.0, 2.0, BLUE);
            }
            let count = image_name.bytes().take(42).count() as i32;
            c.mono(image_name, 600 - count * 11 / 2, 487, WHITE, 42);
        }
        1 => {
            c.text(
                include_bytes!("../assets/imagelabel.alpha"),
                350,
                365,
                MUTED,
                false,
            );
            c.mono(image_name, 350, 394, WHITE, 44);
            c.text(
                include_bytes!("../assets/disklabel.alpha"),
                350,
                429,
                MUTED,
                false,
            );
            c.outline(350.0, 458.0, 500.0, 48.0, 8.0, 1.5, 0x396a98, 0x081b33);
            let caption = selected
                .and_then(|i| disks.get(i))
                .map(|d| d.1.as_str())
                .unwrap_or("Choose a disk");
            c.mono(caption, 364, 470, WHITE, 40);
            c.line(823.0, 478.0, 830.0, 485.0, 2.0, BLUE);
            c.line(830.0, 485.0, 837.0, 478.0, 2.0, BLUE);
            c.rect(
                494.0,
                538.0,
                212.0,
                49.0,
                9.0,
                if selected.is_some() {
                    0x008ef0
                } else {
                    0x29435e
                },
            );
            c.text(
                include_bytes!("../assets/targetbutton.alpha"),
                600,
                551,
                if selected.is_some() { WHITE } else { MUTED },
                true,
            );
            if expanded {
                let count = disks.len().saturating_sub(offset).min(6);
                let height = count.max(1) as f32 * 38.0;
                c.outline(350.0, 510.0, 500.0, height, 7.0, 1.5, 0x396a98, 0x102b49);
                if count == 0 {
                    c.mono("No disks found", 364, 517, MUTED, 40);
                }
                for i in 0..count {
                    let y = 510 + i as i32 * 38;
                    if selected == Some(offset + i) {
                        c.rect(353.0, y as f32 + 2.0, 494.0, 34.0, 4.0, 0x174c78);
                    }
                    c.mono(&disks[offset + i].1, 364, y + 7, WHITE, 40);
                }
            }
            if let Some(v) = validation {
                if v.progress != "Ready to validate" {
                    for (i, chunk) in v
                        .progress
                        .chars()
                        .collect::<Vec<_>>()
                        .chunks(55)
                        .take(3)
                        .enumerate()
                    {
                        c.mono(
                            &chunk.iter().collect::<String>(),
                            350,
                            576 + i as i32 * 23,
                            0xffbf55,
                            55,
                        );
                    }
                }
            }
        }
        2 => {
            if let Some(v) = validation {
                for (i, line) in v.summary.iter().take(3).enumerate() {
                    c.mono(line, 250, 346 + i as i32 * 24, MUTED, 65);
                }
                c.mono(&v.progress, 250, 423, BLUE, 65);
                c.outline(245.0, 450.0, 710.0, 144.0, 8.0, 1.5, 0x396a98, 0x081b33);
                for (i, (line, color)) in v.rows.iter().take(4).enumerate() {
                    c.mono(line, 257, 456 + i as i32 * 33, *color, 63);
                }
                let button = if v.running {
                    "Validating..."
                } else if v.finished {
                    "Retry Validation"
                } else {
                    "Validate"
                };
                c.rect(
                    300.0,
                    606.0,
                    260.0,
                    40.0,
                    8.0,
                    if v.running { 0x29435e } else { 0x008ef0 },
                );
                c.mono(button, 340, 615, WHITE, 19);
                c.rect(
                    590.0,
                    606.0,
                    290.0,
                    40.0,
                    8.0,
                    if v.passed { 0x008ef0 } else { 0x29435e },
                );
                c.mono(
                    "Continue to Flash",
                    636,
                    615,
                    if v.passed { WHITE } else { MUTED },
                    20,
                );
                c.mono(
                    if v.full { "Mode: FULL" } else { "Mode: QUICK" },
                    770,
                    660,
                    BLUE,
                    15,
                );
            }
        }
        _ => {
            if let Some(v) = validation {
                if let Some(f) = &v.flash {
                    c.mono(&f.status, 300, 344, BLUE, 65);
                    let detail = wrap_card_text(&f.detail, card_text_width(), 2);
                    for (i, line) in detail.iter().enumerate() {
                        c.mono(
                            line,
                            300,
                            373 + i as i32 * 24,
                            if f.failed {
                                0xff6878
                            } else if !f.busy && !f.completed {
                                0xffbf55
                            } else {
                                MUTED
                            },
                            70,
                        );
                    }
                    let (stage_y, stage_count) = if f.busy {
                        let progress = wrap_card_text(&f.progress, card_text_width(), 3);
                        let count = progress.len().max(1);
                        for (i, line) in progress.iter().enumerate() {
                            c.mono(line, 300, 425 + i as i32 * 24, WHITE, card_text_width());
                        }
                        let y = 454 + (count as i32 - 1) * 24;
                        (y, ((595 - y) / 25 + 1).clamp(0, 5) as usize)
                    } else {
                        c.mono(&f.progress, 300, 425, WHITE, card_text_width());
                        (454, 5)
                    };
                    for (i, line) in f.stages.iter().take(stage_count).enumerate() {
                        c.mono(line, 300, stage_y + i as i32 * 25, MUTED, card_text_width());
                    }
                    if f.busy && f.status == "PreflightValidation" {
                        c.rect(590.0, 620.0, 290.0, 42.0, 8.0, BLUE);
                        c.mono("Cancel preflight", 644, 629, WHITE, 25);
                    }
                    if !f.busy && !f.completed && !f.failed {
                        c.outline(
                            300.0,
                            585.0,
                            24.0,
                            24.0,
                            4.0,
                            2.0,
                            BLUE,
                            if f.confirmed { BLUE } else { CARD },
                        );
                        c.mono(
                            "I understand all target data will be erased",
                            337,
                            584,
                            WHITE,
                            58,
                        );
                        c.rect(
                            590.0,
                            620.0,
                            290.0,
                            42.0,
                            8.0,
                            if f.confirmed { BLUE } else { 0x29435e },
                        );
                        c.mono("Start Flashing", 644, 629, WHITE, 25);
                    } else if f.completed && !f.busy {
                        c.rect(590.0, 620.0, 290.0, 42.0, 8.0, BLUE);
                        c.mono("Shutdown", 667, 629, WHITE, 20);
                    }
                } else {
                    c.mono("Final partition layout", 350, 347, BLUE, 40);
                    for (i, line) in v.layout_preview.iter().take(5).enumerate() {
                        c.mono(line, 350, 385 + i as i32 * 35, WHITE, 55);
                    }
                }
            }
        }
    }
    if step > 0 {
        c.outline(219.0, 655.0, 48.0, 42.0, 8.0, 1.5, 0x396a98, 0x102b49);
        c.line(251.0, 676.0, 234.0, 676.0, 2.5, WHITE);
        c.line(234.0, 676.0, 241.0, 669.0, 2.5, WHITE);
        c.line(234.0, 676.0, 241.0, 683.0, 2.5, WHITE);
    }
    c.pixels
}

fn step_indicator(c: &mut Canvas, step: usize, labels: [&[u8]; 4]) {
    let positions = [315.0, 505.0, 695.0, 885.0];
    let numbers: [&[u8]; 4] = [
        include_bytes!("../assets/one.alpha"),
        include_bytes!("../assets/two.alpha"),
        include_bytes!("../assets/three.alpha"),
        include_bytes!("../assets/four.alpha"),
    ];
    c.line(315.0, 270.0, 885.0, 270.0, 2.5, 0x345a81);
    c.line(315.0, 270.0, positions[step.min(3)], 270.0, 2.5, BLUE);
    for i in 0..4 {
        let x = positions[i];
        c.outline(
            x - 18.0,
            252.0,
            36.0,
            36.0,
            18.0,
            2.0,
            0x527ba6,
            if i <= step { 0x008ef0 } else { CARD },
        );
        c.text(numbers[i], x as i32, 260, WHITE, true);
        c.text(
            labels[i],
            x as i32,
            297,
            if i == step { BLUE } else { MUTED },
            true,
        );
    }
}

// The header, background and frame are identical across all UI states.
fn base_pixels() -> &'static [u32] {
    static BASE: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let mut c = Canvas {
            pixels: vec![0; PIXEL_W * PIXEL_H],
        };
        for y in 0..PIXEL_H {
            for x in 0..PIXEL_W {
                let distance = ((x as f32 / SCALE as f32 - 600.0) / 650.0)
                    .hypot((y as f32 / SCALE as f32 - 340.0) / 420.0);
                c.pixels[y * PIXEL_W + x] =
                    blend(0x06162c, 0x07519b, (1.0 - distance).max(0.0) * 0.75);
            }
        }
        c.rect(0.0, 0.0, 1200.0, 56.0, 0.0, 0x0a1d36);
        c.rect(0.0, 55.0, 1200.0, 1.0, 0.0, 0x28547b);
        c.disk(37.0, 29.0, 0.72, BLUE);
        c.text(
            include_bytes!("../assets/header.alpha"),
            67,
            17,
            WHITE,
            false,
        );
        c.rect(181.0, 85.0, 838.0, 646.0, 24.0, 0x07162a);
        c.outline(181.0, 77.0, 838.0, 646.0, 24.0, 1.5, 0x285c8c, CARD);
        c.disk(600.0, 123.0, 1.15, BLUE);
        c.text(
            include_bytes!("../assets/title.alpha"),
            600,
            154,
            WHITE,
            true,
        );
        c.text(
            include_bytes!("../assets/subtitle.alpha"),
            600,
            207,
            MUTED,
            true,
        );
        c.pixels
    })
}

// Interpolate packed RGB pixels with an 8-bit fractional weight.
pub fn mix(a: u32, b: u32, weight: u32) -> u32 {
    let inv = 256 - weight;
    let rb = (((a & 0x00ff00ff) * inv + (b & 0x00ff00ff) * weight) >> 8) & 0x00ff00ff;
    let g = (((a & 0x0000ff00) * inv + (b & 0x0000ff00) * weight) >> 8) & 0x0000ff00;
    rb | g
}

fn samples(source_len: usize, dest_len: usize) -> Vec<(usize, usize, u32)> {
    (0..dest_len)
        .map(|i| {
            let pos = ((i as f64 + 0.5) * source_len as f64 / dest_len as f64 - 0.5)
                .clamp(0.0, (source_len - 1) as f64);
            let lo = pos as usize;
            (
                lo,
                (lo + 1).min(source_len - 1),
                ((pos - lo as f64) * 256.0) as u32,
            )
        })
        .collect()
}

// Fit the high-resolution design to the client area using bilinear sampling.
pub fn fit(source: &[u32], width: usize, height: usize) -> Vec<u32> {
    let mut output = vec![0x06162c; width * height];
    if width == 0 || height == 0 {
        return output;
    }
    let scale = (width as f64 / W as f64).min(height as f64 / H as f64);
    let dw = ((W as f64 * scale).round() as usize).max(1).min(width);
    let dh = ((H as f64 * scale).round() as usize).max(1).min(height);
    let (ox, oy) = ((width - dw) / 2, (height - dh) / 2);
    // Extend the outer background through the unused area on wide displays.
    for y in 0..height {
        let sy = ((y.saturating_sub(oy) * PIXEL_H) / dh).min(PIXEL_H - 1);
        for x in 0..width {
            output[y * width + x] = if x < ox {
                source[sy * PIXEL_W]
            } else {
                source[sy * PIXEL_W + PIXEL_W - 1]
            };
        }
    }
    let xs = samples(PIXEL_W, dw);
    let ys = samples(PIXEL_H, dh);
    for (y, &(y0, y1, wy)) in ys.iter().enumerate() {
        for (x, &(x0, x1, wx)) in xs.iter().enumerate() {
            let top = mix(source[y0 * PIXEL_W + x0], source[y0 * PIXEL_W + x1], wx);
            let bottom = mix(source[y1 * PIXEL_W + x0], source[y1 * PIXEL_W + x1], wx);
            output[(y + oy) * width + x + ox] = mix(top, bottom, wy);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warning_wraps_inside_card() {
        let warning = "WARNING: All existing partitions and data on the selected target disk will be permanently overwritten.";
        let width = card_text_width();
        let lines = wrap_card_text(warning, width, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| line.len() <= width));
        assert_eq!(lines.join(" "), warning);
    }

    #[test]
    fn transfer_status_keeps_eta_visible() {
        let status = "99.9% | 29787947008 / 29787947008 bytes | 123.4 MiB/s | ETA 1234s";
        let lines = wrap_card_text(status, card_text_width(), 3);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| line.len() <= card_text_width()));
        assert_eq!(lines.join(" "), status);
    }

    #[test]
    fn long_details_are_bounded() {
        let lines = wrap_card_text(&"x".repeat(1000), 20, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| line.len() <= 20));
        assert!(lines[1].ends_with("..."));
    }
}
