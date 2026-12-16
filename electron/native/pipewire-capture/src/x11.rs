//! Direct X11 capture for desktops without a ScreenCast portal (e.g. Xfce).
//! Pixels, cursor sprites and mouse buttons all come from the selected X
//! server. This is never a fallback on Wayland or an XWayland DISPLAY: those
//! sessions keep the portal's source selection and permission boundary.

use std::collections::HashSet;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::{ConnectionExt as _, GetCursorImageReply};
use x11rb::protocol::xinput::{ConnectionExt as _, Device, EventMask, XIEventMask};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder, MapState, Screen};
use x11rb::protocol::Event as XEvent;
use x11rb::rust_connection::RustConnection;

use crate::capture::Capture;
use crate::events::{timestamp_ms, CursorAsset, Emitter, Event};
use crate::{bitmap, encoder, shim, Message, Request};

#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Source {
    Display {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    Window {
        window_id: u32,
    },
}

pub fn is_x11_session() -> bool {
    uses_x11(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("DISPLAY").ok().as_deref(),
    )
}

fn uses_x11(session: Option<&str>, wayland: Option<&str>, display: Option<&str>) -> bool {
    // An XWayland DISPLAY must never turn a Wayland portal failure into an
    // unrestricted X11 capture of a different/empty desktop.
    if session == Some("wayland") || wayland.is_some_and(|value| !value.is_empty()) {
        return false;
    }
    display.is_some_and(|value| !value.is_empty())
        && (session == Some("x11") || session.is_none_or(str::is_empty))
}

/// A server-created MIT-SHM segment, mapped read-only: `ShmGetImage` writes
/// each frame into it instead of streaming it over the X socket (~250 MB/s at
/// 1080p30, ~1 GB/s at 4K).
struct Shm {
    seg: u32,
    ptr: *const u8,
    len: usize,
}

impl Shm {
    /// `None` when the server cannot share memory with us (a remote DISPLAY,
    /// SHM < 1.2): frames then come through plain `GetImage`.
    fn open(connection: &RustConnection, len: usize) -> Option<Self> {
        let version = connection.shm_query_version().ok()?.reply().ok()?;
        if (version.major_version, version.minor_version) < (1, 2) {
            return None;
        }
        let seg = connection.generate_id().ok()?;
        let reply = connection
            .shm_create_segment(seg, u32::try_from(len).ok()?, false)
            .ok()?
            .reply()
            .ok()?;
        // SAFETY: maps, read-only, the `len` bytes of the segment the server
        // just created for us. The mapping outlives the fd, closed on drop.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                reply.shm_fd.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            let _ = connection.shm_detach(seg);
            return None;
        }
        Some(Self {
            seg,
            ptr: ptr.cast(),
            len,
        })
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly the mapping made in `open`.
        unsafe { libc::munmap(self.ptr as *mut _, self.len) };
    }
}

struct Desktop {
    connection: RustConnection,
    root: u32,
    root_size: (u16, u16),
    source: Source,
    width: u16,
    height: u16,
    shm: Option<Shm>,
    /// Size written to the file, when the app asked for a smaller frame than the source.
    /// Reading a 1920×1080 pixmap instead of the full 4K screen costs an eighth of the bytes
    /// over X11 — the read+copy counter measured 12.7 ms for the full frame, which is 76% of
    /// the 60 fps budget before any conversion (приёмка 09.12).
    output: Option<(u16, u16)>,
    /// A window source whose own contents XComposite keeps off screen, so
    /// overlapping windows never reach the frame. Without it, the root.
    composite: bool,
}

