//! Fixed-layout YUV420 transforms. Callers exclusively lend two unpublished
//! frames, exchanged on quarter turns. One reusable column table is
//! bounded by the validated width (1920 entries). No reader lease is retained.
use super::{adjustments::Image, CameraProfile};
use anyhow::{ensure, Result};
pub struct Transform {
    width: usize,
    height: usize,
    bytes: usize,
    columns: Vec<usize>,
}
impl Transform {
    pub fn new(profile: &CameraProfile) -> Result<Self> {
        let bytes = profile.frame_bytes()?;
        Ok(Self {
            width: profile.width as usize,
            height: profile.height as usize,
            bytes,
            columns: vec![0; profile.width as usize],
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
        let rect = placement(self.width, self.height);
        quarter(
            &spare[..pixels],
            &mut frame[..pixels],
            (self.width, self.height),
            rect,
            image,
            (16, curve),
            &mut self.columns,
        );
        for channel in 0..2 {
            let start = pixels + channel * pixels / 4;
            let end = start + pixels / 4;
            quarter(
                &spare[start..end],
                &mut frame[start..end],
                (self.width / 2, self.height / 2),
                rect.chroma(),
                image,
                (128, None),
                &mut self.columns,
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
        if let Some(table) = curve {
            super::brightness::correct(&mut frame[..pixels], table);
        }
        if image.rotation == 0 && !image.mirror {
            return;
        }
        straight(&mut frame[..pixels], self.width, image);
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

fn column_offsets(columns: &mut [usize], size: (usize, usize), image: Image) {
    let count = columns.len();
    for (x, offset) in columns.iter_mut().enumerate() {
        let scaled = x * size.1 / count;
        let mirrored_y = if image.mirror {
            size.1 - 1 - scaled
        } else {
            scaled
        };
        let source_y = if image.rotation == 90 {
            size.1 - 1 - mirrored_y
        } else {
            mirrored_y
        };
        *offset = source_y * size.0;
    }
}

fn quarter(
    source: &[u8],
    output: &mut [u8],
    size: (usize, usize),
    rect: Rect,
    image: Image,
    (black, curve): (u8, Option<&[u8; 256]>),
    columns: &mut [usize],
) {
    output.fill(black);
    let offsets = &mut columns[..rect.width];
    column_offsets(offsets, size, image);
    match curve {
        Some(table) => sample_rows(source, output, size.0, rect, image.rotation, offsets, |y| {
            table[y as usize]
        }),
        None => sample_rows(source, output, size.0, rect, image.rotation, offsets, |v| v),
    }
}

fn sample_rows(
    source: &[u8],
    output: &mut [u8],
    width: usize,
    rect: Rect,
    rotation: u16,
    offsets: &[usize],
    map: impl Fn(u8) -> u8,
) {
    for y in 0..rect.height {
        let scaled = y * width / rect.height;
        let source_x = if rotation == 90 {
            scaled
        } else {
            width - 1 - scaled
        };
        let start = (rect.top + y) * width + rect.left;
        for (to, offset) in output[start..start + rect.width]
            .iter_mut()
            .zip(offsets.iter())
        {
            *to = map(source[source_x + offset]);
        }
    }
}

#[cfg(test)]
mod oracle_tests;
#[cfg(test)]
mod tests;
