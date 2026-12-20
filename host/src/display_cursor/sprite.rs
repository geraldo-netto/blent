//! The X connection owns a click-through ARGB window and every server-side resource.
//! Each installed background retains its pixmap in X until replacement or window teardown.
use super::X;
use anyhow::{Context, Result};
use x11rb::{
    connection::Connection,
    cookie::VoidCookie,
    errors::ConnectionError,
    protocol::{
        render::{ConnectionExt as _, Directformat},
        shape, xfixes,
        xproto::*,
    },
    wrapper::ConnectionExt as _,
};

pub(super) struct Sprite {
    pub(super) win: u32,
    gc: u32,
    hotspot: (u16, u16),
    position: Option<(i32, i32)>,
}

fn visual(c: &X, screen: usize) -> Result<u32> {
    let formats = c.render_query_pict_formats()?.reply()?;
    let format = formats
        .formats
        .iter()
        .find(|f| {
            f.depth == 32
                && matches!(
                    f.direct,
                    Directformat {
                        red_shift: 16,
                        red_mask: 255,
                        green_shift: 8,
                        green_mask: 255,
                        blue_shift: 0,
                        blue_mask: 255,
                        alpha_shift: 24,
                        alpha_mask: 255,
                    }
                )
        })
        .context("ARGB32 unavailable")?;
    formats.screens[screen]
        .depths
        .iter()
        .flat_map(|d| &d.visuals)
        .find(|v| v.format == format.id)
        .map(|v| v.visual)
        .context("ARGB visual unavailable")
}

impl Sprite {
    pub(super) fn new(c: &X, screen: usize) -> Result<Self> {
        let root = c.setup().roots[screen].root;
        let visual = visual(c, screen)?;
        let map = c.generate_id()?;
        c.create_colormap(ColormapAlloc::NONE, map, root, visual)?
            .check()?;
        let win = c.generate_id()?;
        let attr = CreateWindowAux::new()
            .border_pixel(0)
            .background_pixel(0)
            .colormap(map)
            .override_redirect(1);
        c.create_window(
            32,
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &attr,
        )?
        .check()?;
        shape::rectangles(
            c,
            shape::SO::SET,
            shape::SK::INPUT,
            ClipOrdering::UNSORTED,
            win,
            0,
            0,
            &[],
        )?
        .check()?;
        let marker = c
            .intern_atom(false, b"_BLENT_DISPLAY_CURSOR")?
            .reply()?
            .atom;
        c.change_property32(PropMode::REPLACE, win, marker, AtomEnum::CARDINAL, &[1])?
            .check()?;
        let gc = c.generate_id()?;
        c.create_gc(gc, win, &CreateGCAux::new())?.check()?;
        Ok(Self {
            win,
            gc,
            hotspot: (0, 0),
            position: None,
        })
    }

    pub(super) fn refresh(&mut self, c: &X) -> Result<bool> {
        let img = xfixes::get_cursor_image(c)?.reply()?;
        if !valid(&img) {
            return Ok(false);
        }
        let pix = prepare_pixmap(c, self.win, &img, |pix| {
            upload(c, pix, self.gc, &img)?;
            bind_background(c, self.win, pix)
        })?;
        release_pixmap(c, pix)?;
        c.configure_window(
            self.win,
            &ConfigureWindowAux::new()
                .width(u32::from(img.width))
                .height(u32::from(img.height)),
        )?
        .check()?;
        c.clear_area(false, self.win, 0, 0, 0, 0)?.check()?;
        self.hotspot = (img.xhot, img.yhot);
        Ok(true)
    }
    pub(super) fn place(&mut self, c: &X, x: i16, y: i16) -> Result<()> {
        let pos = (
            i32::from(x) - i32::from(self.hotspot.0),
            i32::from(y) - i32::from(self.hotspot.1),
        );
        if self.position != Some(pos) {
            c.configure_window(
                self.win,
                &ConfigureWindowAux::new()
                    .x(pos.0)
                    .y(pos.1)
                    .stack_mode(StackMode::ABOVE),
            )?
            .check()?;
            self.position = Some(pos);
        }
        Ok(())
    }
    pub(super) fn show(&self, c: &X, root: u32) -> Result<()> {
        c.map_window(self.win)?.check()?;
        c.xfixes_hide_cursor(root)?.check()?;
        Ok(())
    }
    pub(super) fn hide(&self, c: &X, root: u32) -> Result<()> {
        c.xfixes_show_cursor(root)?.check()?;
        c.unmap_window(self.win)?.check()?;
        Ok(())
    }
}
use xfixes::ConnectionExt as _;

