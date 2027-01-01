// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
//! Baremetal framebuffer backend: a virtio-GPU (MMIO) display driver
//! plus a text renderer, exposed as a [`ConsoleIO`] implementation.
//!
//! The driver targets QEMU `virt` only (like the other baremetal code):
//! it scans the virtio-MMIO slots for the GPU (device ID 16), sets up
//! control queue 0 for both the legacy (version 1, PFN-based ring
//! layout) and modern (version 2, explicit ring addresses) transports,
//! then creates/attaches/scanouts a 2D resource backed by a
//! caller-owned pixel buffer (B8G8R8A8, tightly packed). Text drawn by
//! [`TextRenderer`] is presented with transfer + flush commands for
//! the dirty rectangle only.
//!
//! Console input reads lines from the PL011 UART at `0x0900_0000`
//! (echoing through the renderer); on hosted targets `read_line`
//! reports EOF immediately, since there is no baremetal UART to poll.

use alloc::string::String;
use core::sync::atomic::Ordering;

use crate::platform::ConsoleIO;

/// A pixel rectangle in framebuffer coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    fn union(self, other: Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.w).max(other.x + other.w);
        let bottom = (self.y + self.h).max(other.y + other.h);
        Rect {
            x,
            y,
            w: right - x,
            h: bottom - y,
        }
    }
}