impl Desktop {
    fn open(
        source: Option<Source>,
        recording: bool,
        max_height: Option<u16>,
    ) -> Result<Self, String> {
        let (connection, screen_index) = x11rb::connect(None).map_err(|e| e.to_string())?;
        let screen = &connection.setup().roots[screen_index];
        let root = screen.root;
        let root_size = (screen.width_in_pixels, screen.height_in_pixels);
        let source = match source {
            Some(source) => source,
            None if !recording => Source::Display {
                x: 0,
                y: 0,
                width: root_size.0.into(),
                height: root_size.1.into(),
            },
            None => return Err("X11 recording requires a selected display or window".into()),
        };
        connection
            .xfixes_query_version(4, 0)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        // Mouse buttons only. No keyboard devices, keycodes or typed text.
        // Without XInput 2 the take still records, with no click events.
        let xinput2 = connection
            .xinput_xi_query_version(2, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some();
        if xinput2 {
            let mask = XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_BUTTON_RELEASE;
            let events = [EventMask {
                deviceid: Device::ALL_MASTER.into(),
                mask: vec![mask],
            }];
            if let Ok(cookie) = connection.xinput_xi_select_events(root, &events) {
                let _ = cookie.check();
            }
        }
        let mut composite = false;
        let (width, height) = match &source {
            Source::Display {
                x,
                y,
                width,
                height,
            } => {
                validate_display(*x, *y, *width, *height, root_size)?;
                (*width as u16, *height as u16)
            }
            Source::Window { window_id } => {
                let geometry = connection
                    .get_geometry(*window_id)
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?;
                // The off-screen pixmap holds the window's own visual: only a
                // BGRX one is read there. Any other is read from the root.
                let visual = connection
                    .get_window_attributes(*window_id)
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?
                    .visual;
                composite = is_bgrx(screen, visual)
                    && redirect(&connection, *window_id, geometry.depth);
                (geometry.width, geometry.height)
            }
        };
        // The existing encoder consumes packed BGRX. Refuse unusual visuals
        // explicitly rather than silently interpreting their pixels as BGRX.
        let format = connection
            .setup()
            .pixmap_formats
            .iter()
            .find(|f| f.depth == screen.root_depth);
        if connection.setup().image_byte_order != ImageOrder::LSB_FIRST
            || !format.is_some_and(|f| f.bits_per_pixel == 32 && f.scanline_pad == 32)
            || !is_bgrx(screen, screen.root_visual)
        {
            return Err("X11 capture requires a little-endian 32-bit TrueColor visual".into());
        }
        // H.264 4:2:0 needs even dimensions. Trim at most the last row/column,
        // never widen the capture into pixels outside the selected source.
        let (width, height) = (width & !1, height & !1);
        if width < 2 || height < 2 {
            return Err("The selected X11 source is too small to record".into());
        }
        let output = max_height
            .filter(|limit| *limit >= 120)
            .filter(|limit| *limit < height)
            .map(|limit| {
                let scaled_width = ((u32::from(width) * u32::from(limit)) / u32::from(height).max(1))
                    .max(2) as u16;
                (scaled_width & !1, limit & !1)
            });
        let shm = Shm::open(&connection, usize::from(width) * usize::from(height) * 4);
        Ok(Self {
            connection,
            root,
            root_size,
            source,
            width,
            height,
            shm,
            composite,
            output,
        })
    }

    /// Читает полный кадр Display прямо из SHM-среза в NV12 — без промежуточной RGB-копии.
    ///
    /// ЗАЧЕМ (16.12). RGB-кадр 4K — это 33 МБ: копируются в буфер кадра, читаются
    /// конвертером (ещё 12 МБ на выход) и только потом грузятся на GPU. Конвертация из
    /// SHM-среза убирает копию целиком: читающий поток отдаёт уже NV12 на 12 МБ, и на
    /// кадр уходит ~66 МБ движения памяти меньше — именно этого не хватало piped-режиму
    /// до 45 к/с (трафик был ~168 МБ на кадр).
    ///
    /// `None` — условия не выполнены, вызывающий идёт обычным путём через `frame()`:
    /// не Display-источник, нет SHM, идёт scaled-read, или регион был бы обрезан краем
    /// экрана (тогда буфер кадра обязан быть нулевым вне региона).
    fn read_nv12(&self, origin: (i32, i32)) -> Option<Result<(Vec<u8>, Vec<u8>, usize, usize), String>> {
        if !matches!(self.source, Source::Display { .. }) || self.output.is_some() {
            return None;
        }
        let shm = self.shm.as_ref()?;
        // Полный кадр: без клипа — иначе часть пикселей региона выходит за буфер.
        let rect = clip(origin, (self.width, self.height), self.root_size)?;
        if rect.0 != origin.0 as i16
            || rect.1 != origin.1 as i16
            || rect.2 != self.width
            || rect.3 != self.height
        {
            return None;
        }
        Some((|| -> Result<(Vec<u8>, Vec<u8>, usize, usize), String> {
            self.connection
                .shm_get_image(
                    self.root,
                    rect.0,
                    rect.1,
                    rect.2,
                    rect.3,
                    u32::MAX,
                    ImageFormat::Z_PIXMAP.into(),
                    shm.seg,
                    0,
                )
                .map_err(|e| e.to_string())?
                .reply()
                .map_err(|e| e.to_string())?;
            let (w, h) = (usize::from(self.width), usize::from(self.height));
            let stride = w * 4;
            let mut y: Vec<u8> = Vec::with_capacity(w * h);
            let mut uv: Vec<u8> = Vec::with_capacity(w * h / 2);
            // SAFETY: конвертер пишет каждый байт обеих плоскостей — ширина и высота
            // чётные (проверено в `open`), а выход 1:1 не оставляет непокрытых колонок.
            // Сегмент SHM длиной `stride * height` = размеру этого региона.
            unsafe {
                y.set_len(w * h);
                uv.set_len(w * h / 2);
            }
            let mut planes = [
                y.as_mut_ptr(),
                uv.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ];
            let linesizes = [w as i32, w as i32, 0, 0, 0, 0, 0, 0];
            // SAFETY: SHM-сегмент содержит `height` строк `width * 4` байт (см. `Shm::open`),
            // плоскостям выделено NV12 двух плоскостей этого 1:1-геометрии.
            unsafe {
                encoder::native_bgrx_to_nv12(
                    shm.ptr,
                    stride,
                    w,
                    h,
                    w,
                    h,
                    true,
                    planes.as_mut_ptr(),
                    linesizes.as_ptr(),
                );
            }
            Ok((y, uv, w, h))
        })())
    }

    /// Reads the source region already scaled down, by asking the X server to composite it into
    /// a smaller pixmap and reading that. The full 4K frame costs 12.7 ms of read+copy, most of
    /// it bytes on the wire; a 1920×1080 pixmap is an eighth of them (приёмка 09.12).
    fn read_scaled(
        &self,
        drawable: u32,
        (x, y, width, height): (i16, i16, u16, u16),
        (out_w, out_h): (u16, u16),
        pixels: &mut [u8],
    ) -> Result<(), String> {
        use x11rb::protocol::render::{ConnectionExt as _, PictOp, PictType, Transform};
        let conn = &self.connection;
        let depth = conn.setup().roots[0].root_depth;
        let formats = conn
            .render_query_pict_formats()
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let format = formats
            .formats
            .iter()
            .find(|f| f.depth == depth && f.type_ == PictType::DIRECT)
            .map(|f| f.id)
            .ok_or_else(|| format!("no direct PictFormat at depth {depth}"))?;

        let pixmap = conn.generate_id().map_err(|e| e.to_string())?;
        conn.create_pixmap(depth, pixmap, self.root, out_w, out_h)
            .map_err(|e| e.to_string())?;
        let src_picture = conn.generate_id().map_err(|e| e.to_string())?;
        conn.render_create_picture(src_picture, drawable, format, &Default::default())
            .map_err(|e| e.to_string())?;
        let dst_picture = conn.generate_id().map_err(|e| e.to_string())?;
        conn.render_create_picture(dst_picture, pixmap, format, &Default::default())
            .map_err(|e| e.to_string())?;

        // 16.16 fixed point: the source region is `width` px wide, the output `out_w`.
        let scale = |src: u16, dst: u16| -> i32 {
            (((u32::from(src)) << 16) / u32::from(dst).max(1)) as i32
        };
        conn.render_set_picture_transform(
            src_picture,
            Transform {
                matrix11: scale(width, out_w),
                matrix12: 0,
                matrix13: 0,
                matrix21: 0,
                matrix22: scale(height, out_h),
                matrix23: 0,
                matrix31: 0,
                matrix32: 0,
                matrix33: 1 << 16,
            },
        )
        .map_err(|e| e.to_string())?;
        conn.render_set_picture_filter(src_picture, b"bilinear", &[])
            .map_err(|e| e.to_string())?;
        conn.render_composite(
            PictOp::SRC,
            src_picture,
            x11rb::NONE,
            dst_picture,
            x.max(0),
            y.max(0),
            0,
            0,
            0,
            0,
            out_w,
            out_h,
        )
        .map_err(|e| e.to_string())?;
        conn.flush().map_err(|e| e.to_string())?;

        // `shm_get_image` on a PIXMAP crashes the helper (SIGSEGV inside the request's reply
        // handling, isolated by skipping the composite entirely). A plain `GetImage` carries
        // the bytes in its reply instead: 8 MB for a 1080p frame against 33 MB for the full
        // 4K one — most of the win, without the crash.
        let image_reply = conn
            .get_image(
                x11rb::protocol::xproto::ImageFormat::Z_PIXMAP,
                pixmap,
                0,
                0,
                out_w,
                out_h,
                u32::MAX,
            )
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let row = usize::from(out_w) * 4;
        let stride = row;
        let len = row * usize::from(out_h);
        if image_reply.data.len() < len {
            return Err(format!(
                "X11 returned {} bytes for a {}x{} scaled image",
                image_reply.data.len(),
                out_w,
                out_h
            ));
        }
        if pixels.len() < len {
            return Err("scaled frame does not fit the staging buffer".to_owned());
        }
        for row_index in 0..usize::from(out_h) {
            let from = row_index * row;
            let to = row_index * stride;
            pixels[to..to + row].copy_from_slice(&image_reply.data[from..from + row]);
        }
        let _ = conn.free_pixmap(pixmap);
        Ok(())
    }

    fn kind(&self) -> String {
        match self.source {
            Source::Display { .. } => "monitor",
            Source::Window { .. } => "window",
        }
        .into()
    }

    fn origin(&self) -> Result<(i32, i32), String> {
        match self.source {
            Source::Display { x, y, .. } => Ok((x, y)),
            Source::Window { window_id } => {
                let attributes = self
                    .connection
                    .get_window_attributes(window_id)
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?;
                if attributes.map_state != MapState::VIEWABLE {
                    return Err("The selected X11 window is no longer viewable".into());
                }
                let geometry = self
                    .connection
                    .get_geometry(window_id)
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?;
                if geometry.width & !1 != self.width || geometry.height & !1 != self.height {
                    return Err(
                        "The selected X11 window changed size; start a new recording".into(),
                    );
                }
                let position = self
                    .connection
                    .translate_coordinates(window_id, self.root, 0, 0)
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?;
                Ok((position.dst_x.into(), position.dst_y.into()))
            }
        }
    }

    /// A composited window's own pixmap, whole even when covered or off
    /// screen. Otherwise the root over the source's rectangle, clipped to the
    /// screen: a window drawable raises BadMatch once the window crosses the
    /// screen edge and is undefined where it is covered. Whatever lies off
    /// screen stays black, so the frame keeps its size.
    fn frame(&self, origin: (i32, i32)) -> Result<shim::Frame, String> {
        let stride = usize::from(self.width) * 4;
        let mut pixmap = None;
        let region = match self.source {
            Source::Window { window_id } if self.composite => {
                // Named per frame: a window that is unmapped or resized gets
                // a new pixmap, and the old name would keep stale contents.
                let id = self.connection.generate_id().map_err(|e| e.to_string())?;
                self.connection
                    .composite_name_window_pixmap(window_id, id)
                    .map_err(|e| e.to_string())?
                    .check()
                    .map_err(|e| e.to_string())?;
                pixmap = Some(id);
                Some((id, (0, 0, self.width, self.height), (0, 0)))
            }
            _ => clip(origin, (self.width, self.height), self.root_size)
                .map(|rect| (self.root, rect, origin)),
        };
        // A full-frame read overwrites every byte, so the buffer needs no zeroing first.
        // `vec![0; len]` pays a 33 MB memset per 4K frame on top of the copy — measured
        // 5,75 ms against 3,01 ms for the same copy into `with_capacity` memory (16.12).
        // Every other read (clipped region, off-screen source) keeps the zeroed buffer:
        // the bytes outside the region are pixels the file must still show as black.
        let full_frame = matches!(
            region,
            Some((_, (x, y, width, height), origin))
                if i32::from(x) == origin.0
                    && i32::from(y) == origin.1
                    && width == self.width
                    && height == self.height
        );
        let mut pixels = if full_frame {
            let mut buffer = Vec::with_capacity(stride * usize::from(self.height));
            // SAFETY: the read closure below copies `height` rows of `width * 4` bytes at
            // zero offsets — every byte of this buffer — or returns an error, in which
            // case the buffer is dropped unread.
            unsafe { buffer.set_len(stride * usize::from(self.height)) };
            buffer
        } else {
            vec![0; stride * usize::from(self.height)]
        };
        let read_started = std::time::Instant::now();
        let read = (|| -> Result<(), String> {
            let Some((drawable, (x, y, width, height), origin)) = region else {
                return Ok(());
            };
            if let Some((out_w, out_h)) = self.output {
                if (out_w, out_h) != (width, height) {
                    return self.read_scaled(drawable, (x, y, width, height), (out_w, out_h), &mut pixels);
                }
            }
            let row = usize::from(width) * 4;
            let len = row * usize::from(height);
            let fallback;
            let rows = match &self.shm {
                Some(shm) => {
                    self.connection
                        .shm_get_image(
                            drawable,
                            x,
                            y,
                            width,
                            height,
                            u32::MAX,
                            ImageFormat::Z_PIXMAP.into(),
                            shm.seg,
                            0,
                        )
                        .map_err(|e| e.to_string())?
                        .reply()
                        .map_err(|e| e.to_string())?;
                    // SAFETY: the reply is in, so the server has finished
                    // writing; `len` never exceeds the segment (the source size).
                    unsafe { std::slice::from_raw_parts(shm.ptr, len) }
                }
                None => {
                    fallback = self
                        .connection
                        .get_image(ImageFormat::Z_PIXMAP, drawable, x, y, width, height, u32::MAX)
                        .map_err(|e| e.to_string())?
                        .reply()
                        .map_err(|e| e.to_string())?
                        .data;
                    if fallback.len() != len {
                        return Err("X11 returned an unexpected image stride".into());
                    }
                    &fallback[..]
                }
            };
            let dx = (i32::from(x) - origin.0) as usize * 4;
            let dy = (i32::from(y) - origin.1) as usize;
            for (line, source) in rows.chunks_exact(row).enumerate() {
                let start = (dy + line) * stride + dx;
                pixels[start..start + row].copy_from_slice(source);
            }
            Ok(())
        })();
        if let Some(id) = pixmap {
            let _ = self.connection.free_pixmap(id);
        }
        read?;
        // Wall clock for X11's own read into our buffer, reported periodically: the counters in
        // `capture-stopped` cover convert/upload/encode only, and the gap between their sum and
        // the achieved frame rate lives here (приёмка 09.12: «остаток вне счётчиков»).
        {
            use std::sync::atomic::{AtomicU64, Ordering};
            static READ_NS: AtomicU64 = AtomicU64::new(0);
            static READ_FRAMES: AtomicU64 = AtomicU64::new(0);
            let elapsed = read_started.elapsed().as_nanos() as u64;
            let total = READ_NS.fetch_add(elapsed, Ordering::Relaxed) + elapsed;
            let frames = READ_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
            if frames % 120 == 0 {
                let avg_ms = (total as f64 / frames as f64) / 1_000_000.0;
                // stderr, because this helper's `emitter` is not in scope on the read path and
                // the JS side forwards helper stderr into the capture log verbatim.
                eprintln!("[x11-read] X11 read+copy: {avg_ms:.2} ms/frame avg over {frames} frames");
            }
        }
        // A scaled read leaves the frame at the OUTPUT size, packed tighter: the converter and
        // the encoder both take their geometry from this struct, so it must describe what is in
        // `pixels`, not the screen it came from.
        let (frame_stride, frame_width, frame_height) = match self.output {
            Some((out_w, out_h)) if (out_w, out_h) != (self.width, self.height) => (
                usize::from(out_w) * 4,
                out_w,
                out_h,
            ),
            _ => (stride, self.width, self.height),
        };
        pixels.truncate(frame_stride * usize::from(frame_height));
        Ok(shim::Frame {
            pixels,
            stride: frame_stride,
            width: frame_width.into(),
            height: frame_height.into(),
            video_format: shim::constants().video_format_bgrx,
            crop: shim::CropRect {
                x: 0,
                y: 0,
                width: self.width.into(),
                height: self.height.into(),
            },
            ..Default::default()
        })
    }
}

/// Whether `visual` lays its pixels out as the encoder's BGRX.
fn is_bgrx(screen: &Screen, visual: u32) -> bool {
    screen
        .allowed_depths
        .iter()
        .flat_map(|depth| &depth.visuals)
        .find(|v| v.visual_id == visual)
        .is_some_and(|v| v.red_mask == 0xff0000 && v.green_mask == 0xff00 && v.blue_mask == 0xff)
}

/// Asks the server to keep the window's contents in an off-screen pixmap.
/// Automatic redirection changes nothing on screen and ends with our
/// connection. `false` (read the root instead) without XComposite 0.2 or for
/// a window whose pixels are not 32-bit.
fn redirect(connection: &RustConnection, window: u32, depth: u8) -> bool {
    let packed = connection
        .setup()
        .pixmap_formats
        .iter()
        .any(|f| f.depth == depth && f.bits_per_pixel == 32 && f.scanline_pad == 32);
    packed
        && connection
            .composite_query_version(0, 2)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|v| (v.major_version, v.minor_version) >= (0, 2))
        && connection
            .composite_redirect_window(window, Redirect::AUTOMATIC)
            .ok()
            .and_then(|cookie| cookie.check().ok())
            .is_some()
}

