// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
//! The machine screen: the text layer (a small VDU text driver) and the
//! renderer that composes text and graphics into one RGB frame.
//!
//! This is `no_std` + alloc and knows nothing about windows: display
//! consoles (the desktop window today, a Raspberry Pi framebuffer later)
//! only receive finished frames through [`crate::platform::ConsoleIO::present`].
//!
//! The model follows the Python reference (`sophie/screen.py`): a fixed
//! `cols` x `rows` character grid with a cursor, a foreground colour per
//! cell, line wrap at the right edge and scrolling at the bottom. Text is
//! drawn over the graphics layer; a cell only covers the graphics under
//! it where it has a non-zero background colour (`COLOUR 128+n`).

use alloc::vec;
use alloc::vec::Vec;

use crate::font8x8::glyph;

/// The BBC Micro's physical colours, used by every mode of 16 colours
/// or fewer: 0 black, 1 red, 2 green, 3 yellow, 4 blue, 5 magenta,
/// 6 cyan, 7 white. On the BBC Micro 8-15 flash between two colours;
/// SOPHIE shows them steadily in their first colour, so 8-15 look like
/// 0-7 (and the default pen, logical 15, is white).
pub const BBC_COLOURS: [u32; 16] = [
    0x000000, 0xFF0000, 0x00FF00, 0xFFFF00, 0x0000FF, 0xFF00FF, 0x00FFFF, 0xFFFFFF, 0x000000,
    0xFF0000, 0x00FF00, 0xFFFF00, 0x0000FF, 0xFF00FF, 0x00FFFF, 0xFFFFFF,
];

/// The physical colour a logical colour shows by default in a mode of
/// 16 colours or fewer, as on the BBC Micro: 2 colours black/white,
/// 4 colours black/red/yellow/white, 16 colours one-to-one.
pub fn default_physical(logical: u32, ncolours: u32) -> u32 {
    match ncolours {
        2 => [0, 7][(logical & 1) as usize],
        4 => [0, 1, 3, 7][(logical & 3) as usize],
        _ => logical & 15,
    }
}

/// Maps an already palette-resolved colour entry to 0xRRGGBB for a mode
/// with `ncolours` colours. For modes of 16 colours or fewer the entry
/// is a BBC physical colour (0-15); above that it is 3-3-2, 5-6-5 or
/// 8-8-8 RGB, as in the Python reference.
pub fn entry_rgb(entry: u32, ncolours: u32) -> u32 {
    if ncolours > 65536 {
        entry & 0xFF_FFFF
    } else if ncolours > 256 {
        let n = entry & 0xFFFF;
        let r = ((n >> 11) & 31) * 255 / 31;
        let g = ((n >> 5) & 63) * 255 / 63;
        let b = (n & 31) * 255 / 31;
        (r << 16) | (g << 8) | b
    } else if ncolours > 16 {
        let n = entry & 0xFF;
        let r = ((n >> 5) & 7) * 255 / 7;
        let g = ((n >> 2) & 7) * 255 / 7;
        let b = (n & 3) * 255 / 3;
        (r << 16) | (g << 8) | b
    } else {
        BBC_COLOURS[(entry & 15) as usize]
    }
}