/// 8x8 glyphs (one byte per row, MSB = leftmost pixel) for printable
/// ASCII. Lowercase maps to the uppercase glyphs; anything else gets
/// an outline box.
fn glyph(byte: u8) -> [u8; 8] {
    match byte.to_ascii_uppercase() {
        b' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'!' => [0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x00],
        b'"' => [0x24, 0x24, 0x24, 0x24, 0x00, 0x00, 0x00, 0x00],
        b'#' => [0x24, 0x24, 0x7E, 0x24, 0x24, 0x7E, 0x24, 0x24],
        b'$' => [0x18, 0x3E, 0x7A, 0x68, 0x3E, 0x1A, 0x7E, 0x18],
        b'%' => [0x62, 0x64, 0x08, 0x10, 0x20, 0x4C, 0x46, 0x00],
        b'&' => [0x3C, 0x66, 0x60, 0x38, 0x6C, 0x66, 0x3C, 0x00],
        b'\'' => [0x18, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'(' => [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00],
        b')' => [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00],
        b'*' => [0x00, 0x18, 0x7E, 0x3C, 0x7E, 0x18, 0x00, 0x00],
        b'+' => [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00],
        b',' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x10],
        b'-' => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00],
        b'/' => [0x06, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x60, 0x00],
        b'0' => [0x3C, 0x66, 0xC6, 0xD6, 0xCE, 0x66, 0x3C, 0x00],
        b'1' => [0x18, 0x38, 0x78, 0x18, 0x18, 0x18, 0x3C, 0x00],
        b'2' => [0x3C, 0x66, 0x06, 0x0C, 0x18, 0x30, 0x7E, 0x00],
        b'3' => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00],
        b'4' => [0x0C, 0x1C, 0x3C, 0x6C, 0xFF, 0x0C, 0x0C, 0x00],
        b'5' => [0x7E, 0x60, 0x60, 0x7C, 0x06, 0x06, 0x7E, 0x00],
        b'6' => [0x3C, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x3C, 0x00],
        b'7' => [0xFF, 0x06, 0x0C, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'8' => [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00],
        b'9' => [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x3C, 0x00],
        b':' => [0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x00],
        b';' => [0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x10],
        b'<' => [0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00],
        b'=' => [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00],
        b'>' => [0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x00],
        b'?' => [0x3C, 0x66, 0x06, 0x0C, 0x18, 0x00, 0x18, 0x00],
        b'@' => [0x3C, 0x66, 0x6E, 0x7A, 0x72, 0x60, 0x3C, 0x00],
        b'A' => [0x3C, 0x66, 0xC3, 0xFF, 0xC3, 0xC3, 0xC3, 0x00],
        b'B' => [0xFC, 0x66, 0x66, 0x7C, 0x66, 0x66, 0xFC, 0x00],
        b'C' => [0x3C, 0x66, 0xC0, 0xC0, 0xC0, 0x66, 0x3C, 0x00],
        b'D' => [0xF8, 0xCC, 0xC6, 0xC6, 0xC6, 0xCC, 0xF8, 0x00],
        b'E' => [0xFF, 0xC0, 0xC0, 0xFC, 0xC0, 0xC0, 0xFF, 0x00],
        b'F' => [0xFF, 0xC0, 0xC0, 0xFC, 0xC0, 0xC0, 0xC0, 0x00],
        b'G' => [0x3C, 0x66, 0xC0, 0xCE, 0xC6, 0x66, 0x3C, 0x00],
        b'H' => [0xC3, 0xC3, 0xC3, 0xFF, 0xC3, 0xC3, 0xC3, 0x00],
        b'I' => [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        b'J' => [0x1E, 0x0C, 0x0C, 0x0C, 0x0C, 0xCC, 0x78, 0x00],
        b'K' => [0xC6, 0xCC, 0xD8, 0xF0, 0xD8, 0xCC, 0xC6, 0x00],
        b'L' => [0xC0, 0xC0, 0xC0, 0xC0, 0xC0, 0xC0, 0xFF, 0x00],
        b'M' => [0xC3, 0xE7, 0xFF, 0xDB, 0xC3, 0xC3, 0xC3, 0x00],
        b'N' => [0xC3, 0xE3, 0xF3, 0xDB, 0xCF, 0xC7, 0xC3, 0x00],
        b'O' => [0x3C, 0x66, 0xC3, 0xC3, 0xC3, 0x66, 0x3C, 0x00],
        b'P' => [0xFC, 0x66, 0x66, 0xFC, 0xC0, 0xC0, 0xC0, 0x00],
        b'Q' => [0x3C, 0x66, 0xC3, 0xC3, 0xDB, 0xDE, 0x7C, 0x00],
        b'R' => [0xFC, 0x66, 0x66, 0xFC, 0xD8, 0xCC, 0xC6, 0x00],
        b'S' => [0x7C, 0xC6, 0xC0, 0x7C, 0x06, 0xC6, 0x7C, 0x00],
        b'T' => [0xFF, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'U' => [0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0x66, 0x3C, 0x00],
        b'V' => [0xC3, 0xC3, 0xC3, 0xC3, 0x66, 0x66, 0x3C, 0x00],
        b'W' => [0xC3, 0xC3, 0xC3, 0xDB, 0xDB, 0xFF, 0x66, 0x00],
        b'X' => [0xC3, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0xC3, 0x00],
        b'Y' => [0xC3, 0xC3, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00],
        b'Z' => [0xFF, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xFF, 0x00],
        b'[' => [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00],
        b'\\' => [0x60, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x06, 0x00],
        b']' => [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00],
        b'^' => [0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF],
        b'`' => [0x30, 0x30, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'{' => [0x1C, 0x18, 0x18, 0x70, 0x18, 0x18, 0x1C, 0x00],
        b'|' => [0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'}' => [0x70, 0x18, 0x18, 0x1C, 0x18, 0x18, 0x70, 0x00],
        b'~' => [0x00, 0x00, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00],
        _ => [0xFF, 0x81, 0x81, 0x81, 0x81, 0x81, 0xFF, 0x00],
    }
}

/// Text renderer over a caller-owned B8G8R8A8 pixel buffer.
pub struct TextRenderer<'a> {
    buffer: &'a mut [u8],
    width: u32,
    height: u32,
    scale: u32,
    cursor_x: u32,
    cursor_y: u32,
    fg: [u8; 4],
    bg: [u8; 4],
    dirty: Option<Rect>,
}

impl<'a> TextRenderer<'a> {
    /// Renderer with 2x glyph scaling, white on black.
    pub fn new(buffer: &'a mut [u8], width: u32, height: u32) -> Self {
        Self::with_scale(buffer, width, height, 2)
    }

    /// Renderer with an explicit integer glyph scale (>= 1).
    pub fn with_scale(buffer: &'a mut [u8], width: u32, height: u32, scale: u32) -> Self {
        let mut renderer = Self {
            buffer,
            width,
            height,
            scale: scale.max(1),
            cursor_x: 0,
            cursor_y: 0,
            fg: [0xFF, 0xFF, 0xFF, 0xFF],
            bg: [0x00, 0x00, 0x00, 0xFF],
            dirty: None,
        };
        renderer.clear();
        renderer
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    fn cell_w(&self) -> u32 {
        8 * self.scale
    }

    fn cell_h(&self) -> u32 {
        8 * self.scale
    }

    /// Fills the surface with the background colour and homes the cursor.
    pub fn clear(&mut self) {
        for chunk in self.buffer.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&self.bg);
        }
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.dirty = Some(Rect {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        });
    }

    /// Returns and clears the region changed since the last call.
    pub fn take_dirty(&mut self) -> Option<Rect> {
        self.dirty.take()
    }

    fn mark_dirty(&mut self, rect: Rect) {
        self.dirty = Some(match self.dirty {
            Some(current) => current.union(rect),
            None => rect,
        });
    }

    fn set_pixel(&mut self, x: u32, y: u32, color: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let offset = ((y * self.width + x) * 4) as usize;
        if offset + 4 <= self.buffer.len() {
            self.buffer[offset..offset + 4].copy_from_slice(&color);
        }
    }

    fn draw_cell(&mut self, byte: u8, cell_x: u32, cell_y: u32) {
        let glyph = glyph(byte);
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..8u32 {
                let color = if bits & (0x80 >> col) != 0 {
                    self.fg
                } else {
                    self.bg
                };
                for dy in 0..self.scale {
                    for dx in 0..self.scale {
                        self.set_pixel(
                            cell_x + col * self.scale + dx,
                            cell_y + row as u32 * self.scale + dy,
                            color,
                        );
                    }
                }
            }
        }
        self.mark_dirty(Rect {
            x: cell_x,
            y: cell_y,
            w: self.cell_w(),
            h: self.cell_h(),
        });
    }

    fn scroll_up(&mut self) {
        let row_bytes = (self.cell_h() * self.width * 4) as usize;
        if row_bytes >= self.buffer.len() {
            return;
        }
        self.buffer.copy_within(row_bytes.., 0);
        let len = self.buffer.len();
        for chunk in self.buffer[len - row_bytes..].as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&self.bg);
        }
        self.dirty = Some(Rect {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        });
    }

    fn newline(&mut self) {
        self.cursor_x = 0;
        self.cursor_y = self.cursor_y.saturating_add(self.cell_h());
        if self.cursor_y + self.cell_h() > self.height {
            self.scroll_up();
            self.cursor_y = self.cursor_y.saturating_sub(self.cell_h());
        }
    }

    fn advance(&mut self) {
        self.cursor_x = self.cursor_x.saturating_add(self.cell_w());
        if self.cursor_x + self.cell_w() > self.width {
            self.newline();
        }
    }

    fn backspace(&mut self) {
        if self.cursor_x >= self.cell_w() {
            self.cursor_x -= self.cell_w();
        } else if self.cursor_y >= self.cell_h() {
            self.cursor_y -= self.cell_h();
            self.cursor_x = self.width.saturating_sub(self.cell_w());
        } else {
            return;
        }
        let (x, y) = (self.cursor_x, self.cursor_y);
        self.draw_cell(b' ', x, y);
    }

    /// Writes one byte: printable ASCII draws a glyph, `\n`/`\r`
    /// move the cursor, tab advances four cells, DEL/BS erases back.
    /// Other control bytes are ignored.
    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\r' => self.cursor_x = 0,
            0x08 | 0x7F => self.backspace(),
            b'\t' => {
                for _ in 0..4 {
                    self.advance();
                }
            }
            0x20..=0x7E => {
                let (x, y) = (self.cursor_x, self.cursor_y);
                self.draw_cell(byte, x, y);
                self.advance();
            }
            _ => {}
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_byte(byte);
        }
    }
}

