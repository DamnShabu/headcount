//! Finding a picked image in a copy of the frame: anywhere in an area, many
//! times a second, or near one place.
//!
//! Comparing the image at every place in a whole window is millions of
//! pixel comparisons a look, far too many at twenty looks a second. So the
//! frame and the image are halved alike a few times, the smallest image is
//! looked for everywhere in the smallest frame, and only the few places
//! most like it are looked at again, a size up each time, to full size. Where it was found last is tried before all
//! of that: an image that has not moved is found at once.
//!
//! How alike is the share of the image's pixels the frame shows within
//! [`TOLERANCE`], each channel. Not the summed difference that ranks places
//! on the way down: a game's dark, smooth frame is never far from any
//! picked image on average -- a red ball scores 94% against a red arrow on
//! a pumpkin -- while its pixels, one by one, are not alike at all.

use super::{Area, Image};

/// How far, either way, an image may have shifted from where it is looked
/// for and still be found there: a pixel or two of jitter in a game's own
/// layout, or a window resized by a hair.
pub const SLACK: i32 = 4;

/// How far a channel of the frame may be from the image's and the pixel
/// still count as alike: the image is cut from the same game's frame, so
/// it is its own pixels give or take a little light.
const TOLERANCE: u8 = 32;

/// The fewest pixels a shrunk image keeps across and down: any fewer and
/// one image looks like many others.
const SHRUNK_LEAST: u32 = 4;
/// How many of the places most like it are carried from each size to the
/// next one up.
const CANDIDATES: usize = 8;
/// How much less alike a place may be at a small size and still be carried
/// up: shrinking blurs both, by different amounts where the image does not
/// sit on the grid it is shrunk to.
const SHRUNK_ALLOWANCE: f64 = 0.08;

/// Reusable buffers for [`Halvings`], kept across frames so halving does not
/// reallocate three images every look.
#[derive(Default)]
pub struct HalvingCache {
    halved: Vec<Image>,
    sums: Vec<u16>,
}

/// A frame and its halvings, made as a search first needs them and kept for
/// the next: one look checks every image `when` against the same frame, and
/// halving it was the larger part of each search.
pub struct Halvings<'a> {
    frame: &'a Image,
    halved: Vec<Image>,
    ready: usize,
    sums: Vec<u16>,
}

impl<'a> Halvings<'a> {
    pub fn new(frame: &'a Image) -> Self {
        Halvings { frame, halved: Vec::new(), ready: 0, sums: Vec::new() }
    }

    pub fn with_cache(frame: &'a Image, cache: HalvingCache) -> Self {
        Halvings { frame, halved: cache.halved, ready: 0, sums: cache.sums }
    }

    pub fn into_cache(self) -> HalvingCache {
        HalvingCache { halved: self.halved, sums: self.sums }
    }

    /// Halvings made up to `levels` deep.
    fn make(&mut self, levels: usize) {
        while self.ready < levels {
            if self.ready == self.halved.len() {
                self.halved.push(Image { width: 0, height: 0, rgb: Vec::new() });
            }
            let (done, rest) = self.halved.split_at_mut(self.ready);
            let src = done.last().unwrap_or(self.frame);
            halve_into(src, &mut rest[0], &mut self.sums);
            self.ready += 1;
        }
    }

    /// The frame halved `l` times; [`Self::make`] has gone at least that deep.
    fn at(&self, l: usize) -> &Image {
        match l.checked_sub(1) {
            Some(i) => &self.halved[i],
            None => self.frame,
        }
    }
}

/// Where in `within` the frame shows `template` at least `least` (0 to 1)
/// alike -- display coordinates of its top-left corner -- trying `last`
/// first. `frame` shows `shows`.
pub fn find(
    frame: &Image,
    shows: Area,
    template: &Image,
    within: Area,
    least: f64,
    last: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    find_halved(&mut Halvings::new(frame), shows, template, within, least, last)
}

