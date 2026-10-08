#[rustfmt::skip]
const ARMS: [&str; 128] = [
    "0101", "0202", "1010", "2020", "", "", "", "",
    "", "", "", "", "0110", "0210", "0120", "0220",
    "0011", "0012", "0021", "0022", "1100", "1200", "2100", "2200",
    "1001", "1002", "2001", "2002", "1110", "1210", "2110", "1120",
    "2120", "2210", "1220", "2220", "1011", "1012", "2011", "1021",
    "2021", "2012", "1022", "2022", "0111", "0112", "0211", "0212",
    "0121", "0122", "0221", "0222", "1101", "1102", "1201", "1202",
    "2101", "2102", "2201", "2202", "1111", "1112", "1211", "1212",
    "2111", "1121", "2121", "2112", "2211", "1122", "1221", "2212",
    "1222", "2122", "2221", "2222", "", "", "", "",
    "0303", "3030", "0310", "0130", "0330", "0013", "0031", "0033",
    "1300", "3100", "3300", "1003", "3001", "3003", "1310", "3130",
    "3330", "1013", "3031", "3033", "0313", "0131", "0333", "1303",
    "3101", "3303", "1313", "3131", "3333", "", "", "",
    "", "", "", "", "0001", "1000", "0100", "0010",
    "0002", "2000", "0200", "0020", "0201", "1020", "0102", "2010",
];

struct Mask {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

impl Mask {
    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        for y in y0.max(0)..y1.min(self.h) {
            for x in x0.max(0)..x1.min(self.w) {
                self.px[(y * self.w + x) as usize] = 255;
            }
        }
    }

    fn shade(&mut self, f: impl Fn(f32, f32) -> f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let v = f(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
                let p = &mut self.px[(y * self.w + x) as usize];
                *p = (*p).max((v * 255.0) as u8);
            }
        }
    }

    fn shape(&mut self, inside: impl Fn(f32, f32) -> bool) {
        let (w, h) = (self.w as f32, self.h as f32);
        self.shade(|x, y| {
            let hits = (0..16)
                .filter(|i| {
                    let dx = (i % 4) as f32 / 4.0 - 0.375;
                    let dy = (i / 4) as f32 / 4.0 - 0.375;
                    inside((x + dx) / w, (y + dy) / h)
                })
                .count();
            hits as f32 / 16.0
        });
    }
}

pub fn draw(c: char, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut m = Mask { w: w as i32, h: h as i32, px: vec![0; (w * h) as usize] };
    let light = ((w as f32 / 9.0).round() as i32).max(1);
    match c as u32 {
        cp @ 0x2500..=0x257f => lines(&mut m, cp, light),
        cp @ 0x2580..=0x259f => blocks(&mut m, cp),
        cp @ 0xe0b0..=0xe0be => powerline(&mut m, cp, light as f32)?,
        _ => return None,
    }
    Some(m.px)
}

fn lines(m: &mut Mask, cp: u32, t: i32) {
    let arms = ARMS[(cp - 0x2500) as usize].as_bytes();
    if !arms.is_empty() {
        let arms = [0, 1, 2, 3].map(|i| arms[i] - b'0');
        for a in 0..4 {
            arm(m, arms, a, t);
        }
        return;
    }
    let (w, h) = (m.w as f32, m.h as f32);
    let tf = t as f32;
    match cp {
        0x2504..=0x250b | 0x254c..=0x254f => {
            let n = match cp {
                0x2504..=0x2507 => 3,
                0x2508..=0x250b => 4,
                _ => 2,
            };
            let thick = if cp % 2 == 1 { t + 2 } else { t };
            let vertical = cp & 2 != 0;
            let (len, breadth) = if vertical { (m.h, m.w) } else { (m.w, m.h) };
            let b = (breadth - thick) / 2;
            for i in 0..n {
                let (p, q) = (len * i / n, (len * (i + 1) / n - (len / n / 3).max(1)).max(len * i / n + 1));
                if vertical { m.fill(b, p, b + thick, q) } else { m.fill(p, b, q, b + thick) }
            }
        }
        0x256d..=0x2570 => {
            let (sx, sy) = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)][(cp - 0x256d) as usize];
            let cx = ((m.w - t) / 2) as f32 + tf / 2.0;
            let cy = ((m.h - t) / 2) as f32 + tf / 2.0;
            let r = cx.min(cy).min(w - cx).min(h - cy);
            m.shade(|x, y| {
                let (dx, dy) = ((x - cx) * sx, (y - cy) * sy);
                let dist = if dx < r && dy < r {
                    ((dx - r).hypot(dy - r) - r).abs()
                } else if dy >= r {
                    dx.abs()
                } else {
                    dy.abs()
                };
                tf / 2.0 + 0.5 - dist
            });
        }
        _ => {
            let len = w.hypot(h);
            m.shade(|x, y| {
                let up = (x * h + y * w - w * h).abs() / len;
                let down = (x * h - y * w).abs() / len;
                let dist = match cp {
                    0x2571 => up,
                    0x2572 => down,
                    _ => up.min(down),
                };
                tf / 2.0 + 0.5 - dist
            });
        }
    }
}