fn prepare_pixmap(
    c: &X,
    window: u32,
    image: &xfixes::GetCursorImageReply,
    prepare: impl FnOnce(u32) -> Result<()>,
) -> Result<u32> {
    let pixmap = c.generate_id()?;
    c.create_pixmap(32, pixmap, window, image.width, image.height)?
        .check()?;
    if let Err(error) = prepare(pixmap) {
        return match release_pixmap(c, pixmap) {
            Ok(()) => Err(error),
            Err(cleanup) => Err(error.context(format!("Cursor pixmap cleanup failed: {cleanup}"))),
        };
    }
    Ok(pixmap)
}

fn bind_background(c: &X, window: u32, pixmap: u32) -> Result<()> {
    c.change_window_attributes(
        window,
        &ChangeWindowAttributesAux::new().background_pixmap(pixmap),
    )?
    .check()?;
    Ok(())
}

fn release_pixmap(c: &X, pixmap: u32) -> Result<()> {
    c.free_pixmap(pixmap)?.check()?;
    Ok(())
}

fn valid(img: &xfixes::GetCursorImageReply) -> bool {
    (1..=512).contains(&img.width)
        && (1..=512).contains(&img.height)
        && img.cursor_image.len() == usize::from(img.width) * usize::from(img.height)
}
fn upload(c: &X, pix: u32, gc: u32, img: &xfixes::GetCursorImageReply) -> Result<()> {
    let little = c.setup().image_byte_order == ImageOrder::LSB_FIRST;
    submit_upload(img, little, |y, height, bytes| {
        c.put_image(
            ImageFormat::Z_PIXMAP,
            pix,
            gc,
            img.width,
            height,
            0,
            y,
            0,
            32,
            bytes,
        )
    })
}

fn submit_upload<'a>(
    img: &xfixes::GetCursorImageReply,
    little: bool,
    mut send: impl FnMut(i16, u16, &[u8]) -> Result<VoidCookie<'a, X>, ConnectionError>,
) -> Result<()> {
    const ROWS_PER_UPLOAD: usize = 8;
    let width = usize::from(img.width);
    let pixels_per_upload = width * ROWS_PER_UPLOAD;
    let capacity = pixels_per_upload.min(img.cursor_image.len()) * size_of::<u32>();
    let mut bytes = Vec::with_capacity(capacity);
    let chunks = img.cursor_image.chunks(pixels_per_upload);
    // The image validator limits this batch to 64 cookies. Each submission
    // borrows the scratch only until x11rb returns its sequence cookie.
    let mut pending = Vec::with_capacity(chunks.len());
    let queued = chunks.enumerate().try_for_each(|(index, rows)| {
        encode_pixels(&mut bytes, rows, little);
        let y = (index * ROWS_PER_UPLOAD) as i16;
        pending.push(send(y, (rows.len() / width) as u16, &bytes)?);
        Ok::<(), ConnectionError>(())
    });
    check_uploads(pending)?;
    queued?;
    Ok(())
}

fn check_uploads(pending: Vec<VoidCookie<'_, X>>) -> Result<()> {
    let mut first_error = None;
    // Checking the first cookie synchronizes the submitted batch. Consume
    // every original receipt even when one request failed.
    for request in pending {
        if let Err(error) = request.check() {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), |error| Err(error.into()))
}