/// How many frame pixels one machine pixel covers, `(x, y)`.
///
/// The low-resolution BBC-style modes (height 256 or less) are shown at
/// 640 frame pixels across and double height, so every one of them has
/// the same 5:4 shape on screen, as on the original machine. The wide
/// modes 20 and 21 are doubled vertically; the rest are 1:1.
pub fn frame_scale(width: usize, height: usize) -> (usize, usize) {
    if height <= 256 {
        ((640 / width.max(1)).max(1), 2)
    } else if height <= 512 && width >= 2 * height {
        (1, 2)
    } else {
        (1, 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    ch: u8,
    fg: u32,
    bg: u32,
}

const BLANK: Cell = Cell {
    ch: b' ',
    fg: 0,
    bg: 0,
};

/// The text layer: character grid, cursor and colours, driven by the
/// byte stream the interpreter prints.
#[derive(Clone, Debug)]
pub struct TextScreen {
    cols: usize,
    rows: usize,
    cx: usize,
    cy: usize,
    fg: u32,
    bg: u32,
    default_fg: u32,
    /// The grid, allocated on the first character written: a program
    /// that only prints to a serial line (bare metal) never pays for
    /// it. Empty means all blank.
    cells: Vec<Cell>,
    /// Bytes still owed to a multi-byte control code (17 n, 31 x y).
    pending: Vec<u8>,
    need: usize,
    /// Inside a UTF-8 sequence: continuation bytes are skipped so a
    /// non-ASCII character occupies one cell (drawn as `?`).
    utf8_skip: usize,
    /// Whether characters are stored at all. Only display consoles need
    /// the grid's contents; other consoles (terminal, UART, tests) need
    /// just the cursor for `POS`/`VPOS`, so they skip the grid.
    keep_cells: bool,
    /// Set whenever the grid changes; cleared by the renderer's owner.
    pub dirty: bool,
}

impl TextScreen {
    pub fn new(cols: usize, rows: usize, default_fg: u32) -> Self {
        let mut screen = Self {
            cols: 1,
            rows: 1,
            cx: 0,
            cy: 0,
            fg: default_fg,
            bg: 0,
            default_fg,
            cells: Vec::new(),
            pending: Vec::new(),
            need: 0,
            utf8_skip: 0,
            keep_cells: true,
            dirty: true,
        };
        screen.set_mode(cols, rows, default_fg);
        screen
    }

    /// A text layer that tracks only the cursor (no character grid), for
    /// consoles that do not display frames.
    pub fn cursor_only(cols: usize, rows: usize, default_fg: u32) -> Self {
        let mut screen = Self::new(cols, rows, default_fg);
        screen.keep_cells = false;
        screen
    }

    /// New grid size and default text colour (`MODE`): clears the screen.
    pub fn set_mode(&mut self, cols: usize, rows: usize, default_fg: u32) {
        self.cols = cols.max(1);
        self.rows = rows.max(1);
        self.default_fg = default_fg;
        self.fg = default_fg;
        self.bg = 0;
        self.pending.clear();
        self.need = 0;
        self.utf8_skip = 0;
        self.clear();
    }

    /// `CLS` / VDU 12: blank the grid and home the cursor.
    pub fn clear(&mut self) {
        if self.bg == 0 || !self.keep_cells {
            self.cells = Vec::new();
        } else {
            self.cells = vec![
                Cell {
                    fg: self.fg,
                    bg: self.bg,
                    ..BLANK
                };
                self.cols * self.rows
            ];
        }
        self.cx = 0;
        self.cy = 0;
        self.dirty = true;
    }

    fn ensure_cells(&mut self) {
        if self.cells.is_empty() {
            self.cells = vec![BLANK; self.cols * self.rows];
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Cursor column (`POS`).
    pub fn pos(&self) -> usize {
        self.cx.min(self.cols - 1)
    }

    /// Cursor row (`VPOS`).
    pub fn vpos(&self) -> usize {
        self.cy
    }

    /// The character at a cell (tests and debugging).
    pub fn char_at(&self, col: usize, row: usize) -> u8 {
        self.cells
            .get(row * self.cols + col)
            .map(|cell| cell.ch)
            .unwrap_or(b' ')
    }

    /// One row of text with trailing spaces removed (tests).
    pub fn row_text(&self, row: usize) -> alloc::string::String {
        let mut text: alloc::string::String = (0..self.cols)
            .map(|col| self.char_at(col, row) as char)
            .collect();
        while text.ends_with(' ') {
            text.pop();
        }
        text
    }

    /// Text colour (`COLOUR n`). In modes of 16 colours or fewer,
    /// `COLOUR 128+n` sets the background instead, as on the BBC Micro.
    /// `logical` has already been masked by the caller unless it is a
    /// background request.
    pub fn set_colour(&mut self, n: i64, ncolours: i64) {
        if ncolours <= 16 && n >= 128 {
            self.bg = crate::screen::mask_colour(n - 128, ncolours);
        } else {
            self.fg = crate::screen::mask_colour(n, ncolours);
        }
    }

    /// Restores the mode's default text colours (VDU 20).
    pub fn reset_colours(&mut self) {
        self.fg = self.default_fg;
        self.bg = 0;
    }

    /// Moves the cursor, clamped to the grid (`TAB(x,y)`, VDU 31).
    pub fn tab(&mut self, col: i64, row: i64) {
        self.cx = col.clamp(0, self.cols as i64 - 1) as usize;
        self.cy = row.clamp(0, self.rows as i64 - 1) as usize;
        self.dirty = true;
    }

    fn newline(&mut self) {
        self.cx = 0;
        self.cy += 1;
        if self.cy >= self.rows && self.cells.is_empty() {
            self.cy = self.rows - 1;
        } else if self.cy >= self.rows {
            self.cells.drain(0..self.cols);
            let blank = Cell {
                fg: self.fg,
                bg: self.bg,
                ..BLANK
            };
            self.cells.extend(core::iter::repeat_n(blank, self.cols));
            self.cy = self.rows - 1;
        }
        self.dirty = true;
    }

    fn put(&mut self, ch: u8) {
        if self.cx >= self.cols {
            self.newline();
        }
        if self.keep_cells {
            self.ensure_cells();
            let index = self.cy * self.cols + self.cx;
            self.cells[index] = Cell {
                ch,
                fg: self.fg,
                bg: self.bg,
            };
        }
        self.cx += 1;
        self.dirty = true;
    }

    fn back(&mut self) {
        if self.cx > 0 {
            self.cx = self.cx.min(self.cols) - 1;
        } else if self.cy > 0 {
            self.cy -= 1;
            self.cx = self.cols - 1;
        }
        self.dirty = true;
    }

    fn finish_code(&mut self) {
        let code = self.pending[0];
        match code {
            17 => {
                // The interpreter sends COLOUR as VDU 17 with the colour
                // already resolved; a bare VDU 17 from a program uses the
                // low byte only (the Python reference's behaviour).
                let n = self.pending[1] as u32;
                if n >= 128 {
                    self.bg = n - 128;
                } else {
                    self.fg = n;
                }
            }
            31 => {
                let (col, row) = (self.pending[1] as i64, self.pending[2] as i64);
                self.tab(col, row);
            }
            _ => {}
        }
        self.pending.clear();
    }

    /// Feeds printed bytes through the text driver.
    ///
    /// Control codes: 7 bell (ignored), 8 cursor left, 9 next 10-column
    /// zone, 10 newline, 11 cursor up, 12 clear, 13 carriage return,
    /// 17 n colour, 30 home, 31 x y move cursor, 127 delete. Other codes
    /// below 32 are ignored.
    pub fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if self.need > 0 {
                self.pending.push(byte);
                self.need -= 1;
                if self.need == 0 {
                    self.finish_code();
                }
                continue;
            }
            if self.utf8_skip > 0 && (0x80..0xC0).contains(&byte) {
                self.utf8_skip -= 1;
                continue;
            }
            self.utf8_skip = 0;
            match byte {
                7 => {}
                8 => self.back(),
                9 => {
                    let target = (self.cx / 10 + 1) * 10;
                    self.cx = target.min(self.cols - 1);
                    self.dirty = true;
                }
                10 => self.newline(),
                11 => {
                    self.cy = self.cy.saturating_sub(1);
                    self.dirty = true;
                }
                12 => self.clear(),
                13 => {
                    self.cx = 0;
                    self.dirty = true;
                }
                17 => {
                    self.pending.push(17);
                    self.need = 1;
                }
                30 => self.tab(0, 0),
                31 => {
                    self.pending.push(31);
                    self.need = 2;
                }
                127 => {
                    self.back();
                    self.put(b' ');
                    self.back();
                }
                0..=31 => {}
                32..=126 => self.put(byte),
                0xC0..=0xFF => {
                    self.utf8_skip = match byte {
                        0xC0..=0xDF => 1,
                        0xE0..=0xEF => 2,
                        _ => 3,
                    };
                    self.put(b'?');
                }
                _ => self.put(b'?'),
            }
        }
    }
}

/// The mode mask applied to colour numbers (`fg_index` in the reference).
pub fn mask_colour(n: i64, ncolours: i64) -> u32 {
    let n = n.max(0);
    let v = if ncolours <= 2 {
        n & 1
    } else if ncolours == 4 {
        n & 3
    } else if ncolours <= 16 {
        n & 15
    } else {
        n & (ncolours - 1)
    };
    v as u32
}

/// What the renderer needs from the graphics layer.
pub struct GraphicsView<'a> {
    /// Machine width and height in pixels.
    pub width: usize,
    pub height: usize,
    /// Logical colour per machine pixel, row-major, bottom row FIRST
    /// (machine coordinates have a bottom-left origin).
    pub pixels: &'a [u32],
    /// Maps a logical colour to 0xRRGGBB (palette included).
    pub rgb: &'a dyn Fn(u32) -> u32,
}

/// Composes graphics, text and (optionally) the cursor into `frame`.
/// Returns the frame size `(width, height)`; `frame` is resized to fit.
pub fn render(
    graphics: &GraphicsView,
    text: &TextScreen,
    cursor: bool,
    frame: &mut Vec<u32>,
) -> (usize, usize) {
    let (xs, ys) = frame_scale(graphics.width, graphics.height);
    let fw = graphics.width * xs;
    let fh = graphics.height * ys;
    frame.resize(fw * fh, 0);

    // Graphics layer (an empty pixel slice means nothing drawn yet).
    // Colour lookups are cached per run of equal pixels, which is most
    // of any real picture.
    if graphics.pixels.is_empty() {
        frame.fill((graphics.rgb)(0));
    }
    let mut last_logical = u32::MAX;
    let mut last_rgb = 0u32;
    let drawn_rows = if graphics.pixels.is_empty() {
        0
    } else {
        graphics.height
    };
    for my in 0..drawn_rows {
        let row = &graphics.pixels[my * graphics.width..(my + 1) * graphics.width];
        let fy0 = (graphics.height - 1 - my) * ys;
        let line_start = fy0 * fw;
        for (mx, &logical) in row.iter().enumerate() {
            if logical != last_logical {
                last_logical = logical;
                last_rgb = (graphics.rgb)(logical);
            }
            let start = line_start + mx * xs;
            frame[start..start + xs].fill(last_rgb);
        }
        for dy in 1..ys {
            frame.copy_within(line_start..line_start + fw, line_start + dy * fw);
        }
    }

    // Text layer.
    let cell_w = fw / text.cols;
    let cell_h = fh / text.rows;
    let gx = (cell_w / 8).max(1);
    let gy = (cell_h / 8).max(1);
    let text_rows = if text.cells.is_empty() { 0 } else { text.rows };
    for row in 0..text_rows {
        for col in 0..text.cols {
            let cell = text.cells[row * text.cols + col];
            if cell.ch == b' ' && cell.bg == 0 {
                continue;
            }
            let (x0, y0) = (col * cell_w, row * cell_h);
            if cell.bg != 0 {
                let bg = (graphics.rgb)(cell.bg);
                for y in y0..(y0 + cell_h).min(fh) {
                    frame[y * fw + x0..y * fw + (x0 + cell_w).min(fw)].fill(bg);
                }
            }
            if cell.ch == b' ' {
                continue;
            }
            let fg = (graphics.rgb)(cell.fg);
            for (gyi, bits) in glyph(cell.ch).iter().enumerate() {
                if *bits == 0 {
                    continue;
                }
                for gxi in 0..8 {
                    if bits & (1 << gxi) == 0 {
                        continue;
                    }
                    for dy in 0..gy {
                        let y = y0 + gyi * gy + dy;
                        if y >= fh {
                            continue;
                        }
                        let x = x0 + gxi * gx;
                        let end = (x + gx).min(fw);
                        if x < end {
                            frame[y * fw + x..y * fw + end].fill(fg);
                        }
                    }
                }
            }
        }
    }

    // Cursor: an underline in the text colour at the cursor cell.
    if cursor {
        let (col, row) = (text.pos(), text.vpos());
        let x0 = col * cell_w;
        let colour = (graphics.rgb)(text.fg).max(0x808080);
        let thick = gy.max(1);
        let y_end = (row * cell_h + 8 * gy).min(fh);
        for y in y_end.saturating_sub(thick)..y_end {
            frame[y * fw + x0..y * fw + (x0 + 8 * gx).min(fw)].fill(colour);
        }
    }
    (fw, fh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_scrolls_and_moves() {
        let mut t = TextScreen::new(4, 2, 7);
        t.write(b"abcdef");
        assert_eq!(t.row_text(0), "abcd");
        assert_eq!(t.row_text(1), "ef");
        t.write(b"\nxy");
        // Third line scrolled the first away.
        assert_eq!(t.row_text(0), "ef");
        assert_eq!(t.row_text(1), "xy");
        t.write(&[31, 1, 0, b'Q']);
        assert_eq!(t.row_text(0), "eQ");
        t.write(&[12]);
        assert_eq!((t.pos(), t.vpos()), (0, 0));
        assert_eq!(t.row_text(0), "");
    }

    #[test]
    fn utf8_takes_one_cell() {
        let mut t = TextScreen::new(10, 1, 7);
        t.write("a£b".as_bytes());
        assert_eq!(t.row_text(0), "a?b");
    }

    #[test]
    fn renders_text_over_graphics() {
        let pixels = vec![0u32; 640 * 256];
        let rgb = |v: u32| entry_rgb(default_physical(v, 2), 2);
        let view = GraphicsView {
            width: 640,
            height: 256,
            pixels: &pixels,
            rgb: &rgb,
        };
        let mut text = TextScreen::new(80, 32, 1);
        text.write(b"A");
        let mut frame = Vec::new();
        let (w, h) = render(&view, &text, false, &mut frame);
        assert_eq!((w, h), (640, 512));
        // 'A' row 1 is 0x1E: pixels 1..4 set, scaled 2x vertically.
        assert_eq!(frame[2 * w + 1], 0xFFFFFF);
        assert_eq!(frame[2 * w], 0);
        assert_eq!(frame[3 * w + 1], 0xFFFFFF);
    }
}
