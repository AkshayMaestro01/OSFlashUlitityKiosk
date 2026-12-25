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

    fn dashed(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let r = 13.0;
        for i in 0..((w - 2.0 * r) / 13.0) as i32 {
            let a = x + r + i as f32 * 13.0;
            self.line(a, y, a + 7.0, y, 2.0, BLUE);
            self.line(a, y + h, a + 7.0, y + h, 2.0, BLUE);
        }
        for i in 0..((h - 2.0 * r) / 13.0) as i32 {
            let a = y + r + i as f32 * 13.0;
            self.line(x, a, x, a + 7.0, 2.0, BLUE);
            self.line(x + w, a, x + w, a + 7.0, 2.0, BLUE);
        }
        for (cx, cy, start) in [
            (x + r, y + r, PI),
            (x + w - r, y + r, 1.5 * PI),
            (x + w - r, y + h - r, 0.0),
            (x + r, y + h - r, 0.5 * PI),
        ] {
            self.ellipse(cx, cy, r, r, 2.0, BLUE, start, start + PI / 2.0);
        }
    }
}

pub fn render() -> Vec<u32> {
    render_state(false, &[], None, false, 0)
}

#[cfg(target_os = "linux")]
pub fn render_home(
    disks: &[(String, String)],
    selected: Option<usize>,
    expanded: bool,
    offset: usize,
) -> Vec<u32> {
    render_state(true, disks, selected, expanded, offset)
}

fn render_state(
    image_selected: bool,
    disks: &[(String, String)],
    selected: Option<usize>,
    expanded: bool,
    offset: usize,
) -> Vec<u32> {
    let mut c = Canvas {
        pixels: vec![0; PIXEL_W * PIXEL_H],
    };
    for y in 0..PIXEL_H {
        for x in 0..PIXEL_W {
            let distance = ((x as f32 / SCALE as f32 - 600.0) / 650.0)
                .hypot((y as f32 / SCALE as f32 - 340.0) / 420.0);
            c.pixels[y * PIXEL_W + x] = blend(0x06162c, 0x07519b, (1.0 - distance).max(0.0) * 0.75);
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
    c.line(360.0, 270.0, 840.0, 270.0, 2.5, 0x345a81);
    c.line(
        360.0,
        270.0,
        if selected.is_some() {
            840.0
        } else if image_selected {
            600.0
        } else {
            360.0
        },
        270.0,
        2.5,
        BLUE,
    );
    c.rect(342.0, 252.0, 36.0, 36.0, 18.0, BLUE);
    c.outline(582.0, 252.0, 36.0, 36.0, 18.0, 2.0, 0x527ba6, CARD);
    c.outline(822.0, 252.0, 36.0, 36.0, 18.0, 2.0, 0x527ba6, CARD);
    c.text(
        include_bytes!("../assets/one.alpha"),
        360,
        260,
        0xffffff,
        true,
    );
    c.text(include_bytes!("../assets/two.alpha"), 600, 260, WHITE, true);
    c.text(
        include_bytes!("../assets/three.alpha"),
        840,
        260,
        WHITE,
        true,
    );
    c.text(
        include_bytes!("../assets/step1.alpha"),
        360,
        297,
        BLUE,
        true,
    );
    c.text(
        include_bytes!("../assets/choose.alpha"),
        600,
        297,
        MUTED,
        true,
    );
    c.text(
        include_bytes!("../assets/flash.alpha"),
        840,
        297,
        MUTED,
        true,
    );
    c.dashed(218.0, 337.0, 764.0, 249.0);
    // Document icon
    let color = 0x58bcff;
    for (x1, y1, x2, y2) in [
        (580., 362., 607., 362.),
        (607., 362., 620., 375.),
        (620., 375., 620., 407.),
        (620., 407., 580., 407.),
        (580., 407., 580., 362.),
        (607., 362., 607., 375.),
        (607., 375., 620., 375.),
        (588., 385., 610., 385.),
        (588., 394., 605., 394.),
    ] {
        c.line(x1, y1, x2, y2, 2.5, color);
    }
    c.text(
        include_bytes!("../assets/select.alpha"),
        600,
        422,
        WHITE,
        true,
    );
    c.text(
        include_bytes!("../assets/hint.alpha"),
        600,
        461,
        MUTED,
        true,
    );
    c.rect(506.0, 502.0, 188.0, 49.0, 9.0, 0x008ef0);
    c.text(
        include_bytes!("../assets/browse.alpha"),
        600,
        515,
        0xffffff,
        true,
    );
    c.line(219.0, 612.0, 981.0, 612.0, 1.2, 0x345575);
    c.text(
        if image_selected {
            include_bytes!("../assets/selected.alpha").as_slice()
        } else {
            include_bytes!("../assets/status.alpha").as_slice()
        },
        219,
        632,
        MUTED,
        false,
    );
    c.disk(230.0, 682.0, 0.5, MUTED);
    c.text(
        include_bytes!("../assets/disklabel.alpha"),
        249,
        674,
        MUTED,
        false,
    );
    c.outline(480.0, 651.0, 500.0, 48.0, 8.0, 1.5, 0x396a98, 0x081b33);
    let caption = selected
        .and_then(|i| disks.get(i))
        .map(|d| d.1.as_str())
        .unwrap_or(if image_selected {
            "Choose a disk"
        } else {
            "Select image first"
        });
    c.mono(
        caption,
        494,
        662,
        if image_selected { WHITE } else { MUTED },
        40,
    );
    c.line(953.0, 671.0, 960.0, 678.0, 2.0, BLUE);
    c.line(960.0, 678.0, 967.0, 671.0, 2.0, BLUE);
    if expanded {
        let count = disks.len().saturating_sub(offset).min(6);
        let top = 645.0 - count.max(1) as f32 * 38.0;
        c.outline(480.0, top, 500.0, 645.0 - top, 7.0, 1.5, 0x396a98, 0x102b49);
        if count == 0 {
            c.mono("No disks found", 494, top as i32 + 7, MUTED, 40);
        }
        for i in 0..count {
            let y = top + i as f32 * 38.0;
            if selected == Some(offset + i) {
                c.rect(483.0, y + 2.0, 494.0, 34.0, 4.0, 0x174c78);
            }
            c.mono(&disks[offset + i].1, 494, y as i32 + 7, WHITE, 40);
        }
    }
    c.pixels
}

// Interpolate packed RGB pixels with an 8-bit fractional weight.
fn mix(a: u32, b: u32, weight: u32) -> u32 {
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