// ---- virtio-MMIO GPU ----

const MMIO_BASE: u32 = 0x0A00_0000;
const MMIO_STRIDE: u32 = 0x200;

fn mmio_reg(base: u32, offset: u32) -> *mut u32 {
    base.wrapping_add(offset) as *mut u32
}

fn read_reg(base: u32, offset: u32) -> u32 {
    unsafe { core::ptr::read_volatile(mmio_reg(base, offset)) }
}

fn write_reg(base: u32, offset: u32, value: u32) {
    unsafe { core::ptr::write_volatile(mmio_reg(base, offset), value) }
}

fn find_gpu() -> Option<u32> {
    for slot in 0..32u32 {
        let base = MMIO_BASE + slot * MMIO_STRIDE;
        if read_reg(base, 0x00) == 0x7472_6976 && read_reg(base, 0x08) == 16 {
            return Some(base);
        }
    }
    None
}

// NOTE: no align(64) on Desc - the descriptor stride must stay 16 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Desc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct Avail {
    flags: u16,
    idx: u16,
    ring: [u16; 16],
    used_event: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UsedElem {
    id: u32,
    len: u32,
}

#[repr(C)]
struct Used {
    flags: u16,
    idx: u16,
    elems: [UsedElem; 16],
    avail_event: u16,
}

