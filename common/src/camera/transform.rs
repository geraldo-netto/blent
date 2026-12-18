//! Fixed-layout YUV420 transforms. Callers exclusively lend two unpublished
//! frames, exchanged on quarter turns. One bounded placement stores the luma
//! offsets and the offsets shared by both chroma planes. No reader lease is retained.
use super::{adjustments::Image, CameraProfile};
use anyhow::{ensure, Result};
pub struct Transform {
    width: usize,
    height: usize,
    bytes: usize,
    quarter: QuarterColumns,
}
impl Transform {
    pub fn new(profile: &CameraProfile) -> Result<Self> {
        let bytes = profile.frame_bytes()?;
        let width = profile.width as usize;
        let height = profile.height as usize;
        Ok(Self {
            width,
            height,
            bytes,
            quarter: QuarterColumns::new(width, height),
        })
    }
    /// On success frame contains the result. Spare may contain the original
    /// pixels and can be overwritten immediately after this call.
    /// The optional curve maps active luma only, after source selection.
    pub fn apply(
        &mut self,
        image: Image,
        curve: Option<&[u8; 256]>,
        frame: &mut Vec<u8>,
        spare: &mut Vec<u8>,
    ) -> Result<()> {
        ensure!(
            frame.len() == self.bytes && spare.len() == self.bytes,
            "Camera transform length mismatch"
        );
        ensure!(
            matches!(image.rotation, 0 | 90 | 180 | 270),
            "Invalid camera rotation"
        );
        let pixels = self.width * self.height;
        if image.rotation.is_multiple_of(180) {
            self.unrotated_axes(image, curve, frame, pixels);
            return Ok(());
        }
        std::mem::swap(frame, spare);
        let rect = self.quarter.rect;
        let (luma, chroma) = self.quarter.for_image((self.width, self.height), image);
        quarter(
            &spare[..pixels],
            &mut frame[..pixels],
            self.width,
            rect,
            image,
            (16, curve),
            luma,
        );
        for channel in 0..2 {
            let start = pixels + channel * pixels / 4;
            let end = start + pixels / 4;
            quarter(
                &spare[start..end],
                &mut frame[start..end],
                self.width / 2,
                rect.chroma(),
                image,
                (128, None),
                chroma,
            );
        }
        Ok(())
    }

    fn unrotated_axes(
        &self,
        image: Image,
        curve: Option<&[u8; 256]>,
        frame: &mut [u8],
        pixels: usize,
    ) {
        let luma = &mut frame[..pixels];
        if image.rotation == 0 && !image.mirror {
            if let Some(table) = curve {
                super::brightness::correct(luma, table);
            }
            return;
        }
        if let Some(table) = curve {
            corrected_straight(luma, self.width, image, table);
        } else {
            straight(luma, self.width, image);
        }
        for plane in frame[pixels..].chunks_exact_mut(pixels / 4) {
            straight(plane, self.width / 2, image);
        }
    }
}
#[derive(Clone, Copy)]
struct Rect {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}
impl Rect {
    fn chroma(self) -> Self {
        Self {
            left: self.left / 2,
            top: self.top / 2,
            width: self.width / 2,
            height: self.height / 2,
        }
    }
}
fn placement(width: usize, height: usize) -> Rect {
    let (w, h) = if width > height {
        ((height * height / width).max(2) & !1, height)
    } else {
        (width, (width * width / height).max(2) & !1)
    };
    Rect {
        left: ((width - w) / 2) & !1,
        top: ((height - h) / 2) & !1,
        width: w,
        height: h,
    }
}
// A half turn reverses each plane. Mirroring it cancels horizontal
// reversal, so exchange only the top and bottom rows in that case.
fn straight(plane: &mut [u8], width: usize, image: Image) {
    if image.rotation == 0 {
        for row in plane.chunks_exact_mut(width) {
            row.reverse();
        }
    } else if image.mirror {
        let half_rows = plane.len() / width / 2;
        let (top, remainder) = plane.split_at_mut(half_rows * width);
        let bottom = remainder.rchunks_exact_mut(width);
        for (first, last) in top.chunks_exact_mut(width).zip(bottom) {
            first.swap_with_slice(last);
        }
    } else {
        plane.reverse();
    }
}

fn corrected_straight(plane: &mut [u8], width: usize, image: Image, table: &[u8; 256]) {
    if image.rotation == 0 {
        for row in plane.chunks_exact_mut(width) {
            corrected_reverse(row, table);
        }
    } else if image.mirror {
        let half_rows = plane.len() / width / 2;
        let (top, bottom) = plane.split_at_mut(half_rows * width);
        for (first, last) in top
            .chunks_exact_mut(width)
            .zip(bottom.rchunks_exact_mut(width))
        {
            corrected_swap(first.iter_mut(), last.iter_mut(), table);
        }
    } else {
        corrected_reverse(plane, table);
    }
}