/// The part of a `size` rectangle at `origin` that lies on a `root`-sized
/// screen, in root coordinates; `None` when none of it does.
fn clip(origin: (i32, i32), size: (u16, u16), root: (u16, u16)) -> Option<(i16, i16, u16, u16)> {
    let (left, top) = (origin.0.max(0), origin.1.max(0));
    let right = (origin.0 + i32::from(size.0)).min(i32::from(root.0));
    let bottom = (origin.1 + i32::from(size.1)).min(i32::from(root.1));
    (right > left && bottom > top).then(|| {
        (
            left as i16,
            top as i16,
            (right - left) as u16,
            (bottom - top) as u16,
        )
    })
}

fn validate_display(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    root: (u16, u16),
) -> Result<(), String> {
    if x < 0
        || y < 0
        || width < 2
        || height < 2
        || i64::from(x) + i64::from(width) > i64::from(root.0)
        || i64::from(y) + i64::from(height) > i64::from(root.1)
        || x > i16::MAX.into()
        || y > i16::MAX.into()
    {
        return Err("The selected X11 display is outside the root window".into());
    }
    Ok(())
}

fn cursor_asset(cursor: &GetCursorImageReply) -> Result<CursorAsset, String> {
    let bitmap = shim::CursorBitmap {
        format: shim::constants().video_format_bgra,
        width: cursor.width.into(),
        height: cursor.height.into(),
        stride: i32::from(cursor.width) * 4,
        pixels: cursor
            .cursor_image
            .iter()
            .flat_map(|pixel| pixel.to_le_bytes())
            .collect(),
    };
    let encoded = bitmap::encode(&shim::constants(), &bitmap)?;
    Ok(CursorAsset {
        id: encoded.id,
        image_data_url: encoded.image_data_url,
        width: encoded.width,
        height: encoded.height,
        hotspot_x: cursor.xhot.into(),
        hotspot_y: cursor.yhot.into(),
    })
}