// One contiguous queue area: the legacy (version 1) transport derives
// the ring addresses from the descriptor table page (avail right after
// the descriptors, used at the next queue-alignment boundary), while
// the modern (version 2) transport programs each address explicitly.
#[repr(C, align(4096))]
struct QueueArea {
    descs: [Desc; 16],
    avail: Avail,
    _pad: [u8; 4096 - core::mem::size_of::<[Desc; 16]>() - core::mem::size_of::<Avail>()],
    used: Used,
}

const AVAIL_OFF: usize = core::mem::size_of::<[Desc; 16]>();
const USED_OFF: usize = 4096;

static mut QUEUE: QueueArea = QueueArea {
    descs: [Desc {
        addr: 0,
        len: 0,
        flags: 0,
        next: 0,
    }; 16],
    avail: Avail {
        flags: 0,
        idx: 0,
        ring: [0; 16],
        used_event: 0,
    },
    _pad: [0; 4096 - core::mem::size_of::<[Desc; 16]>() - core::mem::size_of::<Avail>()],
    used: Used {
        flags: 0,
        idx: 0,
        elems: [UsedElem { id: 0, len: 0 }; 16],
        avail_event: 0,
    },
};

fn queue_base() -> *mut u8 {
    core::ptr::addr_of_mut!(QUEUE).cast::<u8>()
}

#[repr(C)]
struct CtrlHdr {
    ty: u32,
    flags: u32,
    fence_id: u64,
    ctx_id: u32,
    padding: u32,
}

fn ctrl_hdr(ty: u32) -> CtrlHdr {
    CtrlHdr {
        ty,
        flags: 0,
        fence_id: 0,
        ctx_id: 0,
        padding: 0,
    }
}