fn corrected_reverse(pixels: &mut [u8], table: &[u8; 256]) {
    let (left, right) = pixels.split_at_mut(pixels.len() / 2);
    corrected_swap(left.iter_mut(), right.iter_mut().rev(), table);
}

fn corrected_swap<'a>(
    first: impl Iterator<Item = &'a mut u8>,
    last: impl Iterator<Item = &'a mut u8>,
    table: &[u8; 256],
) {
    for (first, last) in first.zip(last) {
        let mirrored = table[*last as usize];
        *last = table[*first as usize];
        *first = mirrored;
    }
}

struct QuarterColumns {
    rect: Rect,
    offsets: Vec<u32>,
    reverse: Option<bool>,
}

impl QuarterColumns {
    fn new(width: usize, height: usize) -> Self {
        let rect = placement(width, height);
        Self {
            rect,
            offsets: vec![0; rect.width + rect.chroma().width],
            reverse: None,
        }
    }

    fn for_image(&mut self, size: (usize, usize), image: Image) -> (&[u32], &[u32]) {
        let reverse = image.mirror != (image.rotation == 90);
        let (luma, chroma) = self.offsets.split_at_mut(self.rect.width);
        if self.reverse != Some(reverse) {
            column_offsets(luma, size, reverse);
            column_offsets(chroma, (size.0 / 2, size.1 / 2), reverse);
            self.reverse = Some(reverse);
        }
        (luma, chroma)
    }
}

fn column_offsets(columns: &mut [u32], size: (usize, usize), reverse: bool) {
    #[cfg(test)]
    tests::COLUMN_TABLES.set(tests::COLUMN_TABLES.get() + 1);
    let count = columns.len();
    for (x, offset) in columns.iter_mut().enumerate() {
        let scaled = x * size.1 / count;
        let source_y = if reverse { size.1 - 1 - scaled } else { scaled };
        // Profile bounds cap either plane below 1920 × 1080 bytes.
        *offset = (source_y * size.0) as u32;
    }
}

fn quarter(
    source: &[u8],
    output: &mut [u8],
    width: usize,
    rect: Rect,
    image: Image,
    (black, curve): (u8, Option<&[u8; 256]>),
    offsets: &[u32],
) {
    fill_borders(output, width, rect, black);
    match curve {
        Some(table) => sample_rows(source, output, width, rect, image.rotation, offsets, |y| {
            table[y as usize]
        }),
        None => sample_rows(source, output, width, rect, image.rotation, offsets, |v| v),
    }
}

fn fill_borders(output: &mut [u8], width: usize, rect: Rect, black: u8) {
    let (top, rest) = output.split_at_mut(rect.top * width);
    let (rows, bottom) = rest.split_at_mut(rect.height * width);
    top.fill(black);
    bottom.fill(black);
    if rect.width == width {
        return;
    }
    let right = rect.left + rect.width;
    for row in rows.chunks_exact_mut(width) {
        row[..rect.left].fill(black);
        row[right..].fill(black);
    }
}

fn sample_rows(
    source: &[u8],
    output: &mut [u8],
    width: usize,
    rect: Rect,
    rotation: u16,
    offsets: &[u32],
    map: impl Fn(u8) -> u8,
) {
    const ROWS: usize = 32;
    const COLUMNS: usize = 32;
    // Work on a small source rectangle while its rows are still hot.
    let mut x_coordinates = [0; ROWS];
    for y0 in (0..rect.height).step_by(ROWS) {
        let height = ROWS.min(rect.height - y0);
        let x_coordinates = &mut x_coordinates[..height];
        for (dy, source_x) in x_coordinates.iter_mut().enumerate() {
            let scaled = (y0 + dy) * width / rect.height;
            *source_x = if rotation == 90 {
                scaled
            } else {
                width - 1 - scaled
            };
        }
        let start = (rect.top + y0) * width + rect.left;
        for (tile, offsets) in offsets.chunks(COLUMNS).enumerate() {
            let column = start + tile * COLUMNS;
            for (dy, &x) in x_coordinates.iter().enumerate() {
                let row = column + dy * width;
                for (to, offset) in output[row..row + offsets.len()].iter_mut().zip(offsets) {
                    *to = map(source[x + *offset as usize]);
                }
            }
        }
    }
}

#[cfg(test)]
mod oracle_tests;
#[cfg(test)]
mod tests;
