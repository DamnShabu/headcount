use std::time::Instant;

use super::*;

/// A frame that looks like a game more than a test card does: every pixel
/// its own, from a small generator, so no two places are alike.
fn noise(w: u32, h: u32, seed: u32) -> Image {
    let mut x = seed.wrapping_mul(2_654_435_761).max(1);
    let rgb = (0..w * h * 3)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect();
    Image { width: w, height: h, rgb }
}

/// Soften `image` so neighbouring pixels are alike, as they are on screen.
fn smooth(image: &Image) -> Image {
    let mut out = image.clone();
    let w = image.width as i64;
    for y in 0..i64::from(image.height) {
        for x in 0..w {
            for c in 0..3 {
                let mut sum = 0u32;
                let mut n = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if let Some(p) = image.pixel(x + dx, y + dy) {
                        sum += u32::from(p[c]);
                        n += 1;
                    }
                }
                out.rgb[((y * w + x) * 3) as usize + c] = (sum / n) as u8;
            }
        }
    }
    out
}

fn cut(image: &Image, x: u32, y: u32, w: u32, h: u32) -> Image {
    image.crop(whole(image), Area { x: x as i32, y: y as i32, w, h }).unwrap()
}

fn whole(image: &Image) -> Area {
    Area { x: 0, y: 0, w: image.width, h: image.height }
}

#[test]
fn an_image_is_found_anywhere_in_the_frame() {
    let frame = smooth(&noise(320, 200, 7));
    let coin = cut(&frame, 213, 131, 40, 24);
    assert_eq!(find(&frame, whole(&frame), &coin, whole(&frame), 0.9, None), Some((213, 131)));
    // Off the grid it is shrunk to, and near an edge.
    let edge = cut(&frame, 277, 3, 37, 19);
    assert_eq!(find(&frame, whole(&frame), &edge, whole(&frame), 0.9, None), Some((277, 3)));
}

#[test]
fn an_image_that_is_not_there_is_not_found() {
    let frame = smooth(&noise(320, 200, 7));
    let other = cut(&smooth(&noise(320, 200, 99)), 50, 50, 40, 24);
    assert_eq!(find(&frame, whole(&frame), &other, whole(&frame), 0.9, None), None);
}

#[test]
fn an_image_near_on_average_but_unlike_pixel_by_pixel_is_not_found() {
    // What a game's frame does: a place whose colours are close overall,
    // every other pixel well off -- 91% alike by summed difference.
    let frame = smooth(&noise(320, 200, 7));
    let mut speckled = cut(&frame, 213, 131, 40, 24);
    for (i, px) in speckled.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let (x, y) = (i % 40, i / 40);
        if (x + y) % 2 == 0 {
            px.iter_mut().for_each(|c| *c = if *c < 128 { *c + 45 } else { *c - 45 });
        }
    }
    assert_eq!(find(&frame, whole(&frame), &speckled, whole(&frame), 0.9, None), None);
    assert_eq!(near(&frame, whole(&frame), &speckled, (213, 131), 0.9), None);
    // Half its pixels are alike, though.
    let half = find(&frame, whole(&frame), &speckled, whole(&frame), 0.45, None);
    assert_eq!(half, Some((213, 131)));
}

#[test]
fn a_rectangle_keeps_the_search_inside_it() {
    let frame = smooth(&noise(320, 200, 7));
    let coin = cut(&frame, 213, 131, 40, 24);
    let left = Area { x: 0, y: 0, w: 160, h: 200 };
    assert_eq!(find(&frame, whole(&frame), &coin, left, 0.9, None), None);
    let right = Area { x: 160, y: 100, w: 160, h: 100 };
    assert_eq!(find(&frame, whole(&frame), &coin, right, 0.9, None), Some((213, 131)));
}

#[test]
fn a_frame_of_part_of_the_window_is_searched_in_window_coordinates() {
    let frame = smooth(&noise(320, 200, 7));
    let coin = cut(&frame, 213, 131, 40, 24);
    let shows = Area { x: 1000, y: 500, w: 320, h: 200 };
    let everywhere = Area { x: 0, y: 0, w: 1 << 16, h: 1 << 16 };
    assert_eq!(find(&frame, shows, &coin, everywhere, 0.9, None), Some((1213, 631)));
}