#[repr(C)]
struct RectCmd {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[repr(C)]
struct Create2d {
    hdr: CtrlHdr,
    resource_id: u32,
    format: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
struct MemEntry {
    addr: u64,
    len: u32,
    padding: u32,
}

#[repr(C)]
struct Attach {
    hdr: CtrlHdr,
    resource_id: u32,
    nr_entries: u32,
    entries: [MemEntry; 1],
}

#[repr(C)]
struct SetScanout {
    hdr: CtrlHdr,
    rect: RectCmd,
    scanout: u32,
    resource_id: u32,
}

#[repr(C)]
struct Transfer {
    hdr: CtrlHdr,
    rect: RectCmd,
    offset: u64,
    resource_id: u32,
    padding: u32,
}

#[repr(C)]
struct Flush {
    hdr: CtrlHdr,
    rect: RectCmd,
    resource_id: u32,
    padding: u32,
}

#[repr(C)]
struct Resp {
    ty: u32,
    flags: u32,
}

const RESP_OK_NODATA: u32 = 0x1100;
const RESOURCE_ID: u32 = 1;

/// virtio-GPU display: control queue plus a text renderer over the
/// caller-owned backing buffer bound to scanout 0.
pub struct VirtioGpu<'a> {
    base: u32,
    queue_size: u16,
    avail_idx: u16,
    renderer: TextRenderer<'a>,
}

impl<'a> VirtioGpu<'a> {
    /// Discovers the GPU, sets up queue 0, and binds `buffer`
    /// (`width * height * 4` bytes, B8G8R8A8) as scanout 0.
    /// Returns `None` when no GPU is present or the device rejects
    /// the create/attach/scanout commands.
    ///
    /// # Safety
    /// Performs volatile MMIO at the QEMU `virt` virtio-MMIO window;
    /// only call on baremetal targets where that window exists.
    /// `buffer` must outlive the returned value and stay put while
    /// the device can DMA from it.
    pub unsafe fn init(buffer: &'a mut [u8], width: u32, height: u32) -> Option<Self> {
        let base = find_gpu()?;
        // Device reset + feature negotiation (no features accepted).
        write_reg(base, 0x70, 0);
        while read_reg(base, 0x70) != 0 {}
        write_reg(base, 0x70, 1); // ACKNOWLEDGE
        write_reg(base, 0x70, 1 | 2); // DRIVER
        write_reg(base, 0x24, 1); // features page 1
        write_reg(base, 0x20, 0); // driver features high
        write_reg(base, 0x24, 0); // features page 0
        write_reg(base, 0x20, 0); // driver features low
        write_reg(base, 0x70, 1 | 2 | 8); // FEATURES_OK
        if read_reg(base, 0x70) & 8 == 0 {
            return None;
        }
        // Queue 0 setup with a 16-entry ring.
        write_reg(base, 0x30, 0); // QUEUE_SEL
        let queue_max = read_reg(base, 0x34);
        let queue_size = core::cmp::min(queue_max, 16) as u16;
        if queue_size < 2 {
            return None;
        }
        write_reg(base, 0x38, queue_size as u32); // QUEUE_NUM
        let qbase = queue_base() as u64;
        if read_reg(base, 0x04) == 1 {
            // Legacy (version 1) transport.
            write_reg(base, 0x28, 4096); // GUEST_PAGE_SIZE
            write_reg(base, 0x3C, 4096); // QUEUE_ALIGN
            write_reg(base, 0x40, (qbase >> 12) as u32); // QUEUE_PFN
        } else {
            // Modern (version 2) transport.
            write_reg(base, 0x80, qbase as u32);
            write_reg(base, 0x84, (qbase >> 32) as u32);
            write_reg(base, 0x90, (qbase + AVAIL_OFF as u64) as u32);
            write_reg(base, 0x94, ((qbase + AVAIL_OFF as u64) >> 32) as u32);
            write_reg(base, 0xA0, (qbase + USED_OFF as u64) as u32);
            write_reg(base, 0xA4, ((qbase + USED_OFF as u64) >> 32) as u32);
            write_reg(base, 0x44, 1); // QUEUE_READY
        }
        write_reg(base, 0x70, 1 | 2 | 8 | 4); // DRIVER_OK

        let mut gpu = Self {
            base,
            queue_size,
            avail_idx: 0,
            renderer: TextRenderer::new(buffer, width, height),
        };
        let mut resp = Resp { ty: 0, flags: 0 };

        let create = Create2d {
            hdr: ctrl_hdr(0x0101), // RESOURCE_CREATE_2D
            resource_id: RESOURCE_ID,
            format: 1, // B8G8R8A8_UNORM
            width,
            height,
        };
        if gpu.submit(
            &create as *const Create2d as *const u8,
            core::mem::size_of::<Create2d>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        ) != RESP_OK_NODATA
        {
            return None;
        }

        let fb_ptr = gpu.renderer.buffer.as_ptr() as u64;
        let attach = Attach {
            hdr: ctrl_hdr(0x0106), // RESOURCE_ATTACH_BACKING
            resource_id: RESOURCE_ID,
            nr_entries: 1,
            entries: [MemEntry {
                addr: fb_ptr,
                len: gpu.renderer.buffer.len() as u32,
                padding: 0,
            }],
        };
        if gpu.submit(
            &attach as *const Attach as *const u8,
            core::mem::size_of::<Attach>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        ) != RESP_OK_NODATA
        {
            return None;
        }

        let scanout = SetScanout {
            hdr: ctrl_hdr(0x0103), // SET_SCANOUT
            rect: RectCmd {
                x: 0,
                y: 0,
                w: width,
                h: height,
            },
            scanout: 0,
            resource_id: RESOURCE_ID,
        };
        if gpu.submit(
            &scanout as *const SetScanout as *const u8,
            core::mem::size_of::<SetScanout>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        ) != RESP_OK_NODATA
        {
            return None;
        }

        // Present the cleared surface.
        gpu.flush();
        Some(gpu)
    }