fn paint_cursor(frame: &mut shim::Frame, cursor: &GetCursorImageReply, origin: (i32, i32)) {
    let left = i32::from(cursor.x) - i32::from(cursor.xhot) - origin.0;
    let top = i32::from(cursor.y) - i32::from(cursor.yhot) - origin.1;
    for y in 0..i32::from(cursor.height) {
        for x in 0..i32::from(cursor.width) {
            let (dx, dy) = (left + x, top + y);
            if dx < 0 || dy < 0 || dx >= frame.width || dy >= frame.height {
                continue;
            }
            let argb = cursor.cursor_image[(y * i32::from(cursor.width) + x) as usize];
            let alpha = argb >> 24;
            let offset = dy as usize * frame.stride + dx as usize * 4;
            for channel in 0..3 {
                let source = (argb >> (channel * 8)) & 255;
                let dest = u32::from(frame.pixels[offset + channel]);
                frame.pixels[offset + channel] =
                    (source + (dest * (255 - alpha) + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// Читает кадры в своём потоке, на своём X11-соединении и своём SHM-сегменте, и отдаёт
/// их в цикл записи — чтение и конвертация/загрузка/энкод перекрываются, а не складываются.
///
/// ЗАЧЕМ (16.12). Бюджет 4K@60 — 16,7 мс/кадр, и цикл тратил их ПОСЛЕДОВАТЕЛЬНО: чтение
/// 12,85 мс + конвертация 5,5 + загрузка 5,4 + энкод 0,35 ≈ 24 мс → 37,7 к/с в замере
/// против открытого порога 45. Чтение — самостоятельное X11-соединение, ему не нужен
/// поток конвертации: перекрытие оставляет max(12,85, 11,2) ≈ 13 мс на кадр.
///
/// Только Display-источники: Window-источник перенаправлен (redirect) и именован
/// pixmap'ом на СВОЁМ соединении, второе соединение этого для того же окна не повторит.
/// Что читающий поток отдаёт в цикл записи.
///
/// `Nv12` — кадр уже сконвертирован из SHM-среза: 12 МБ вместо 33 МБ RGB, посреди не
/// было промежуточной копии. `Rgb` — обычный кадр (scaled-read, Window-источник,
/// режим с врисованным курсором), как было.
enum PipeFrame {
    Nv12 {
        y: Vec<u8>,
        uv: Vec<u8>,
        width: usize,
        height: usize,
    },
    Rgb(shim::Frame),
}

enum Take {
    Frame(PipeFrame),
    Idle,
    Closed,
}

struct FramePipe {
    rx: mpsc::Receiver<PipeFrame>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl FramePipe {
    fn start(
        source: Option<Source>,
        scaled_height: Option<u16>,
        paint_cursor_mode: bool,
        allow_nv12: bool,
    ) -> Self {
        let (tx, rx) = mpsc::sync_channel::<PipeFrame>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            // Своё соединение открывается ВНУТРИ потока: `Desktop` держит сырой указатель
            // SHM и намеренно не `Send`. Ошибка открытия завершает поток — приёмник это
            // увидит как `Closed`, и цикл вернётся к последовательному чтению.
            let Ok(desktop) = Desktop::open(source, true, scaled_height) else {
                return;
            };
            loop {
                if stop_thread.load(Ordering::Relaxed) {
                    return;
                }
                // origin спрашивается на каждом кадре: экран между кадрами может
                // переконфигурироваться, и клип считается по нему.
                let prepared = match desktop.origin() {
                    Ok(origin) if allow_nv12 && !paint_cursor_mode => match desktop.read_nv12(origin) {
                        Some(Ok(nv12)) => Ok(PipeFrame::Nv12 {
                            y: nv12.0,
                            uv: nv12.1,
                            width: nv12.2,
                            height: nv12.3,
                        }),
                        // Условия zero-copy не выполнены (SHM нет, scaled-read, регион бы
                        // обрезан): обычный путь через `frame()`.
                        None | Some(Err(_)) => match desktop.frame(origin) {
                            Ok(frame) => Ok(PipeFrame::Rgb(frame)),
                            Err(error) => Err(error),
                        },
                    },
                    Ok(origin) => match desktop.frame(origin) {
                        Ok(frame) => Ok(PipeFrame::Rgb(frame)),
                        Err(error) => Err(error),
                    },
                    Err(error) => Err(error),
                };
                let frame = match prepared {
                    Ok(frame) => frame,
                    // Сбой чтения посреди кадра завершает читателя; цикл дожмует то, что
                    // успел закодировать, и закончит запись, а не закрутит пустой цикл.
                    Err(_) => return,
                };
                let mut pending = frame;
                loop {
                    if stop_thread.load(Ordering::Relaxed) {
                        return;
                    }
                    match tx.try_send(pending) {
                        Ok(()) => break,
                        Err(TrySendError::Full(frame)) => {
                            pending = frame;
                            std::thread::sleep(Duration::from_micros(200));
                        }
                        Err(TrySendError::Disconnected(_)) => return,
                    }
                }
            }
        });
        Self {
            rx,
            stop,
            handle: Some(handle),
        }
    }

    fn take(&self, wait: Duration) -> Take {
        match self.rx.recv_timeout(wait) {
            Ok(frame) => Take::Frame(frame),
            Err(RecvTimeoutError::Timeout) => Take::Idle,
            Err(RecvTimeoutError::Disconnected) => Take::Closed,
        }
    }

    /// Выбросить всё, что пришло до паузы: после неё кадр не имеет права попасть в файл.
    fn drain(&self) {
        while self.rx.try_recv().is_ok() {}
    }
}

impl Drop for FramePipe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub fn run<W: Write>(request: &Request, emitter: &mut Emitter<W>) -> Result<(), String> {
    // OFF by default: the XRender path below crashed the helper on its first frame
    // (SIGSEGV — actually an empty-encoder drain, found by backtrace 10.12) and the
    // acceptance kept it out of the default: measured no read win, only less memory
    // for the buffer (16.12). `OPENSCREEN_X11_SCALED=1` opts in.
    let scaled_height = if std::env::var("OPENSCREEN_X11_SCALED").map(|v| v == "1").unwrap_or(false) {
        request
            .video
            .as_ref()
            .and_then(|video| video.max_height)
            .filter(|height| *height >= 120 && *height <= 4320)
            .map(|height| height as u16)
    } else {
        None
    };
    let desktop = Desktop::open(
        request.source.clone(),
        request.output_path.is_some(),
        scaled_height,
    )?;
    let cursor_mode = request.cursor_mode()?;
    let mut emit = |event: &Event| emitter.emit(event).map_err(|e| e.to_string());
    emit(&Event::Ready {
        timestamp_ms: timestamp_ms(),
        pipewire_version: None,
        cursor_metadata_supported: true,
        cursor_mode: cursor_mode.as_str(),
        backend: "x11",
    })?;
    if request.probe_only {
        return Ok(());
    }
    let origin = desktop.origin()?;
    emit(&Event::SourceSelected {
        timestamp_ms: timestamp_ms(),
        node_id: 0,
        source_kind: Some(desktop.kind()),
        position_x: Some(origin.0),
        position_y: Some(origin.1),
    })?;
    emit(&Event::StreamStarted {
        timestamp_ms: timestamp_ms(),
        node_id: 0,
        width: desktop.width.into(),
        height: desktop.height.into(),
        position_x: Some(origin.0),
        position_y: Some(origin.1),
        source_kind: Some(desktop.kind()),
    })?;
    let (sender, receiver) = mpsc::channel();
    crate::spawn_stdin_reader(sender);
    if request.defer_start {
        loop {
            match receiver.recv() {
                Ok(Message::Record) => break,
                Ok(Message::Stop) | Err(_) => return Ok(()),
                _ => {}
            }
        }
    }
    // Clicks made before the take (the countdown) belong to no frame of it.
    while desktop
        .connection
        .poll_for_event()
        .map_err(|e| e.to_string())?
        .is_some()
    {}
    let mut audio_configs = request.audio_sources();
    // Without PipeWire the take loses its audio, not its video.
    if !audio_configs.is_empty() {
        if let Err(message) = shim::load() {
            emit(&Event::Warning {
                code: "audio-unavailable".to_owned(),
                message: format!(
                    "PipeWire could not be loaded, so the recording has no audio track: {message}"
                ),
            })?;
            audio_configs.clear();
        }
    }
    let (_audio_sessions, audio_sources) = crate::start_audio(emitter, &audio_configs);
    let mut capture = if let Some(path) = request.output_path.as_deref() {
        let source_width: i32 = desktop.width.into();
        let source_height: i32 = desktop.height.into();
        // A preset smaller than the source is resampled in the converter; the capture itself
        // keeps reading full-size pixels, because X11 has no cheaper smaller read.
        let out = request.output_size(source_width, source_height);
        // With the scaled read ON the frame ARRIVES at the output size — XRender read it that
        // way — so that is the geometry the encoder must be opened against. Handing it the
        // 4K source made `VideoEncoder::stage` reject every frame as truncated (8 294 400 bytes
        // for 2160 rows of 3840 px), i.e. a recording with zero frames.
        let (arrival_width, arrival_height) = match desktop.output {
            Some((read_w, read_h)) => (i32::from(read_w), i32::from(read_h)),
            None => (source_width, source_height),
        };
        // Unconditional and ungated: the written size decides the whole frame budget, and both
        // sides spent a session guessing which size a recording really took (инцидент 08.12).
        let mut diag = serde_json::Map::new();
        diag.insert("sourceWidth".to_owned(), serde_json::json!(source_width));
        diag.insert("sourceHeight".to_owned(), serde_json::json!(source_height));
        diag.insert("outWidth".to_owned(), serde_json::json!(out.0));
        diag.insert("outHeight".to_owned(), serde_json::json!(out.1));
        let _ = emitter.emit_info(&Event::Debug {
            code: "x11-capture".to_owned(),
            data: diag,
        });
        emitter
            .emit(&Event::Warning {
                code: "capture-size".to_owned(),
                message: format!(
                    "x11 source {source_width}x{source_height} -> written {}x{} (maxHeight {:?})",
                    out.0, out.1, request.video
                ),
            })
            .ok();
        let (capture, selection) = Capture::start(
            std::path::Path::new(path),
            arrival_width,
            arrival_height,
            out,
            request.fps(),
            request.bitrate(),
            encoder::forced_backend_from_env()?,
            audio_sources,
            None,
        )?;
        emitter
            .emit(&Event::EncoderSelection {
                video: selection.backend.as_str().into(),
                rejected: selection.rejected,
            })
            .map_err(|e| e.to_string())?;
        Some(capture)
    } else {
        None
    };
    // Поток чтения: только для записи и только для Display-источника (см. `FramePipe`).
    // `OPENSCREEN_X11_READ_THREAD=0` — одна строка отката к последовательному циклу.
    let pipe = match capture {
        Some(_)
            if matches!(desktop.source, Source::Display { .. })
                && std::env::var("OPENSCREEN_X11_READ_THREAD")
                    .map(|value| value != "0")
                    .unwrap_or(true) =>
        {
            Some(FramePipe::start(
                request.source.clone(),
                scaled_height,
                cursor_mode == crate::portal::CursorMode::Embedded,
                // NV12 zero-copy годится только когда (а) запись не масштабирует —
                // NV12 приходит размером ИСТОЧНИКА, а при maxHeight уменьшает конвертер
                // энкодера; и (б) staging-кадр энкодера и правда NV12 — у софтового
                // YUV420P с хромой в отдельной плоскости (регрессия 16.12: software
                // писал 0 кадров и падал на «stage_nv12 requires an NV12 staging
                // frame»). Оба случая — обычный RGB-путь, как было до zero-copy.
                request.output_size(desktop.width.into(), desktop.height.into())
                    == (desktop.width.into(), desktop.height.into())
                    && capture
                        .as_ref()
                        .map(|capture| capture.accepts_nv12())
                        .unwrap_or(false),
            ))
        }
        _ => None,
    };
    let interval = Duration::from_micros(1_000_000 / request.fps() as u64);
    let sample_interval = Duration::from_millis(
        request
            .sample_interval_ms
            .unwrap_or(crate::DEFAULT_SAMPLE_INTERVAL_MS)
            .max(crate::MIN_SAMPLE_INTERVAL_MS),
    );
    let mut next_frame = Instant::now();
    let mut last_sample = Instant::now() - sample_interval;
    let mut last_serial = None;
    let mut asset: Option<CursorAsset> = None;
    let mut emitted_assets = HashSet::new();
    let mut paused = false;
    let mut started = false;
    // Поток чтения отвалился на середине — дальше читаем сами, а не пустуем.
    let mut pipe_dead = false;
    let result = (|| -> Result<(), String> {
        loop {
            let mut interactions = Vec::new();
            while let Some(event) = desktop
                .connection
                .poll_for_event()
                .map_err(|e| e.to_string())?
            {
                match event {
                    XEvent::XinputRawButtonPress(e) if e.detail == 1 => interactions.push("click"),
                    XEvent::XinputRawButtonRelease(e) if e.detail == 1 => {
                        interactions.push("mouseup")
                    }
                    _ => {}
                }
            }
            if paused {
                // Пауза — граница приватности: кадр, прочитанный до неё, в файл не идёт.
                if let Some(pipe) = pipe.as_ref().filter(|_| !pipe_dead) {
                    pipe.drain();
                }
            }
            if !paused {
                let origin = desktop.origin()?;
                let cursor = desktop
                    .connection
                    .xfixes_get_cursor_image()
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?;
                if cursor_mode.reports_cursor() && last_serial != Some(cursor.cursor_serial) {
                    asset = Some(cursor_asset(&cursor)?);
                    last_serial = Some(cursor.cursor_serial);
                }
                if let Some(capture) = capture.as_mut() {
                    // Кадр из потока чтения; без потока — читаем здесь же, как раньше.
                    // `None` значит «кадр ещё не пришёл» — тик уходит на управляющие
                    // сообщения, а не на повтор уже поставленного кадра.
                    let taken = match pipe.as_ref().filter(|_| !pipe_dead) {
                        Some(pipe) => match pipe.take(interval * 2) {
                            Take::Frame(frame) => match frame {
                                PipeFrame::Nv12 {
                                    y,
                                    uv,
                                    width,
                                    height,
                                } => {
                                    capture.stage_nv12(&y, &uv, width, height)?;
                                    capture.advance()?;
                                    true
                                }
                                PipeFrame::Rgb(mut frame) => {
                                    if cursor_mode == crate::portal::CursorMode::Embedded {
                                        paint_cursor(&mut frame, &cursor, origin);
                                    }
                                    capture.stage(&frame)?;
                                    capture.advance()?;
                                    true
                                }
                            }
                            Take::Idle => false,
                            Take::Closed => {
                                pipe_dead = true;
                                false
                            }
                        },
                        None => {
                            let mut frame = desktop.frame(origin)?;
                            if cursor_mode == crate::portal::CursorMode::Embedded {
                                paint_cursor(&mut frame, &cursor, origin);
                            }
                            capture.stage(&frame)?;
                            capture.advance()?;
                            true
                        }
                    };
                    // `taken` теперь сам ответит, поставлен ли кадр (каждая ветка своей
                    // рукой ставит и энкодит — своя геометрия у NV12 и RGB).
                    let staged = taken;
                    if staged && !started {
                        emitter
                            .emit(&Event::CaptureStarted {
                                timestamp_ms: timestamp_ms(),
                                path: request.output_path.clone().unwrap_or_default(),
                                width: desktop.width.into(),
                                height: desktop.height.into(),
                                fps: request.fps(),
                            })
                            .map_err(|e| e.to_string())?;
                        started = true;
                    }
                }
                if cursor_mode.reports_cursor()
                    && (last_sample.elapsed() >= sample_interval || !interactions.is_empty())
                {
                    if interactions.is_empty() {
                        interactions.push("move");
                    }
                    let (x, y) = (
                        i32::from(cursor.x) - origin.0,
                        i32::from(cursor.y) - origin.1,
                    );
                    for interaction in interactions {
                        let new_asset = asset
                            .as_ref()
                            .filter(|a| emitted_assets.insert(a.id.clone()))
                            .cloned();
                        emitter
                            .emit(&Event::CursorSample {
                                timestamp_ms: timestamp_ms(),
                                x,
                                y,
                                width: desktop.width.into(),
                                height: desktop.height.into(),
                                visible: x >= 0
                                    && y >= 0
                                    && x < i32::from(desktop.width)
                                    && y < i32::from(desktop.height),
                                asset_id: asset.as_ref().map(|a| a.id.clone()),
                                asset: new_asset,
                                interaction_type: Some(interaction.into()),
                            })
                            .map_err(|e| e.to_string())?;
                    }
                    last_sample = Instant::now();
                }
            }
            next_frame += interval;
            // С потоком чтения цикл не спит до следующего тика: он ждёт кадр у самого
            // потока (`take`), а здесь только мгновенно проверяет управляющие сообщения.
            let wait = if pipe.is_some() && !pipe_dead {
                Duration::ZERO
            } else {
                next_frame.saturating_duration_since(Instant::now())
            };
            match receiver.recv_timeout(wait) {
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Message::Pause) => {
                    paused = true;
                    if let Some(c) = capture.as_mut() {
                        c.pause();
                    }
                }
                Ok(Message::Resume) => {
                    paused = false;
                    if let Some(c) = capture.as_mut() {
                        c.resume();
                    }
                }
                _ => {}
            }
            // Do not build a backlog of frame requests if encoding is slower
            // than the selected rate. Capture retains wall-clock timestamps.
            if next_frame < Instant::now() - interval {
                next_frame = Instant::now();
            }
        }
        Ok(())
    })();
    let mut exit_code = 0;
    if let Some(capture) = capture {
        crate::finish_capture(emitter, capture, None, &mut exit_code);
    }
    result?;
    if exit_code != 0 {
        return Err("Could not finalize the X11 recording".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_never_falls_back_to_xwayland() {
        assert!(!uses_x11(Some("wayland"), Some("wayland-0"), Some(":0")));
        assert!(!uses_x11(Some("x11"), Some("wayland-0"), Some(":0")));
        assert!(uses_x11(Some("x11"), None, Some(":0")));
        assert!(uses_x11(None, None, Some(":0")));
        assert!(!uses_x11(None, None, None));
    }

    #[test]
    fn display_bounds_must_be_inside_the_x11_root() {
        assert!(validate_display(1920, 0, 1920, 1080, (3840, 1080)).is_ok());
        assert!(validate_display(1920, 0, 1921, 1080, (3840, 1080)).is_err());
        assert!(validate_display(-1, 0, 1920, 1080, (3840, 1080)).is_err());
        assert!(validate_display(0, 0, u32::MAX, 1080, (3840, 1080)).is_err());
    }

    #[test]
    fn capture_is_clipped_to_the_screen() {
        let root = (1920, 1080);
        assert_eq!(clip((0, 0), (1920, 1080), root), Some((0, 0, 1920, 1080)));
        assert_eq!(clip((-100, 50), (400, 300), root), Some((0, 50, 300, 300)));
        assert_eq!(clip((1800, 1000), (400, 300), root), Some((1800, 1000, 120, 80)));
        assert_eq!(clip((1920, 0), (400, 300), root), None);
        assert_eq!(clip((-400, -300), (400, 300), root), None);
    }

    #[test]
    fn embedded_cursor_blends_premultiplied_channels() {
        let mut frame = shim::Frame {
            pixels: vec![20, 40, 60, 255],
            width: 1,
            height: 1,
            stride: 4,
            ..Default::default()
        };
        let cursor = GetCursorImageReply {
            width: 1,
            height: 1,
            cursor_image: vec![0x80800000],
            ..Default::default()
        };
        paint_cursor(&mut frame, &cursor, (0, 0));
        assert_eq!(frame.pixels, [10, 20, 158, 255]);
    }

    #[test]
    fn cursor_hotspot_is_clipped_at_the_source_edge() {
        let mut frame = shim::Frame {
            pixels: vec![20, 40, 60, 255],
            width: 1,
            height: 1,
            stride: 4,
            ..Default::default()
        };
        let cursor = GetCursorImageReply {
            width: 2,
            height: 1,
            xhot: 1,
            cursor_image: vec![0xff00ff00, 0xff0000ff],
            ..Default::default()
        };
        paint_cursor(&mut frame, &cursor, (0, 0));
        assert_eq!(frame.pixels, [255, 0, 0, 255]);
    }
}