/// [`find`], halving the frame only as far as no search on it has before.
pub fn find_halved(
    halvings: &mut Halvings<'_>,
    shows: Area,
    template: &Image,
    within: Area,
    least: f64,
    last: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    let frame = halvings.frame;
    if let Some(at) = last.and_then(|at| near(frame, shows, template, at, least)) {
        return Some(at);
    }
    // The places its corner may be, in the frame's own pixels.
    let x0 = i64::from(within.x - shows.x).max(0);
    let y0 = i64::from(within.y - shows.y).max(0);
    let x1 = (i64::from(within.x - shows.x) + i64::from(within.w)).min(i64::from(frame.width))
        - i64::from(template.width);
    let y1 = (i64::from(within.y - shows.y) + i64::from(within.h)).min(i64::from(frame.height))
        - i64::from(template.height);
    if template.width == 0 || template.height == 0 || x1 < x0 || y1 < y0 {
        return None;
    }
    // Halved again and again: the smallest is searched everywhere, and each
    // size up only around the places most like it on the one before.
    let levels = shrink_by(template).trailing_zeros();
    halvings.make(levels as usize);
    let halvings = &*halvings;
    let mut templates: Vec<Image> = Vec::with_capacity(levels as usize);
    for l in 0..levels as usize {
        let mut t = Image { width: 0, height: 0, rgb: Vec::new() };
        halve_into(if l == 0 { template } else { &templates[l - 1] }, &mut t, &mut Vec::new());
        templates.push(t);
    }
    // Level l: the frame and image halved l times.
    let level = |l: u32| match l.checked_sub(1) {
        Some(i) => (halvings.at(l as usize), &templates[i as usize]),
        None => (frame, template),
    };
    let loose = (least - SHRUNK_ALLOWANCE).max(0.0);
    let bounds = |l: u32| (x0 >> l, y0 >> l, x1 >> l, y1 >> l);
    let (f, t) = level(levels);
    let mut places = best_places(f, t, bounds(levels), loose);
    for l in (0..levels).rev() {
        let (f, t) = level(l);
        let (bx0, by0, bx1, by1) = bounds(l);
        let mut next: Vec<(u64, i64, i64)> = places
            .iter()
            .filter_map(|&(x, y)| {
                // Each place stands for two by two here, and one beyond
                // either way for an image that sits across the halving.
                let window = ((2 * x - 1).max(bx0), (2 * y - 1).max(by0));
                let window = (window.0, window.1, (2 * x + 2).min(bx1), (2 * y + 2).min(by1));
                best_places(f, t, window, loose).first().and_then(|&(x, y)| {
                    Some((difference(f, t, x as usize, y as usize, u64::MAX)?, x, y))
                })
            })
            .collect();
        next.sort_unstable();
        next.dedup_by_key(|p| (p.1, p.2));
        places = next.into_iter().map(|(_, x, y)| (x, y)).collect();
    }
    // Ranked by summed difference, the places are only likely: each, and a
    // pixel either way, is held to the share of its pixels that are alike.
    let allowed = allowed(template, least);
    places
        .iter()
        .flat_map(|&(x, y)| {
            let xs = (x - 1).max(x0)..=(x + 1).min(x1);
            ((y - 1).max(y0)..=(y + 1).min(y1)).flat_map(move |y| xs.clone().map(move |x| (x, y)))
        })
        .filter_map(|(x, y)| {
            Some((mismatches(frame, template, x as usize, y as usize, allowed)?, x, y))
        })
        .min()
        .map(|(_, x, y)| (x as i32 + shows.x, y as i32 + shows.y))
}

/// Where `template` is within [`SLACK`] of (`x`, `y`), at least `least`
/// alike: the place nearest there that is. `frame` shows `shows`.
pub fn near(
    frame: &Image,
    shows: Area,
    template: &Image,
    (x, y): (i32, i32),
    least: f64,
) -> Option<(i32, i32)> {
    if template.width == 0 || template.height == 0 {
        return None;
    }
    let allowed = allowed(template, least);
    offsets().iter().copied().find_map(|(ox, oy)| {
        let (left, top) = (i64::from(x + ox - shows.x), i64::from(y + oy - shows.y));
        let fits = left >= 0
            && top >= 0
            && left + i64::from(template.width) <= i64::from(frame.width)
            && top + i64::from(template.height) <= i64::from(frame.height);
        if !fits {
            return None;
        }
        mismatches(frame, template, left as usize, top as usize, allowed)?;
        Some((x + ox, y + oy))
    })
}