fn arm(m: &mut Mask, arms: [u8; 4], a: usize, t: i32) {
    let weight = arms[a];
    if weight == 0 {
        return;
    }
    let vertical = a == 0 || a == 2;
    let (len, breadth) = if vertical { (m.h, m.w) } else { (m.w, m.h) };
    let (low, high) = if vertical { (arms[3], arms[1]) } else { (arms[0], arms[2]) };
    let opposite = arms[(a + 2) % 4];
    let thick = |w: u8| if w == 2 { t + 2 } else { t };
    let d = t + 1;

    let mut stroke = |b: i32, width: i32, at: i32, join: i32| {
        let c = (len - join) / 2;
        let (p, q) = if a == 1 || a == 2 { (c + at, len) } else { (0, c + join - at) };
        if vertical { m.fill(b, p, b + width, q) } else { m.fill(p, b, q, b + width) }
    };

    if weight == 3 {
        let c = (breadth - t) / 2;
        for (b, near, far) in [(c - d, low, high), (c + d, high, low)] {
            let at = match (near, far) {
                (3, _) => d,
                (0, 3) if opposite == 0 => -d,
                _ => 0,
            };
            stroke(b, t, at, t);
        }
    } else {
        let width = thick(weight);
        let b = (breadth - width) / 2;
        let at = match (low, high) {
            (3, 3) if opposite == 0 => d,
            (3, 0) | (0, 3) if opposite == 0 => -d,
            _ => 0,
        };
        stroke(b, width, at, thick(low).max(thick(high)).max(width.min(t)));
    }
}

fn blocks(m: &mut Mask, cp: u32) {
    let (w, h) = (m.w, m.h);
    let eighth = |n: i32, of: i32| (of * n + 4) / 8;
    match cp {
        0x2580 => m.fill(0, 0, w, h / 2),
        0x2581..=0x2588 => m.fill(0, h - eighth(cp as i32 - 0x2580, h), w, h),
        0x2589..=0x258f => m.fill(0, 0, eighth(0x2590 - cp as i32, w), h),
        0x2590 => m.fill(w / 2, 0, w, h),
        0x2591..=0x2593 => m.px.fill([64, 128, 191][(cp - 0x2591) as usize]),
        0x2594 => m.fill(0, 0, w, eighth(1, h)),
        0x2595 => m.fill(w - eighth(1, w), 0, w, h),
        _ => {
            let quads = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][(cp - 0x2596) as usize];
            for (bit, x0, y0, x1, y1) in
                [(1, 0, 0, w / 2, h / 2), (2, w / 2, 0, w, h / 2), (4, 0, h / 2, w / 2, h), (8, w / 2, h / 2, w, h)]
            {
                if quads & bit != 0 {
                    m.fill(x0, y0, x1, y1);
                }
            }
        }
    }
}

fn powerline(m: &mut Mask, cp: u32, t: f32) -> Option<()> {
    let (w, h) = (m.w as f32, m.h as f32);
    let left = matches!(cp, 0xe0b2 | 0xe0b3 | 0xe0b6 | 0xe0b7);
    let flip = move |x: f32| if left { 1.0 - x } else { x };
    match cp {
        0xe0b0 | 0xe0b2 => m.shape(|x, y| flip(x) <= 1.0 - (2.0 * y - 1.0).abs()),
        0xe0b1 | 0xe0b3 => {
            let slope = w.hypot(h / 2.0) / (h / 2.0);
            m.shade(|x, y| {
                let edge = w * (1.0 - (2.0 * y / h - 1.0).abs()) - t / 2.0;
                let x = flip(x / w) * w;
                t / 2.0 + 0.5 - (x - edge).abs() / slope
            });
        }
        0xe0b4 | 0xe0b6 => m.shape(|x, y| flip(x).powi(2) + (2.0 * y - 1.0).powi(2) <= 1.0),
        0xe0b8 => m.shape(|x, y| x <= y),
        0xe0ba => m.shape(|x, y| 1.0 - x <= y),
        0xe0bc => m.shape(|x, y| x <= 1.0 - y),
        0xe0be => m.shape(|x, y| 1.0 - x <= 1.0 - y),
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_reach_the_edges() {
        for (w, h) in [(8, 16), (10, 21), (19, 40)] {
            for (i, arms) in ARMS.iter().enumerate().filter(|(_, a)| !a.is_empty()) {
                let px = draw(char::from_u32(0x2500 + i as u32).unwrap(), w, h).unwrap();
                let at = |x: u32, y: u32| px[(y * w + x) as usize] > 0;
                let edges = [
                    (0..w).any(|x| at(x, 0)),
                    (0..h).any(|y| at(w - 1, y)),
                    (0..w).any(|x| at(x, h - 1)),
                    (0..h).any(|y| at(0, y)),
                ];
                let want: Vec<bool> = arms.bytes().map(|b| b != b'0').collect();
                assert_eq!(edges.to_vec(), want, "U+{:04X} at {w}x{h}", 0x2500 + i);
            }
        }
    }

    #[test]
    fn blocks_fill_the_cell() {
        assert!(draw('█', 9, 20).unwrap().iter().all(|&p| p == 255));
        assert_eq!(draw('▌', 10, 20).unwrap().iter().filter(|&&p| p == 255).count(), 100);
        assert!(draw('a', 9, 20).is_none());
    }
}