#[test]
fn a_tiny_image_is_found_without_shrinking() {
    let frame = smooth(&noise(120, 80, 3));
    let dot = cut(&frame, 61, 17, 6, 5);
    assert_eq!(shrink_by(&dot), 1, "too small to shrink");
    assert_eq!(find(&frame, whole(&frame), &dot, whole(&frame), 0.95, None), Some((61, 17)));
}

#[test]
fn where_it_was_last_is_tried_first() {
    let frame = smooth(&noise(320, 200, 7));
    let coin = cut(&frame, 213, 131, 40, 24);
    let last = Some((211, 133));
    assert_eq!(find(&frame, whole(&frame), &coin, whole(&frame), 0.9, last), Some((213, 131)));
}

#[test]
fn halving_averages_each_block_of_four() {
    let image =
        Image { width: 2, height: 2, rgb: vec![0, 0, 0, 100, 100, 100, 200, 0, 0, 0, 0, 0] };
    assert_eq!(halve(&image).rgb, [75, 25, 25]);
}

/// How long a whole-window look takes, which twenty a second has to fit:
/// `cargo test --release -p rbxmgr-core -- --ignored --nocapture timing`.
#[test]
#[ignore = "a measurement, in release"]
fn timing_a_whole_window_search() {
    let frame = smooth(&noise(1280, 720, 11));
    for (w, h) in [(64, 40), (120, 80), (24, 24), (12, 12)] {
        let coin = cut(&frame, 900, 500, w, h);
        let absent = cut(&smooth(&noise(1280, 720, 12)), 900, 500, w, h);
        for (what, image, last) in [
            ("found", &coin, None),
            ("absent", &absent, None),
            ("found, last", &coin, Some((900, 500))),
        ] {
            let start = Instant::now();
            let runs = 20;
            for _ in 0..runs {
                std::hint::black_box(find(&frame, whole(&frame), image, whole(&frame), 0.9, last));
            }
            println!("{w}x{h} {what}: {:?} a look", start.elapsed() / runs);
        }
    }
}

fn reference_best_places(
    frame: &Image,
    template: &Image,
    (x0, y0, x1, y1): (i64, i64, i64, i64),
    least: f64,
) -> Vec<(i64, i64)> {
    let x1 = x1.min(i64::from(frame.width) - i64::from(template.width));
    let y1 = y1.min(i64::from(frame.height) - i64::from(template.height));
    let budget = budget(template, least);
    let reach = i64::from(template.width.min(template.height) / 2).max(1);
    let close =
        |b: &(u64, i64, i64), x: i64, y: i64| (b.1 - x).abs() <= reach && (b.2 - y).abs() <= reach;
    let mut best: Vec<(u64, i64, i64)> = Vec::with_capacity(CANDIDATES + 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let limit = if best.len() < CANDIDATES { budget } else { best[CANDIDATES - 1].0 };
            if let Some(d) = difference(frame, template, x as usize, y as usize, limit) {
                if best.iter().any(|b| b.0 <= d && close(b, x, y)) {
                    continue;
                }
                best.retain(|b| !close(b, x, y));
                let at = best.partition_point(|b| b.0 <= d);
                best.insert(at, (d, x, y));
                best.truncate(CANDIDATES);
            }
        }
    }
    best.into_iter().map(|(_, x, y)| (x, y)).collect()
}

#[test]
fn best_places_matches_reference_places_and_tie_breaking() {
    let frame = smooth(&noise(160, 90, 17));
    for (tw, th) in [(6, 6), (5, 5), (16, 12), (1, 1)] {
        let present = cut(&frame, 73, 41, tw, th);
        let absent = cut(&smooth(&noise(60, 60, 29)), 10, 10, tw, th);
        for tpl in [&present, &absent] {
            for bounds in [(0, 0, 160, 90), (1, 1, 100, 60), (80, 40, 159, 89), (150, 80, 140, 70)]
            {
                for least in [0.5, 0.82, 0.95] {
                    assert_eq!(
                        best_places(&frame, tpl, bounds, least),
                        reference_best_places(&frame, tpl, bounds, least),
                        "mismatch for {tw}x{th} bounds={bounds:?} least={least}"
                    );
                }
            }
        }
    }
}