/// The most difference, summed over every channel, that still scores
/// `least`: a place is given up on as soon as it is past it.
fn budget(template: &Image, least: f64) -> u64 {
    let pixels = u64::from(template.width) * u64::from(template.height);
    ((1.0 - least).max(0.0) * 255.0 * 3.0 * pixels as f64) as u64
}

/// The most of `template`'s pixels that may be unlike and still leave
/// `least` of them alike.
fn allowed(template: &Image, least: f64) -> u32 {
    let pixels = f64::from(template.width) * f64::from(template.height);
    ((1.0 - least).max(0.0) * pixels) as u32
}

/// The places, among (`x0`..=`x1`, `y0`..=`y1`), most like `template` and
/// at least `least` alike by summed difference: up to [`CANDIDATES`] of
/// them, most alike first, each a sighting of its own -- a place within
/// half the image of a better one is the same thing seen again, and would
/// crowd out the others.
fn best_places(
    frame: &Image,
    template: &Image,
    (x0, y0, x1, y1): (i64, i64, i64, i64),
    least: f64,
) -> Vec<(i64, i64)> {
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    let x1 = x1.min(i64::from(frame.width) - i64::from(template.width));
    let y1 = y1.min(i64::from(frame.height) - i64::from(template.height));
    let (fw, tw) = (frame.width as usize * 3, template.width as usize * 3);
    let th = template.height as usize;
    if x1 < x0
        || y1 < y0
        || th == 0
        || tw == 0
        || fw < tw
        || th * tw > template.rgb.len()
        || (y1 as usize + th - 1) * fw + x1 as usize * 3 + tw > frame.rgb.len()
    {
        return Vec::new();
    }
    let budget = budget(template, least);
    let reach = i64::from(template.width.min(template.height) / 2).max(1);
    let close =
        |b: &(u64, i64, i64), x: i64, y: i64| (b.1 - x).abs() <= reach && (b.2 - y).abs() <= reach;
    let f_rgb = frame.rgb.as_slice();
    let t_rgb = &template.rgb[..th * tw];
    let mut best: Vec<(u64, i64, i64)> = Vec::with_capacity(CANDIDATES + 1);
    let mut limit = budget;
    for y in y0..=y1 {
        let row_base = y as usize * fw;
        for x in x0..=x1 {
            let mut f_off = row_base + x as usize * 3;
            let mut diff = 0u64;
            let mut exceeded = false;
            for t_row in t_rgb.chunks_exact(tw) {
                diff += u64::from(row_diff(&f_rgb[f_off..f_off + tw], t_row));
                if diff > limit {
                    exceeded = true;
                    break;
                }
                f_off += fw;
            }
            if !exceeded {
                if best.iter().any(|b| b.0 <= diff && close(b, x, y)) {
                    continue;
                }
                best.retain(|b| !close(b, x, y));
                let at = best.partition_point(|b| b.0 <= diff);
                best.insert(at, (diff, x, y));
                best.truncate(CANDIDATES);
                limit = if best.len() < CANDIDATES { budget } else { best[CANDIDATES - 1].0 };
            }
        }
    }
    best.into_iter().map(|(_, x, y)| (x, y)).collect()
}

/// How much to shrink by for `template`: as much as keeps it
/// [`SHRUNK_LEAST`] pixels across and down, at most sixteen times.
fn shrink_by(template: &Image) -> u32 {
    [16, 8, 4, 2]
        .into_iter()
        .find(|s| template.width / s >= SHRUNK_LEAST && template.height / s >= SHRUNK_LEAST)
        .unwrap_or(1)
}

/// `image` half the size each way, each pixel the average of the four it
/// stands for; an odd last row or column is dropped.
fn halve_into(image: &Image, out: &mut Image, sums: &mut Vec<u16>) {
    let (w, h) = ((image.width / 2) as usize, (image.height / 2) as usize);
    let row = image.width as usize * 3;
    out.width = w as u32;
    out.height = h as u32;
    out.rgb.resize(w * h * 3, 0);
    // The two rows summed first, a straight pass the compiler does many
    // bytes at a time; then each pair of pixels across. Indexing all four
    // per channel, as this once did, was over half of a whole-frame find.
    sums.resize(w * 6, 0);
    for (y, out_row) in out.rgb.chunks_exact_mut(w * 3).enumerate() {
        let top = &image.rgb[2 * y * row..2 * y * row + w * 6];
        let bottom = &image.rgb[(2 * y + 1) * row..(2 * y + 1) * row + w * 6];
        for ((s, &t), &b) in sums.iter_mut().zip(top).zip(bottom) {
            *s = u16::from(t) + u16::from(b);
        }
        for (o, pair) in out_row.as_chunks_mut::<3>().0.iter_mut().zip(sums.as_chunks::<6>().0) {
            for c in 0..3 {
                o[c] = ((pair[c] + pair[3 + c]) / 4) as u8;
            }
        }
    }
}

