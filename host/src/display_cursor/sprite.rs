//! The X connection owns a click-through ARGB window and every server-side resource.
//! Each installed background retains its pixmap in X until replacement or window teardown.
use super::X;
use anyhow::{Context, Result};
use x11rb::{
    connection::Connection,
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
        let pix = c.generate_id()?;
        c.create_pixmap(32, pix, self.win, img.width, img.height)?
            .check()?;
        upload(c, pix, self.gc, &img)?;
        c.change_window_attributes(
            self.win,
            &ChangeWindowAttributesAux::new().background_pixmap(pix),
        )?
        .check()?;
        c.free_pixmap(pix)?.check()?;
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
fn valid(img: &xfixes::GetCursorImageReply) -> bool {
    (1..=512).contains(&img.width)
        && (1..=512).contains(&img.height)
        && img.cursor_image.len() == usize::from(img.width) * usize::from(img.height)
}
fn upload(c: &X, pix: u32, gc: u32, img: &xfixes::GetCursorImageReply) -> Result<()> {
    let little = c.setup().image_byte_order == ImageOrder::LSB_FIRST;
    let width = usize::from(img.width);
    for (index, rows) in img.cursor_image.chunks(width * 8).enumerate() {
        let bytes: Vec<_> = rows
            .iter()
            .flat_map(|pixel| {
                if little {
                    pixel.to_le_bytes()
                } else {
                    pixel.to_be_bytes()
                }
            })
            .collect();
        c.put_image(
            ImageFormat::Z_PIXMAP,
            pix,
            gc,
            img.width,
            (rows.len() / width) as u16,
            0,
            (index * 8) as i16,
            0,
            32,
            &bytes,
        )?
        .check()?;
    }
    Ok(())
}