    fn submit(&mut self, cmd: *const u8, cmd_len: u32, resp: *mut u8, resp_len: u32) -> u32 {
        let index = self.avail_idx as usize;
        let slot = index % self.queue_size as usize;
        unsafe {
            let qbase = queue_base();
            let descs = qbase.cast::<Desc>();
            (*descs.add(slot)).addr = cmd as u64;
            (*descs.add(slot)).len = cmd_len;
            (*descs.add(slot)).flags = 1; // NEXT
            (*descs.add(slot)).next = (slot as u16 + 1) % self.queue_size;
            let resp_slot = (slot + 1) % self.queue_size as usize;
            (*descs.add(resp_slot)).addr = resp as u64;
            (*descs.add(resp_slot)).len = resp_len;
            (*descs.add(resp_slot)).flags = 2; // WRITE
            (*descs.add(resp_slot)).next = 0;
            let avail = qbase.add(AVAIL_OFF).cast::<Avail>();
            (*avail).ring[slot] = slot as u16;
            core::sync::atomic::fence(Ordering::SeqCst);
            (*avail).idx = self.avail_idx.wrapping_add(1);
            self.avail_idx = self.avail_idx.wrapping_add(1);
            write_reg(self.base, 0x50, 0); // QUEUE_NOTIFY queue 0
            let used = qbase.add(USED_OFF).cast::<Used>();
            while core::ptr::read_volatile(core::ptr::addr_of!((*used).idx)) != self.avail_idx {
                core::hint::spin_loop();
            }
            core::ptr::read_volatile(resp as *const u32)
        }
    }

    /// Transfers and flushes the renderer's dirty rectangle, if any.
    /// Returns whether the device accepted both commands.
    pub fn flush(&mut self) -> bool {
        let Some(rect) = self.renderer.take_dirty() else {
            return true;
        };
        let width = self.renderer.width();
        let mut resp = Resp { ty: 0, flags: 0 };
        let transfer = Transfer {
            hdr: ctrl_hdr(0x0105), // TRANSFER_TO_HOST_2D
            rect: RectCmd {
                x: rect.x,
                y: rect.y,
                w: rect.w,
                h: rect.h,
            },
            offset: ((rect.y * width + rect.x) * 4) as u64,
            resource_id: RESOURCE_ID,
            padding: 0,
        };
        let transferred = self.submit(
            &transfer as *const Transfer as *const u8,
            core::mem::size_of::<Transfer>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        );
        let flush = Flush {
            hdr: ctrl_hdr(0x0104), // RESOURCE_FLUSH
            rect: RectCmd {
                x: rect.x,
                y: rect.y,
                w: rect.w,
                h: rect.h,
            },
            resource_id: RESOURCE_ID,
            padding: 0,
        };
        let flushed = self.submit(
            &flush as *const Flush as *const u8,
            core::mem::size_of::<Flush>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        );
        transferred == RESP_OK_NODATA && flushed == RESP_OK_NODATA
    }

    /// Renders text and presents the changed region.
    pub fn write_text(&mut self, bytes: &[u8]) {
        self.renderer.write(bytes);
        self.flush();
    }

    pub fn renderer(&mut self) -> &mut TextRenderer<'a> {
        &mut self.renderer
    }
}

/// [`ConsoleIO`] over the virtio-GPU framebuffer: output renders to
/// the scanout; input lines are read (with echo) from the PL011 UART
/// on baremetal targets and report EOF elsewhere.
pub struct FrameBufferConsole<'a> {
    gpu: VirtioGpu<'a>,
}

impl<'a> FrameBufferConsole<'a> {
    pub fn new(gpu: VirtioGpu<'a>) -> Self {
        Self { gpu }
    }

    pub fn gpu(&mut self) -> &mut VirtioGpu<'a> {
        &mut self.gpu
    }
}