#[cfg(test)]
fn halve(image: &Image) -> Image {
    let mut out = Image { width: 0, height: 0, rgb: Vec::new() };
    halve_into(image, &mut out, &mut Vec::new());
    out
}

/// Every offset within [`SLACK`], nearest first: the place looked at is
/// tried before any other, and is where an image that has not moved is.
fn offsets() -> &'static [(i32, i32)] {
    static OFFSETS: std::sync::LazyLock<Vec<(i32, i32)>> = std::sync::LazyLock::new(|| {
        let mut all: Vec<(i32, i32)> =
            (-SLACK..=SLACK).flat_map(|y| (-SLACK..=SLACK).map(move |x| (x, y))).collect();
        all.sort_by_key(|(x, y)| x * x + y * y);
        all
    });
    &OFFSETS
}

/// The summed difference of every channel of `template` against the frame
/// at (`left`, `top`); None once it passes `limit`.
fn difference(frame: &Image, template: &Image, left: usize, top: usize, limit: u64) -> Option<u64> {
    let (fw, tw) = (frame.width as usize * 3, template.width as usize * 3);
    let th = template.height as usize;
    // Bounds checked once for the whole place rather than twice a row: at
    // the smallest size a row is a few bytes, and the checks cost more than
    // the sum (the coarse pass is thousands of places).
    let start = top * fw + left * 3;
    let last = (top + th).checked_sub(1)? * fw + left * 3 + tw;
    if th == 0 || fw < tw || last > frame.rgb.len() || th * tw > template.rgb.len() {
        return None;
    }
    let mut diff = 0u64;
    for (a_row, b_row) in
        frame.rgb[start..last].chunks(fw).zip(template.rgb[..th * tw].chunks_exact(tw))
    {
        diff += u64::from(row_diff(&a_row[..tw], b_row));
        if diff > limit {
            return None;
        }
    }
    Some(diff)
}

#[inline]
fn row_diff(a: &[u8], b: &[u8]) -> u32 {
    let (ac, at) = a.as_chunks::<16>();
    let (bc, bt) = b.as_chunks::<16>();
    let mut sum = 0u32;
    for (x, y) in ac.iter().zip(bc) {
        for i in 0..16 {
            sum += u32::from(x[i].abs_diff(y[i]));
        }
    }
    for (&x, &y) in at.iter().zip(bt) {
        sum += u32::from(x.abs_diff(y));
    }
    sum
}

/// How many of `template`'s pixels the frame at (`left`, `top`) does not
/// show within [`TOLERANCE`], each channel; None once past `limit`.
fn mismatches(frame: &Image, template: &Image, left: usize, top: usize, limit: u32) -> Option<u32> {
    let (fw, tw) = (frame.width as usize * 3, template.width as usize * 3);
    let th = template.height as usize;
    let start = top * fw + left * 3;
    let last = (top + th).checked_sub(1)? * fw + left * 3 + tw;
    if th == 0 || tw == 0 || fw < tw || last > frame.rgb.len() || th * tw > template.rgb.len() {
        return None;
    }
    let mut unlike = 0u32;
    for (a_row, b_row) in
        frame.rgb[start..last].chunks(fw).zip(template.rgb[..th * tw].chunks_exact(tw))
    {
        let a_px = a_row[..tw].as_chunks::<3>().0;
        let b_px = b_row.as_chunks::<3>().0;
        for (p, q) in a_px.iter().zip(b_px) {
            let far = (p[0].abs_diff(q[0]) > TOLERANCE)
                | (p[1].abs_diff(q[1]) > TOLERANCE)
                | (p[2].abs_diff(q[2]) > TOLERANCE);
            unlike += u32::from(far);
        }
        if unlike > limit {
            return None;
        }
    }
    Some(unlike)
}

#[cfg(test)]
mod tests;
