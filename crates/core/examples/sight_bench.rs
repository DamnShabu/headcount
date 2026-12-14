//! Time `sight::find`, the cost every `when` image check pays per look.
//!
//! `cargo run --release -p rbxmgr-core --example sight_bench`
//!
//! A 1280x720 frame of deterministic texture (noise blurred a little, so the
//! halvings keep detail the way a game frame does) and a 48x48 image cut from
//! it. Median of 41 runs per case, in microseconds.

use std::time::Instant;

use rbxmgr_core::macros::sight::{Area, HalvingCache, Halvings, Image, find, find_halved};

fn frame(w: u32, h: u32) -> Image {
    let mut s = 0x2545_f491_4f6c_dd1du64;
    let mut noise = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 56) as u8
    };
    let raw: Vec<u8> = (0..w * h * 3).map(|_| noise()).collect();
    // A 3-tap blur across, so neighbouring pixels correlate like real frames.
    let row = w as usize * 3;
    let mut rgb = raw.clone();
    for y in 0..h as usize {
        for x in 1..w as usize - 1 {
            for c in 0..3 {
                let i = y * row + x * 3 + c;
                rgb[i] = ((u16::from(raw[i - 3]) + 2 * u16::from(raw[i]) + u16::from(raw[i + 3]))
                    / 4) as u8;
            }
        }
    }
    Image { width: w, height: h, rgb }
}

fn cut(f: &Image, x: u32, y: u32, w: u32, h: u32) -> Image {
    let row = f.width as usize * 3;
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for r in y..y + h {
        let at = r as usize * row + x as usize * 3;
        rgb.extend_from_slice(&f.rgb[at..at + w as usize * 3]);
    }
    Image { width: w, height: h, rgb }
}

fn median_us(mut run: impl FnMut()) -> f64 {
    let mut t: Vec<f64> = (0..41)
        .map(|_| {
            let s = Instant::now();
            run();
            s.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    t.sort_by(f64::total_cmp);
    t[t.len() / 2]
}

fn main() {
    let f = frame(1280, 720);
    let shows = Area { x: 0, y: 0, w: 1280, h: 720 };
    let present = cut(&f, 901, 433, 48, 48);
    let other = frame(1280, 720);
    let absent = cut(&other, 7, 9, 48, 48);
    assert_eq!(find(&f, shows, &present, shows, 0.9, None), Some((901, 433)), "must find it");
    let found = median_us(|| {
        std::hint::black_box(find(&f, shows, &present, shows, 0.9, None));
    });
    let missing = median_us(|| {
        std::hint::black_box(find(&f, shows, &absent, shows, 0.9, None));
    });
    let still = median_us(|| {
        std::hint::black_box(find(&f, shows, &present, shows, 0.9, Some((901, 433))));
    });
    // Three image `when`s, as one look checks them: one frame, three searches.
    let three = [present.clone(), absent.clone(), cut(&f, 100, 600, 48, 48)];
    let looks3 = median_us(|| {
        let mut h = Halvings::new(&f);
        for t in &three {
            std::hint::black_box(find_halved(&mut h, shows, t, shows, 0.9, None));
        }
    });
    let mut cache = HalvingCache::default();
    let looks3_cached = median_us(|| {
        let mut h = Halvings::with_cache(&f, std::mem::take(&mut cache));
        for t in &three {
            std::hint::black_box(find_halved(&mut h, shows, t, shows, 0.9, None));
        }
        cache = h.into_cache();
    });
    println!(
        "found(no last) {found:.0} us | absent {missing:.0} us | found(at last) {still:.1} us | 3 whens {looks3:.0} us | 3 whens(reused) {looks3_cached:.0} us"
    );
}