impl ConsoleIO for FrameBufferConsole<'_> {
    fn write(&mut self, bytes: &[u8]) {
        self.gpu.write_text(bytes);
    }

    fn read_char(&mut self) -> Option<char> {
        #[cfg(target_os = "none")]
        {
            const UART_DR: *const u32 = 0x0900_0000 as *const u32;
            const UART_FR: *const u32 = 0x0900_0018 as *const u32;
            while unsafe { core::ptr::read_volatile(UART_FR) } & 0x10 != 0 {
                core::hint::spin_loop();
            }
            let byte = (unsafe { core::ptr::read_volatile(UART_DR) } & 0xFF) as u8;
            Some(byte as char)
        }
        #[cfg(not(target_os = "none"))]
        {
            None
        }
    }

    fn poll_char(&mut self) -> Option<char> {
        #[cfg(target_os = "none")]
        {
            const UART_DR: *const u32 = 0x0900_0000 as *const u32;
            const UART_FR: *const u32 = 0x0900_0018 as *const u32;
            if unsafe { core::ptr::read_volatile(UART_FR) } & 0x10 != 0 {
                None
            } else {
                let byte = (unsafe { core::ptr::read_volatile(UART_DR) } & 0xFF) as u8;
                Some(byte as char)
            }
        }
        #[cfg(not(target_os = "none"))]
        {
            None
        }
    }

    fn read_line(&mut self) -> Option<String> {
        #[cfg(target_os = "none")]
        {
            const UART_DR: *const u32 = 0x0900_0000 as *const u32;
            const UART_FR: *const u32 = 0x0900_0018 as *const u32;
            let mut line = String::new();
            loop {
                while unsafe { core::ptr::read_volatile(UART_FR) } & 0x10 != 0 {
                    core::hint::spin_loop();
                }
                let byte = (unsafe { core::ptr::read_volatile(UART_DR) } & 0xFF) as u8;
                match byte {
                    b'\n' | b'\r' => {
                        self.gpu.write_text(b"\n");
                        return Some(line);
                    }
                    0x08 | 0x7F => {
                        if line.pop().is_some() {
                            self.gpu.write_text(&[0x7F]);
                        }
                    }
                    0x20..=0x7E => {
                        line.push(byte as char);
                        self.gpu.write_text(&[byte]);
                    }
                    _ => {}
                }
            }
        }
        #[cfg(not(target_os = "none"))]
        {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn pixel(buffer: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let offset = ((y * width + x) * 4) as usize;
        buffer[offset..offset + 4].try_into().unwrap()
    }

    #[test]
    fn draws_glyph_pixels() {
        let mut buffer = vec![0u8; 32 * 16 * 4];
        let mut renderer = TextRenderer::with_scale(&mut buffer, 32, 16, 1);
        renderer.write(b"A");
        // 'A' row 0 is 0x3C (00111100): columns 2..6 set, 0..2 clear.
        assert_eq!(pixel(renderer.buffer, 32, 2, 0), [0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(pixel(renderer.buffer, 32, 5, 0), [0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(pixel(renderer.buffer, 32, 0, 0), [0, 0, 0, 0xFF]);
        assert_eq!(pixel(renderer.buffer, 32, 6, 0), [0, 0, 0, 0xFF]);
    }

    #[test]
    fn newline_advances_row() {
        let mut buffer = vec![0u8; 32 * 16 * 4];
        let mut renderer = TextRenderer::with_scale(&mut buffer, 32, 16, 1);
        renderer.write(b"A\nB");
        // 'B' row 0 (0xFC) starts at y=8, x=0.
        assert_eq!(pixel(renderer.buffer, 32, 0, 8), [0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(pixel(renderer.buffer, 32, 1, 8), [0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn scrolls_when_full() {
        let mut buffer = vec![0u8; 16 * 16 * 4];
        let mut renderer = TextRenderer::with_scale(&mut buffer, 16, 16, 1);
        // Two rows fit; the third line scrolls the first off.
        renderer.write(b"A\nB\nC");
        // Top row now shows 'B' (row0 0xFC), not 'A' (row0 0x3C).
        assert_eq!(pixel(renderer.buffer, 16, 0, 0), [0xFF, 0xFF, 0xFF, 0xFF]);
        // Bottom row shows 'C' (row0 0x3C: col0 clear).
        assert_eq!(pixel(renderer.buffer, 16, 0, 8), [0, 0, 0, 0xFF]);
        assert_eq!(pixel(renderer.buffer, 16, 2, 8), [0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn backspace_overwrites_cell() {
        let mut buffer = vec![0u8; 32 * 16 * 4];
        let mut renderer = TextRenderer::with_scale(&mut buffer, 32, 16, 1);
        renderer.write(b"B");
        renderer.write(&[0x7F]);
        renderer.write(b"C");
        // 'B' row0 col1 was set (0xFC); 'C' row0 col1 is clear (0x3C).
        assert_eq!(pixel(renderer.buffer, 32, 1, 0), [0, 0, 0, 0xFF]);
        assert_eq!(pixel(renderer.buffer, 32, 2, 0), [0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn tracks_dirty_rect() {
        let mut buffer = vec![0u8; 32 * 16 * 4];
        let mut renderer = TextRenderer::with_scale(&mut buffer, 32, 16, 1);
        // Construction clears the surface: full-screen dirty.
        assert_eq!(renderer.take_dirty().unwrap().w, 32);
        assert!(renderer.take_dirty().is_none());
        renderer.write(b"A");
        let dirty = renderer.take_dirty().unwrap();
        assert_eq!(
            dirty,
            Rect {
                x: 0,
                y: 0,
                w: 8,
                h: 8
            }
        );
        assert!(renderer.take_dirty().is_none());
    }
}
