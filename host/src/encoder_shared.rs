//! AVFrame adapter retaining a read-only shared slot until the last AVBufferRef.
use crate::raw_memory::Lease;
use anyhow::{ensure, Result};
use ffmpeg_next::{ffi, frame::Video};

pub(super) enum Input {
    Fifo {
        reader: super::FifoReader<std::fs::File>,
        input: super::input_frame::RawInput,
    },
    Shared(crate::raw_memory::Reader),
}

impl Input {
    pub fn open_with_nonce(
        path: &std::path::Path,
        socket: Option<crate::raw_socket::Socket>,
        dimensions: (u32, u32),
        slots: u32,
        nonce: u64,
    ) -> Result<Self> {
        if let Some(socket) = socket {
            return Ok(Self::Shared(crate::raw_memory::Reader::with_nonce(
                socket, dimensions, slots, nonce,
            )?));
        }
        // Nonblocking open lets cancellation work even without an active tablet.
        use std::os::unix::fs::OpenOptionsExt;
        let fifo = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)?;
        Ok(Self::Fifo {
            reader: super::FifoReader::new(fifo),
            input: Default::default(),
        })
    }

    pub fn read(&mut self, frame: &mut Video, stop: &super::StopSignal) -> Result<bool> {
        match self {
            Self::Fifo { reader, input } => input.read(frame, reader, stop),
            Self::Shared(reader) => {
                let Some(lease) = reader.next(stop)? else {
                    return Ok(false);
                };
                attach(frame, lease)?;
                Ok(true)
            }
        }
    }
}

unsafe extern "C" fn release_slot(opaque: *mut libc::c_void, _data: *mut u8) {
    // This is the only owner of the box after av_buffer_create succeeds.
    drop(Box::from_raw(opaque.cast::<Lease>()));
}

/// Reuse only the AVFrame header. Each AVBuffer has its own release callback.
pub(super) fn attach(frame: &mut Video, lease: Lease) -> Result<()> {
    let raw = unsafe { frame.as_mut_ptr() };
    ensure!(!raw.is_null(), "missing shared AVFrame");
    let layout = lease.message.layout;
    let pixels = lease.bytes().as_ptr().cast_mut();
    let owner = Box::into_raw(Box::new(lease));
    unsafe {
        let buffer = ffi::av_buffer_create(
            pixels,
            layout.frame_bytes(),
            Some(release_slot),
            owner.cast(),
            ffi::AV_BUFFER_FLAG_READONLY,
        );
        if buffer.is_null() {
            drop(Box::from_raw(owner));
            anyhow::bail!("allocate shared AVBufferRef");
        }
        // A previous read may still occupy this header. No fallible work
        // remains, and independent references keep their old buffers alive.
        ffi::av_frame_unref(raw);
        (*raw).buf[0] = buffer;
        (*raw).data[0] = pixels;
        (*raw).data[1] = pixels.add(layout.uv_offset as usize);
        (*raw).linesize[0] = layout.stride as i32;
        (*raw).linesize[1] = layout.stride as i32;
        super::input_frame::describe(frame, layout.width, layout.height);
        Ok(())
    }
}