fn encode_pixels(bytes: &mut Vec<u8>, pixels: &[u32], little: bool) {
    bytes.clear();
    if little {
        bytes.extend(pixels.iter().copied().flat_map(u32::to_le_bytes));
    } else {
        bytes.extend(pixels.iter().copied().flat_map(u32::to_be_bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2580_scratch_reuses_capacity_and_emits_both_image_byte_orders() {
        let mut bytes = Vec::with_capacity(16);
        let pixels = [0xA1B2_C3D4, 0x1122_3344];
        encode_pixels(&mut bytes, &pixels, true);
        assert_eq!(bytes, [0xD4, 0xC3, 0xB2, 0xA1, 0x44, 0x33, 0x22, 0x11]);
        encode_pixels(&mut bytes, &pixels[..1], false);
        assert_eq!(bytes, [0xA1, 0xB2, 0xC3, 0xD4]);
        assert_eq!(bytes.capacity(), 16);
    }

    #[test]
    fn t2580_native_upload_preserves_full_and_partial_chunks() {
        if !isolated_xvfb("BLENT_CURSOR_UPLOAD_FIXTURE") {
            return;
        }
        let (c, screen) = X::connect(None).unwrap();
        let sprite = Sprite::new(&c, screen).unwrap();
        for height in [511, 512] {
            check_native_upload(&c, &sprite, height);
        }
    }

    #[test]
    fn t2581_failed_middle_chunk_settles_batch_and_preserves_previous_sprite() {
        if !isolated_xvfb("BLENT_CURSOR_FAILED_BATCH_FIXTURE") {
            return;
        }
        let (c, screen) = X::connect(None).unwrap();
        let sprite = Sprite::new(&c, screen).unwrap();
        let mut previous = image_fixture(8, 32);
        previous.cursor_image.fill(0xFF11_2233);
        show_fixture_background(&c, &sprite, &previous);
        check_native_pixels(&c, sprite.win, &previous);
        check_failed_upload(&c, &sprite, &image_fixture(8, 32));
        check_failed_binding(&c, &sprite, &image_fixture(8, 32));
        c.clear_area(false, sprite.win, 0, 0, 0, 0)
            .unwrap()
            .check()
            .unwrap();
        check_native_pixels(&c, sprite.win, &previous);
    }

    #[test]
    fn t2581_refresh_releases_its_rejected_candidate_pixmap() {
        use x11rb::{errors::ReplyError, protocol::ErrorKind};
        if !isolated_xvfb("BLENT_CURSOR_REFRESH_FAILURE_FIXTURE") {
            return;
        }
        let (c, screen) = X::connect(None).unwrap();
        c.xfixes_query_version(5, 0).unwrap().reply().unwrap();
        let mut sprite = Sprite::new(&c, screen).unwrap();
        let mut previous = image_fixture(8, 32);
        previous.cursor_image.fill(0xFF11_2233);
        show_fixture_background(&c, &sprite, &previous);
        // Xvfb grants consecutive XIDs. The sole allocation in refresh is the
        // candidate pixmap; a second reservation confirms its exact identity.
        let invalid_gc = c.generate_id().unwrap();
        sprite.gc = invalid_gc;
        let error = sprite.refresh(&c).unwrap_err();
        assert!(
            matches!(error.downcast_ref::<ReplyError>(), Some(ReplyError::X11Error(error))
            if error.error_kind == ErrorKind::GContext)
        );
        assert_eq!(c.generate_id().unwrap(), invalid_gc + 2);
        check_released_pixmap(&c, invalid_gc + 1);
        check_native_pixels(&c, sprite.win, &previous);
    }

    fn isolated_xvfb(marker: &str) -> bool {
        if std::env::var_os(marker).is_some() {
            return true;
        }
        let status = std::process::Command::new("xvfb-run")
            .arg("-a")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(marker, "1")
            .status()
            .unwrap();
        assert!(status.success());
        false
    }

    fn show_fixture_background(c: &X, sprite: &Sprite, image: &xfixes::GetCursorImageReply) {
        let pixmap = c.generate_id().unwrap();
        c.create_pixmap(32, pixmap, sprite.win, image.width, image.height)
            .unwrap()
            .check()
            .unwrap();
        upload(c, pixmap, sprite.gc, image).unwrap();
        c.configure_window(
            sprite.win,
            &ConfigureWindowAux::new()
                .width(u32::from(image.width))
                .height(u32::from(image.height)),
        )
        .unwrap()
        .check()
        .unwrap();
        c.change_window_attributes(
            sprite.win,
            &ChangeWindowAttributesAux::new().background_pixmap(pixmap),
        )
        .unwrap()
        .check()
        .unwrap();
        c.free_pixmap(pixmap).unwrap().check().unwrap();
        c.map_window(sprite.win).unwrap().check().unwrap();
    }

    fn check_failed_upload(c: &X, sprite: &Sprite, image: &xfixes::GetCursorImageReply) {
        use x11rb::{errors::ReplyError, protocol::ErrorKind};
        let invalid_gc = c.generate_id().unwrap();
        let invalid_drawable = c.generate_id().unwrap();
        let mut candidate = 0;
        let error = prepare_pixmap(c, sprite.win, image, |pixmap| {
            candidate = pixmap;
            let result = submit_upload(image, is_little_endian(c), |y, height, bytes| {
                let drawable = if y == 24 { invalid_drawable } else { pixmap };
                let gc = if y == 8 { invalid_gc } else { sprite.gc };
                c.put_image(
                    ImageFormat::Z_PIXMAP,
                    drawable,
                    gc,
                    image.width,
                    height,
                    0,
                    y,
                    0,
                    32,
                    bytes,
                )
            });
            check_rows(c, pixmap, image, 0, 8);
            check_rows(c, pixmap, image, 16, 8);
            assert!(c.poll_for_event().unwrap().is_none());
            result
        })
        .unwrap_err();
        assert!(
            matches!(error.downcast_ref::<ReplyError>(), Some(ReplyError::X11Error(error))
                if error.error_kind == ErrorKind::GContext)
        );
        check_released_pixmap(c, candidate);
    }

    fn check_failed_binding(c: &X, sprite: &Sprite, image: &xfixes::GetCursorImageReply) {
        use x11rb::{errors::ReplyError, protocol::ErrorKind};
        let missing = c.generate_id().unwrap();
        let mut candidate = 0;
        let error = prepare_pixmap(c, sprite.win, image, |pixmap| {
            candidate = pixmap;
            upload(c, pixmap, sprite.gc, image)?;
            bind_background(c, sprite.win, missing)
        })
        .unwrap_err();
        assert!(
            matches!(error.downcast_ref::<ReplyError>(), Some(ReplyError::X11Error(error))
            if error.error_kind == ErrorKind::Pixmap)
        );
        check_released_pixmap(c, candidate);
    }

    fn check_released_pixmap(c: &X, pixmap: u32) {
        use x11rb::{errors::ReplyError, protocol::ErrorKind};
        let error = c.get_geometry(pixmap).unwrap().reply().unwrap_err();
        assert!(
            matches!(error, ReplyError::X11Error(error) if error.error_kind == ErrorKind::Drawable)
        );
    }

    fn check_native_upload(c: &X, sprite: &Sprite, height: u16) {
        let image = image_fixture(512, height);
        assert!(valid(&image));
        let pixmap = c.generate_id().unwrap();
        c.create_pixmap(32, pixmap, sprite.win, image.width, height)
            .unwrap()
            .check()
            .unwrap();
        let before = request_sequence(c);
        let (result, counts) =
            crate::allocation_probe::measure(|| upload(c, pixmap, sprite.gc, &image));
        result.unwrap();
        let requests = request_sequence(c) - before - 1;
        println!(
            "512x{height}: {} allocations, {} reallocations, {} requested bytes, {requests} X requests",
            counts.allocations, counts.reallocations, counts.requested_bytes
        );
        let invalid_gc = c.generate_id().unwrap();
        assert!(upload(c, pixmap, invalid_gc, &image).is_err());
        check_native_pixels(c, pixmap, &image);
        c.free_pixmap(pixmap).unwrap().check().unwrap();
        assert_eq!(
            requests,
            u64::from(height.div_ceil(8)) + 1,
            "T2581 upload checks"
        );
    }

    fn image_fixture(width: u16, height: u16) -> xfixes::GetCursorImageReply {
        xfixes::GetCursorImageReply {
            sequence: 0,
            length: 0,
            x: 0,
            y: 0,
            width,
            height,
            xhot: 0,
            yhot: 0,
            cursor_serial: 0,
            cursor_image: (0..u32::from(width) * u32::from(height))
                .map(|index| index.wrapping_mul(0x0102_0304) ^ 0xA1B2_C3D4)
                .collect(),
        }
    }

    fn request_sequence(c: &X) -> u64 {
        let cookie = c.get_input_focus().unwrap();
        let sequence = cookie.sequence_number();
        cookie.reply().unwrap();
        sequence
    }

    fn check_native_pixels(c: &X, pixmap: u32, image: &xfixes::GetCursorImageReply) {
        check_rows(c, pixmap, image, 0, image.height);
    }

    fn is_little_endian(c: &X) -> bool {
        c.setup().image_byte_order == ImageOrder::LSB_FIRST
    }

    fn check_rows(c: &X, pixmap: u32, image: &xfixes::GetCursorImageReply, y: i16, height: u16) {
        let reply = c
            .get_image(
                ImageFormat::Z_PIXMAP,
                pixmap,
                0,
                y,
                image.width,
                height,
                u32::MAX,
            )
            .unwrap()
            .reply()
            .unwrap();
        let width = usize::from(image.width);
        let first = (y as usize) * width;
        let pixels = &image.cursor_image[first..first + usize::from(height) * width];
        assert_eq!(reply.data.len(), pixels.len() * 4);
        let little = is_little_endian(c);
        for (&bytes, &pixel) in reply.data.as_chunks::<4>().0.iter().zip(pixels) {
            let expected = if little {
                pixel.to_le_bytes()
            } else {
                pixel.to_be_bytes()
            };
            assert_eq!(bytes, expected);
        }
    }
}
