// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
#[cfg(feature = "std")]
use std::collections::VecDeque;
#[cfg(feature = "std")]
use std::fs::{File, OpenOptions};
#[cfg(feature = "std")]
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};

use alloc::collections::BTreeMap;
#[cfg(not(feature = "std"))]
use alloc::{
    boxed::Box,
    collections::{BTreeSet, VecDeque},
    format,
    rc::Rc,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::cell::RefCell;
#[cfg(feature = "std")]
use std::{collections::BTreeSet, rc::Rc};

/// Ordered map used for all runtime tables (std HashMap is unavailable in
/// no_std builds; lookup-only access patterns make ordering unobservable).
type HashMap<K, V> = BTreeMap<K, V>;
type HashSet<K> = BTreeSet<K>;

use crate::ast::{BinOp, CaseTest, EventHandler, Expr, PrintItem, PrintSep, ScreenOp, Stmt, UnOp};
use crate::cpu::{
    assemble_6502, assemble_8086, assemble_arm, assemble_z80, Arm, Cpu, Mos6502, X86, Z80,
};
use crate::error::{BasicError, Result};
use crate::parser::{parse_expression, Line, Program};
use crate::platform::{ConsoleIO, FileError, FileIO};
use crate::value::{compare, format_number, format_number_at, ObjData, Value};

#[derive(Debug, Clone)]
struct Array {
    sizes: Vec<usize>,
    data: Vec<Value>,
}

impl Array {
    fn new(dims: &[usize], string: bool) -> Self {
        let sizes: Vec<usize> = dims.iter().map(|n| n + 1).collect();
        let len = sizes.iter().product::<usize>().max(1);
        let default = if string {
            Value::Str(String::new())
        } else {
            Value::Num(0.0)
        };
        Self {
            sizes,
            data: vec![default; len],
        }
    }

    fn offset(&self, indices: &[usize]) -> Result<usize> {
        if indices.len() != self.sizes.len() {
            return Err(BasicError::new("Bad subscript"));
        }
        let mut offset = 0usize;
        for (index, size) in indices.iter().zip(self.sizes.iter()) {
            if *index >= *size {
                return Err(BasicError::new("Bad subscript"));
            }
            offset = offset * *size + *index;
        }
        Ok(offset)
    }

    fn get(&self, indices: &[usize]) -> Result<Value> {
        Ok(self.data[self.offset(indices)?].clone())
    }

    fn set(&mut self, indices: &[usize], value: Value) -> Result<()> {
        let offset = self.offset(indices)?;
        self.data[offset] = value;
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct FunctionDef {
    start: usize,
    start_stmt: usize,
    end: usize,
    params: Rc<Vec<Rc<str>>>,
    ret_params: Vec<String>,
    is_fn: bool,
    inline: Option<Expr>,
    inline_stmts: Vec<Stmt>,
}

/// A method (SUB/FUNCTION, property GET, or property SET) inside a
/// CLASS body: a statement span (start_line,start_stmt)..
/// (end_line,end_stmt) in the program, terminator excluded.
#[derive(Debug, Clone)]
struct MethodDef {
    params: Rc<Vec<Rc<str>>>,
    is_fn: bool,
    start_line: usize,
    start_stmt: usize,
    end_line: usize,
    end_stmt: usize,
}

/// A scanned CLASS definition (mirrors the original's class table).
#[derive(Debug, Clone)]
struct ClassDef {
    parent: Option<String>,
    implements: Vec<String>,
    /// Field defaults by uppercase name.
    fields: HashMap<String, Value>,
    private: HashSet<String>,
    public: HashSet<String>,
    props: HashSet<String>,
    methods: HashMap<String, MethodDef>,
}

impl ClassDef {
    fn new(parent: Option<String>, implements: Vec<String>) -> Self {
        Self {
            parent,
            implements,
            fields: HashMap::new(),
            private: HashSet::new(),
            public: HashSet::new(),
            props: HashSet::new(),
            methods: HashMap::new(),
        }
    }
}

/// The default nested-call depth cap (`No room` beyond it): safe on
/// small stacks (bare metal, default threads). The desktop CLI raises it.
pub const DEFAULT_CALL_DEPTH: usize = 512;

/// Screen-model graphics state (mirrors the original Screen pixel
/// model: logical colour indices per machine pixel, bottom-left origin).
///
/// On-screen pixels live in a dense array so a display can render the
/// whole screen quickly; pixels plotted outside the screen are kept in a
/// small sparse map so `POINT` reads them back exactly as before. The
/// dense array is only allocated on the first on-screen plot, so
/// text-only programs on small boards (bare metal) pay nothing for it.
#[derive(Debug, Clone)]
struct GfxState {
    width: i64,
    height: i64,
    ncolours: i64,
    text_cols: i64,
    text_rows: i64,
    gx: i64,
    gy: i64,
    origin_x: i64,
    origin_y: i64,
    gcol_v: i64,
    gcol_mode: i64,
    pixels: Vec<u32>,
    offscreen: HashMap<(i64, i64), i64>,
    visited: Vec<(i64, i64)>,
    palette: HashMap<i64, i64>,
    /// `VDU 19,l,16,r,g,b`: logical colours set to an exact RGB colour
    /// (modes of 16 colours or fewer).
    palette_rgb: HashMap<i64, u32>,
    /// Set whenever the picture changes (read by display consoles).
    dirty: bool,
}

/// (width, height, ncolours, text columns, text rows) per MODE, as in
/// the original modes table (`sophie/modes.py`).
fn mode_dims(mode: i64) -> Option<(i64, i64, i64, i64, i64)> {
    Some(match mode {
        0 => (640, 256, 2, 80, 32),
        1 => (320, 256, 4, 40, 32),
        2 => (160, 256, 16, 20, 32),
        3 => (160, 256, 2, 40, 25),
        4 => (320, 256, 2, 40, 32),
        5 => (160, 256, 4, 20, 32),
        6 => (320, 200, 2, 40, 25),
        20 => (960, 384, 16, 120, 48),
        21 => (1280, 512, 16, 160, 64),
        22 => (640, 512, 256, 80, 48),
        23 => (960, 720, 256, 120, 60),
        24 => (640, 512, 65536, 80, 64),
        25 => (960, 720, 65536, 120, 90),
        26 => (1024, 768, 65536, 128, 96),
        27 => (640, 512, 16777216, 80, 64),
        28 => (960, 720, 16777216, 120, 90),
        29 => (1024, 768, 16777216, 128, 96),
        _ => return None,
    })
}

fn fg_index(n: i64, ncolours: i64) -> i64 {
    let n = n.max(0);
    if ncolours <= 2 {
        if n & 1 != 0 {
            1
        } else {
            0
        }
    } else if ncolours == 4 {
        n & 3
    } else if ncolours <= 16 {
        n & 15
    } else {
        n & (ncolours - 1)
    }
}

impl GfxState {
    fn new() -> Self {
        let mut gfx = Self {
            width: 640,
            height: 256,
            ncolours: 2,
            text_cols: 80,
            text_rows: 32,
            gx: 0,
            gy: 0,
            origin_x: 0,
            origin_y: 0,
            gcol_v: 0,
            gcol_mode: 0,
            pixels: Vec::new(),
            offscreen: HashMap::new(),
            visited: Vec::new(),
            palette: HashMap::new(),
            palette_rgb: HashMap::new(),
            dirty: true,
        };
        gfx.reset_pen();
        gfx
    }

    /// The default (white) pen for the current mode: also the default
    /// text colour.
    fn default_pen(&self) -> i64 {
        let pen = if self.ncolours <= 16 {
            15
        } else {
            self.ncolours - 1
        };
        fg_index(pen, self.ncolours)
    }

    fn clear_pixels(&mut self) {
        self.pixels = Vec::new();
        self.offscreen.clear();
        self.dirty = true;
    }

    fn get(&self, x: i64, y: i64) -> i64 {
        if 0 <= x && x < self.width && 0 <= y && y < self.height {
            self.pixels
                .get((y * self.width + x) as usize)
                .map_or(0, |&v| v as i64)
        } else {
            self.offscreen.get(&(x, y)).copied().unwrap_or(0)
        }
    }

    fn set(&mut self, x: i64, y: i64, v: i64) {
        if 0 <= x && x < self.width && 0 <= y && y < self.height {
            if self.pixels.is_empty() {
                self.pixels = vec![0; (self.width * self.height) as usize];
            }
            self.pixels[(y * self.width + x) as usize] = v as u32;
            self.dirty = true;
        } else {
            self.offscreen.insert((x, y), v);
        }
    }

    /// Logical colour to 0xRRGGBB through the palette. Modes of 16
    /// colours or fewer use the BBC Micro's physical colours and default
    /// palettes (`VDU 19` remaps them); wider modes use their RGB
    /// encodings, as in the Python reference.
    fn rgb(&self, logical: u32) -> u32 {
        let ncolours = self.ncolours as u32;
        let mask = ncolours - 1;
        let idx = logical & mask;
        if ncolours <= 16 {
            if let Some(&rgb) = self.palette_rgb.get(&(idx as i64)) {
                return rgb;
            }
            let physical = match self.palette.get(&(idx as i64)) {
                Some(&physical) => physical as u32 & 15,
                None => crate::screen::default_physical(idx, ncolours),
            };
            return crate::screen::BBC_COLOURS[physical as usize];
        }
        let entry = match self.palette.get(&(idx as i64)) {
            Some(&physical) => physical as u32 & mask,
            None => idx,
        };
        crate::screen::entry_rgb(entry, ncolours)
    }

    fn reset_pen(&mut self) {
        // Graphics pen starts white: logical 15 in the 2/4/16-colour
        // ranges, top index in the wider ranges.
        self.gcol_v = self.default_pen();
        self.gcol_mode = 0;
    }

    fn set_mode(&mut self, mode: i64) -> Result<()> {
        let Some((width, height, ncolours, cols, rows)) = mode_dims(mode) else {
            return Err(BasicError::new("Bad mode"));
        };
        self.width = width;
        self.height = height;
        self.ncolours = ncolours;
        self.text_cols = cols;
        self.text_rows = rows;
        self.gx = 0;
        self.gy = 0;
        self.origin_x = 0;
        self.origin_y = 0;
        self.reset_pen();
        self.visited.clear();
        self.pixels = Vec::new();
        self.offscreen.clear();
        self.palette.clear();
        self.palette_rgb.clear();
        self.dirty = true;
        Ok(())
    }

    fn plot_pixel(&mut self, x: i64, y: i64) {
        let old = self.get(x, y);
        let new = self.gcol_v;
        let v = match self.gcol_mode {
            1 => old | new,
            2 => old & new,
            3 => old ^ new,
            4 => (self.ncolours - 1) ^ old,
            _ => new,
        };
        self.set(x, y, v);
    }

    fn move_to(&mut self, x: i64, y: i64) {
        self.gx = x;
        self.gy = y;
        self.visited.push((x, y));
    }

    fn draw_to(&mut self, x: i64, y: i64, style: i64) {
        let (mut x0, mut y0) = (self.gx, self.gy);
        let dx = (x - x0).abs();
        let sx: i64 = if x0 < x { 1 } else { -1 };
        let dy = -(y - y0).abs();
        let sy: i64 = if y0 < y { 1 } else { -1 };
        let mut err = dx + dy;
        let mut n: i64 = 0;
        loop {
            let plotted = match style {
                1 => n % 2 == 0,
                2 => (n / 4) % 2 == 0,
                _ => true,
            };
            if plotted {
                self.plot_pixel(x0, y0);
            }
            if x0 == x && y0 == y {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
            n += 1;
        }
        self.gx = x;
        self.gy = y;
        self.visited.push((x, y));
    }

    fn point(&self, x: i64, y: i64) -> i64 {
        self.get(x, y)
    }

    fn fill(&mut self, x: i64, y: i64) {
        let new = self.gcol_v;
        let start = self.point(x, y);
        if start == new {
            return;
        }
        let (w, h) = (self.width, self.height);
        let mut stack = vec![(x, y)];
        let mut seen: HashSet<(i64, i64)> = HashSet::new();
        while let Some((cx, cy)) = stack.pop() {
            if seen.contains(&(cx, cy)) || !(0 <= cx && cx < w && 0 <= cy && cy < h) {
                continue;
            }
            if self.point(cx, cy) != start {
                continue;
            }
            seen.insert((cx, cy));
            self.plot_pixel(cx, cy);
            stack.push((cx + 1, cy));
            stack.push((cx - 1, cy));
            stack.push((cx, cy + 1));
            stack.push((cx, cy - 1));
        }
    }

    fn fill_rect(&mut self, x: i64, y: i64, w: i64, h: i64) {
        let (mut x, mut y, mut w, mut h) = (x, y, w, h);
        if w < 0 {
            x += w;
            w = -w;
        }
        if h < 0 {
            y += h;
            h = -h;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for yy in y0..y1 {
            for xx in x0..x1 {
                if self.gcol_mode == 0 {
                    let colour = self.gcol_v;
                    self.set(xx, yy, colour);
                } else {
                    self.plot_pixel(xx, yy);
                }
            }
        }
    }

    fn triangle(&mut self, a: (i64, i64), b: (i64, i64), c: (i64, i64)) {
        let (x0, y0) = a;
        let (x1, y1) = b;
        let (x2, y2) = c;
        let minx = x0.min(x1).min(x2).max(0);
        let maxx = x0.max(x1).max(x2).min(self.width - 1);
        let miny = y0.min(y1).min(y2).max(0);
        let maxy = y0.max(y1).max(y2).min(self.height - 1);
        let cross = |ax: i64, ay: i64, bx: i64, by: i64, px: i64, py: i64| -> i64 {
            (bx - ax) * (py - ay) - (by - ay) * (px - ax)
        };
        for y in miny..=maxy {
            for x in minx..=maxx {
                let c0 = cross(x0, y0, x1, y1, x, y);
                let c1 = cross(x1, y1, x2, y2, x, y);
                let c2 = cross(x2, y2, x0, y0, x, y);
                if (c0 >= 0 && c1 >= 0 && c2 >= 0) || (c0 <= 0 && c1 <= 0 && c2 <= 0) {
                    self.plot_pixel(x, y);
                }
            }
        }
    }
}

/// Loop-exit kinds. The common cases are unit variants so the
/// per-iteration NEXT flow allocates nothing (this used to be a
/// String constructed on every loop iteration).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ExitKind {
    Next,
    For,
    While,
    Repeat,
    Proc,
    Fn,
    /// Internal: a false inline IF with no ELSE of its own jumps
    /// to the first ELSE on the line (BBC rule), signalled to the
    /// enclosing IF whose else_body it belongs to.
    Else,
    Other(String),
}

impl ExitKind {
    fn from_name(name: &str) -> Self {
        match name {
            "NEXT" => ExitKind::Next,
            "FOR" => ExitKind::For,
            "WHILE" => ExitKind::While,
            "REPEAT" => ExitKind::Repeat,
            "ELSE" => ExitKind::Else,
            "PROC" | "PROC/FN" => ExitKind::Proc,
            "FN" => ExitKind::Fn,
            _ => ExitKind::Other(name.to_string()),
        }
    }

    fn as_str(&self) -> &str {
        match self {
            ExitKind::Next => "NEXT",
            ExitKind::For => "FOR",
            ExitKind::While => "WHILE",
            ExitKind::Repeat => "REPEAT",
            ExitKind::Else => "ELSE",
            ExitKind::Proc => "PROC",
            ExitKind::Fn => "FN",
            ExitKind::Other(name) => name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Flow {
    Next,
    Goto(u32),
    /// Resume at (line index, statement index) - used by loop tails
    /// so statements after NEXT/ENDWHILE/UNTIL on the same line run.
    JumpTo(usize, usize),
    Return,
    Exit(ExitKind),
    End,
}

#[cfg(feature = "std")]
enum FileChannel {
    Read(BufReader<File>),
    Write(File),
}

/// Hosted `std` implementation of the platform file boundary.
#[cfg(feature = "std")]
struct StdFiles {
    files: HashMap<u32, FileChannel>,
    next: u32,
}

#[cfg(feature = "std")]
impl StdFiles {
    fn new() -> Self {
        Self {
            files: HashMap::new(),
            next: 1,
        }
    }

    fn take_id(&mut self) -> u32 {
        let id = self.next;
        self.next += 1;
        id
    }
}

#[cfg(feature = "std")]
#[cfg(feature = "std")]
fn read_one_byte<R: Read>(reader: &mut R) -> std::result::Result<Option<u8>, FileError> {
    let mut buf = [0u8; 1];
    match reader.read(&mut buf) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(buf[0])),
        Err(_) => Err(FileError::Io),
    }
}

#[cfg(feature = "std")]
fn read_line_from<R: Read>(reader: &mut R) -> std::result::Result<Option<String>, FileError> {
    let mut line = String::new();
    let mut buf = [0u8; 1];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => {
                return if line.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(line))
                }
            }
            Ok(_) => {
                line.push(buf[0] as char);
                if buf[0] == b'\n' {
                    return Ok(Some(line));
                }
            }
            Err(_) => return Err(FileError::Io),
        }
    }
}

#[cfg(feature = "std")]
impl FileIO for StdFiles {
    fn open_read(&mut self, path: &str) -> Option<u32> {
        let id = self.take_id();
        let file = File::open(path).ok()?;
        self.files
            .insert(id, FileChannel::Read(BufReader::new(file)));
        Some(id)
    }

    fn open_write(&mut self, path: &str) -> Option<u32> {
        let id = self.take_id();
        // w+b semantics: readable after seeking, like the original.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .ok()?;
        self.files.insert(id, FileChannel::Write(file));
        Some(id)
    }

    fn open_update(&mut self, path: &str) -> Option<u32> {
        let id = self.take_id();
        let file = OpenOptions::new().read(true).write(true).open(path).ok()?;
        self.files.insert(id, FileChannel::Write(file));
        Some(id)
    }

    fn write(&mut self, handle: u32, bytes: &[u8]) -> std::result::Result<(), FileError> {
        match self.files.get_mut(&handle) {
            Some(FileChannel::Write(file)) => file.write_all(bytes).map_err(|_| FileError::Io),
            Some(FileChannel::Read(_)) => Err(FileError::AccessDenied),
            _ => Err(FileError::BadHandle),
        }
    }

    fn read_line(&mut self, handle: u32) -> std::result::Result<Option<String>, FileError> {
        match self.files.get_mut(&handle) {
            Some(FileChannel::Read(file)) => {
                let mut line = String::new();
                match file.read_line(&mut line) {
                    Ok(0) => Ok(None),
                    Ok(_) => Ok(Some(line)),
                    Err(_) => Err(FileError::Io),
                }
            }
            Some(FileChannel::Write(file)) => read_line_from(file),
            _ => Err(FileError::BadHandle),
        }
    }

    fn is_eof(&mut self, handle: u32) -> bool {
        match self.files.get_mut(&handle) {
            Some(FileChannel::Read(file)) => file.fill_buf().map(|b| b.is_empty()).unwrap_or(false),
            _ => false,
        }
    }

    fn tell(&mut self, handle: u32) -> std::result::Result<i64, FileError> {
        match self.files.get_mut(&handle) {
            Some(FileChannel::Read(file)) => file
                .stream_position()
                .map(|p| p as i64)
                .map_err(|_| FileError::Io),
            Some(FileChannel::Write(file)) => file
                .stream_position()
                .map(|p| p as i64)
                .map_err(|_| FileError::Io),
            None => Err(FileError::BadHandle),
        }
    }

    fn seek(&mut self, handle: u32, pos: i64) -> std::result::Result<(), FileError> {
        if pos < 0 {
            return Err(FileError::Io);
        }
        match self.files.get_mut(&handle) {
            Some(FileChannel::Read(file)) => file
                .seek(SeekFrom::Start(pos as u64))
                .map(|_| ())
                .map_err(|_| FileError::Io),
            Some(FileChannel::Write(file)) => file
                .seek(SeekFrom::Start(pos as u64))
                .map(|_| ())
                .map_err(|_| FileError::Io),
            None => Err(FileError::BadHandle),
        }
    }

    fn read_byte(&mut self, handle: u32) -> std::result::Result<Option<u8>, FileError> {
        match self.files.get_mut(&handle) {
            Some(FileChannel::Read(file)) => read_one_byte(file),
            Some(FileChannel::Write(file)) => read_one_byte(file),
            _ => Err(FileError::BadHandle),
        }
    }

    fn write_byte(&mut self, handle: u32, byte: u8) -> std::result::Result<(), FileError> {
        match self.files.get_mut(&handle) {
            Some(FileChannel::Write(file)) => file.write_all(&[byte]).map_err(|_| FileError::Io),
            _ => Err(FileError::BadHandle),
        }
    }

    fn file_len(&mut self, handle: u32) -> std::result::Result<i64, FileError> {
        let pos = self.tell(handle)?;
        let len = match self.files.get_mut(&handle) {
            Some(FileChannel::Read(file)) => file
                .seek(SeekFrom::End(0))
                .map(|p| p as i64)
                .map_err(|_| FileError::Io),
            Some(FileChannel::Write(file)) => file
                .seek(SeekFrom::End(0))
                .map(|p| p as i64)
                .map_err(|_| FileError::Io),
            None => return Err(FileError::BadHandle),
        }?;
        self.seek(handle, pos)?;
        Ok(len)
    }

    fn close(&mut self, handle: u32) -> bool {
        self.files.remove(&handle).is_some()
    }

    fn close_all(&mut self) {
        self.files.clear();
    }
}

#[cfg(not(feature = "std"))]
struct NullFiles;

#[cfg(not(feature = "std"))]
impl FileIO for NullFiles {
    fn open_read(&mut self, _path: &str) -> Option<u32> {
        None
    }
    fn open_write(&mut self, _path: &str) -> Option<u32> {
        None
    }
    fn open_update(&mut self, _path: &str) -> Option<u32> {
        None
    }
    fn write(&mut self, _handle: u32, _bytes: &[u8]) -> core::result::Result<(), FileError> {
        Err(FileError::BadHandle)
    }
    fn read_line(&mut self, _handle: u32) -> core::result::Result<Option<String>, FileError> {
        Err(FileError::BadHandle)
    }
    fn close(&mut self, _handle: u32) -> bool {
        false
    }
    fn close_all(&mut self) {}
}

#[cfg(feature = "std")]
fn default_files() -> Box<dyn FileIO> {
    Box::new(StdFiles::new())
}

#[cfg(not(feature = "std"))]
fn default_files() -> Box<dyn FileIO> {
    Box::new(NullFiles)
}

#[cfg(feature = "std")]
fn trunc_f64(x: f64) -> f64 {
    x.trunc()
}

#[cfg(not(feature = "std"))]
fn trunc_f64(x: f64) -> f64 {
    x as i64 as f64
}

#[cfg(feature = "std")]
fn floor_f64(x: f64) -> f64 {
    x.floor()
}

#[cfg(not(feature = "std"))]
fn floor_f64(x: f64) -> f64 {
    let t = trunc_f64(x);
    if x < 0.0 && t != x {
        t - 1.0
    } else {
        t
    }
}

#[cfg(feature = "std")]
fn pow_f64(base: f64, exponent: f64) -> f64 {
    base.powf(exponent)
}

#[cfg(not(feature = "std"))]
fn pow_f64(base: f64, exponent: f64) -> f64 {
    // Integer exponents by repeated multiplication; fractional exponents
    // have no core implementation and yield NaN without std.
    let e = exponent as i64;
    if e as f64 != exponent || e.abs() > 10000 {
        return f64::NAN;
    }
    let mut result = 1.0f64;
    let mut factor = base;
    let mut count = e.unsigned_abs();
    while count > 0 {
        if count & 1 == 1 {
            result *= factor;
        }
        factor *= factor;
        count >>= 1;
    }
    if e < 0 {
        1.0 / result
    } else {
        result
    }
}

#[cfg(feature = "std")]
fn sqrt_f64(x: f64) -> f64 {
    x.sqrt()
}

#[cfg(not(feature = "std"))]
fn sqrt_f64(x: f64) -> f64 {
    if x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return 0.0;
    }
    let exponent = ((x.to_bits() >> 52) & 0x7FF) as i64 - 1023;
    let mut guess = f64::from_bits((((exponent / 2 + 1023) as u64) & 0x7FF) << 52);
    for _ in 0..16 {
        guess = (guess + x / guess) * 0.5;
    }
    guess
}

#[cfg(feature = "std")]
fn float_sin(x: f64) -> f64 {
    x.sin()
}
#[cfg(feature = "std")]
fn float_cos(x: f64) -> f64 {
    x.cos()
}
#[cfg(feature = "std")]
fn float_tan(x: f64) -> f64 {
    x.tan()
}
#[cfg(feature = "std")]
fn float_atan(x: f64) -> f64 {
    x.atan()
}
#[cfg(feature = "std")]
fn float_asin(x: f64) -> f64 {
    x.asin()
}
#[cfg(feature = "std")]
fn float_acos(x: f64) -> f64 {
    x.acos()
}
#[cfg(feature = "std")]
fn float_exp(x: f64) -> f64 {
    x.exp()
}
#[cfg(feature = "std")]
fn float_ln(x: f64) -> f64 {
    x.ln()
}
#[cfg(feature = "std")]
fn float_log10(x: f64) -> f64 {
    x.log10()
}

/// Error-free product split (Dekker): returns (p, e) with
/// p + e == a * b exactly (under round-to-nearest, no overflow).
fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    let ca = 134217729.0 * a;
    let ah = ca - (ca - a);
    let al = a - ah;
    let cb = 134217729.0 * b;
    let bh = cb - (cb - b);
    let bl = b - bh;
    let e = ((ah * bh - p) + ah * bl + al * bh) + al * bl;
    (p, e)
}

fn split_hi(value: f64) -> (f64, f64) {
    let hi = f64::from_bits(value.to_bits() & !0xFFFF_FFFFu64);
    (hi, value - hi)
}

fn round_half_away(x: f64) -> f64 {
    trunc_f64(if x >= 0.0 { x + 0.5 } else { x - 0.5 })
}

#[allow(dead_code)]
fn sin_poly(r: f64) -> f64 {
    let r2 = r * r;
    let mut term = r;
    let mut sum = r;
    for i in 1..=8 {
        term *= -r2 / ((2 * i * (2 * i + 1)) as f64);
        sum += term;
    }
    sum
}

#[allow(dead_code)]
fn cos_poly(r: f64) -> f64 {
    let r2 = r * r;
    let mut term = 1.0f64;
    let mut sum = 1.0f64;
    for i in 1..=8 {
        term *= -r2 / (((2 * i - 1) * (2 * i)) as f64);
        sum += term;
    }
    sum
}

fn approx_sin_cos(x: f64) -> (f64, f64) {
    // Reduce modulo pi/2 with a three-way split of the *real* pi/2
    // (33-bit chunks; splitting the f64 pi/2 loses the remainder at
    // multiples of pi/2 and drifts ~6e-17 per turn, which is ~4e-7
    // at x=1e10). FMA reduction keeps each residual step to one
    // rounding. Then pick the quadrant polynomial.
    let p1 = 1.5707963267341256f64;
    let p2 = 6.077100506303966e-11f64;
    let p3 = 2.0222662487959506e-21f64;
    let turns = round_half_away(x * core::f64::consts::FRAC_2_PI);
    // Dekker two-product compensated subtraction (no FMA needed,
    // so this works in core/no_std too): each exact product
    // turns*pi is split into (p, e) and subtracted in two steps.
    let (pa, ea) = two_prod(turns, p1);
    let mut r = x - pa;
    r -= ea;
    let (pb, eb) = two_prod(turns, p2);
    r -= pb;
    r -= eb;
    let (pc, ec) = two_prod(turns, p3);
    r -= pc;
    r -= ec;
    let quadrant = ((turns as i64) % 4 + 4) % 4;
    let (s, c) = (sin_poly(r), cos_poly(r));
    match quadrant {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

#[allow(dead_code)]
fn approx_sin(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    approx_sin_cos(x).0
}

#[allow(dead_code)]
fn approx_cos(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    approx_sin_cos(x).1
}

#[allow(dead_code)]
fn approx_tan(x: f64) -> f64 {
    let (s, c) = approx_sin_cos(x);
    s / c
}

#[allow(dead_code)]
fn approx_atan(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if !x.is_finite() {
        return if x > 0.0 {
            core::f64::consts::FRAC_PI_2
        } else {
            -core::f64::consts::FRAC_PI_2
        };
    }
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let mut v = x.abs();
    let mut doublings = 0u32;
    // atan(v) = pi/2 - atan(1/v) for v > 1; then halve the argument twice
    // via atan(v) = 2*atan(v / (1 + sqrt(1+v^2))) to reach the fast
    // convergence range of the Taylor series.
    let complement = v > 1.0;
    if complement {
        v = 1.0 / v;
    }
    for _ in 0..2 {
        v = v / (1.0 + sqrt_f64(1.0 + v * v));
        doublings += 1;
    }
    let v2 = v * v;
    let mut term = v;
    let mut sum = v;
    for i in 1..=10u32 {
        term *= -v2;
        sum += term / (2 * i + 1) as f64;
    }
    let mut result = sum * (1u32 << doublings) as f64;
    if complement {
        result = core::f64::consts::FRAC_PI_2 - result;
    }
    sign * result
}

#[allow(dead_code)]
fn approx_exp(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x > 709.0 {
        return f64::INFINITY;
    }
    if x < -745.0 {
        return 0.0;
    }
    let (ln2_hi, ln2_lo) = split_hi(core::f64::consts::LN_2);
    let k = round_half_away(x * core::f64::consts::LOG2_E);
    let r = x - k * ln2_hi - k * ln2_lo;
    let mut term = 1.0f64;
    let mut sum = 1.0f64;
    for i in 1..=18u32 {
        term *= r / i as f64;
        sum += term;
    }
    let ki = k as i64;
    if ki > 1023 {
        return f64::INFINITY;
    }
    if ki < -1022 {
        return 0.0;
    }
    let scale = f64::from_bits(((ki + 1023) as u64) << 52);
    sum * scale
}

#[allow(dead_code)]
fn approx_ln(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if !x.is_finite() {
        return f64::INFINITY;
    }
    let bits = x.to_bits();
    let exponent = ((bits >> 52) & 0x7FF) as i64 - 1023;
    let mantissa = f64::from_bits((bits & 0x000F_FFFF_FFFF_FFFF) | (1023u64 << 52));
    // ln(mantissa) via 2*atanh((m-1)/(m+1)), m in [1, 2).
    let t = (mantissa - 1.0) / (mantissa + 1.0);
    let t2 = t * t;
    let mut term = t;
    let mut sum = t;
    for i in 1..=8u32 {
        term *= t2;
        sum += term / (2 * i + 1) as f64;
    }
    exponent as f64 * core::f64::consts::LN_2 + 2.0 * sum
}

#[allow(dead_code)]
fn approx_log10(x: f64) -> f64 {
    approx_ln(x) / core::f64::consts::LN_10
}

#[cfg(not(feature = "std"))]
fn float_sin(x: f64) -> f64 {
    approx_sin(x)
}
#[cfg(not(feature = "std"))]
fn float_cos(x: f64) -> f64 {
    approx_cos(x)
}
#[cfg(not(feature = "std"))]
fn float_tan(x: f64) -> f64 {
    approx_tan(x)
}
#[cfg(not(feature = "std"))]
fn float_atan(x: f64) -> f64 {
    approx_atan(x)
}
#[cfg(not(feature = "std"))]
fn float_asin(x: f64) -> f64 {
    if x <= -1.0 {
        -core::f64::consts::FRAC_PI_2
    } else if x >= 1.0 {
        core::f64::consts::FRAC_PI_2
    } else {
        approx_atan(x / sqrt_f64(1.0 - x * x))
    }
}
#[cfg(not(feature = "std"))]
fn float_acos(x: f64) -> f64 {
    core::f64::consts::FRAC_PI_2 - float_asin(x)
}
#[cfg(not(feature = "std"))]
fn float_exp(x: f64) -> f64 {
    approx_exp(x)
}
#[cfg(not(feature = "std"))]
fn float_ln(x: f64) -> f64 {
    approx_ln(x)
}
#[cfg(not(feature = "std"))]
fn float_log10(x: f64) -> f64 {
    approx_log10(x)
}

/// Hosted console backed by an injected input queue and an output buffer.
pub struct QueueConsole {
    input: VecDeque<String>,
    char_buf: VecDeque<char>,
    output: Vec<u8>,
}

impl QueueConsole {
    pub fn new(input: Vec<String>) -> Self {
        Self {
            input: input.into(),
            char_buf: VecDeque::new(),
            output: Vec::new(),
        }
    }
}

impl ConsoleIO for QueueConsole {
    fn into_output(self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    fn take_output(&mut self) -> String {
        String::from_utf8_lossy(&core::mem::take(&mut self.output)).into_owned()
    }

    fn write(&mut self, bytes: &[u8]) {
        self.output.extend_from_slice(bytes);
    }

    fn read_line(&mut self) -> Option<String> {
        if !self.char_buf.is_empty() {
            let mut line = String::new();
            while let Some(c) = self.char_buf.pop_front() {
                if c == '\n' {
                    break;
                }
                line.push(c);
            }
            return Some(line);
        }
        self.input.pop_front()
    }

    fn read_char(&mut self) -> Option<char> {
        if self.char_buf.is_empty() {
            let line = self.input.pop_front()?;
            self.char_buf.extend(line.chars());
            self.char_buf.push_back('\n');
        }
        self.char_buf.pop_front()
    }

    fn poll_char(&mut self) -> Option<char> {
        self.read_char()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsmCpu {
    M6502,
    Z80,
    X86,
    /// Classic ARM, version 1..3 (one shared 32-bit subset core).
    Arm(u8),
}

/// Saved ON ERROR state triple for one PROC/FN frame.
type ErrorTriple = (Option<Vec<Stmt>>, bool, Option<Vec<Stmt>>);
/// Saved DATA-table state for LOCAL DATA.
type DataSave = (usize, Vec<(u32, Value)>);

enum ProgramRef<'a> {
    Borrowed(&'a Program),
    Owned(Rc<Program>),
}

impl ProgramRef<'_> {
    fn get(&self) -> &Program {
        match self {
            ProgramRef::Borrowed(program) => program,
            ProgramRef::Owned(program) => program,
        }
    }
}

pub struct Runtime<'a, C = QueueConsole> {
    program: ProgramRef<'a>,
    vars: HashMap<String, Value>,
    arrays: HashMap<String, Array>,
    console: C,
    rng: u64,
    last_rnd: f64,
    hw_handles: HashMap<i64, String>,
    hw_gpio: HashMap<i64, i64>,
    hw_next: i64,
    steps: usize,
    /// Absolute output row for TAB(x,y) (the text column is
    /// per-statement in render_print; the row is global like the
    /// native compiler's row cell).
    tab_row: i64,
    /// Optional statement cap (None = unlimited, the default). Only
    /// embedders/test harnesses that want a guardrail should set
    /// it via `with_step_limit`; hosted runs are unbounded.
    step_limit: Option<usize>,
    /// REPL debug state (TRACE/STEP/BREAK), mirroring the Python
    /// reference: trace prints "[line] " per executed line, step
    /// prints and waits for a console line when the line changes,
    /// breaks halt execution at the given line numbers.
    trace_on: bool,
    step_on: bool,
    breaks: alloc::collections::BTreeSet<i64>,
    step_last_line: Option<i64>,
    /// Nested user-call activations (PROC/FN/method/GOSUB). The
    /// interpreter is recursive over spans, so depth is capped to
    /// report a BASIC `No room` error instead of overflowing the
    /// host stack; embedders on big-stack threads may raise it.
    call_depth: usize,
    call_depth_limit: usize,
    functions: HashMap<String, Rc<FunctionDef>>,
    data: Vec<(u32, Value)>,
    data_pos: usize,
    return_value: Option<Value>,
    frames: Vec<Vec<(String, Option<Value>)>>,
    private_store: HashMap<(bool, String), HashMap<String, Value>>,
    call_stack: Vec<(bool, String)>,
    private_calls: Vec<Vec<String>>,
    at_pct: u32,
    #[cfg(feature = "std")]
    start_time: std::time::Instant,
    #[cfg(not(feature = "std"))]
    start_time: u64,
    on_error: Option<Vec<Stmt>>,
    on_error_local: bool,
    on_error_prev: Option<Vec<Stmt>>,
    // Per-frame saved (handler, local, prev) triples, parallel to frames.
    error_saves: Vec<Option<ErrorTriple>>,
    // Per-frame saved (data_pos, data) pairs for LOCAL DATA.
    data_saves: Vec<Option<DataSave>>,
    // Leftover INPUT# fields per channel (one line split across reads).
    file_input_buf: HashMap<u32, VecDeque<String>>,
    error_active: bool,
    err: i64,
    erl: u32,
    report: String,
    files: Box<dyn FileIO>,
    mem: Vec<u8>,
    asm_cpu: Option<AsmCpu>,
    p_percent: i64,
    asm_next: i64,
    // ---- OOP / events / graphics state
    classes: HashMap<String, ClassDef>,
    classes_scanned: bool,
    me_stack: Vec<Value>,
    with_stack: Vec<Value>,
    /// Param/LOCAL names per activation, shadowing member fields
    /// during unqualified variable resolution (parallel push/pop
    /// with the frames stack in the call paths).
    local_shadow: Vec<Rc<Vec<Rc<str>>>>,
    saved_pool: Vec<Vec<(Rc<str>, Option<Value>)>>,
    str_pool: Vec<String>,
    events: VecDeque<(i64, Option<Value>)>,
    last_event: Option<(i64, Option<Value>)>,
    on_event: HashMap<i64, EventHandler>,
    gfx: GfxState,
    /// The text layer of the machine screen: character grid, cursor and
    /// text colours. Every byte printed goes through it, so `POS`/`VPOS`
    /// work on every console; display consoles also see it in frames.
    text: crate::screen::TextScreen,
    /// Whether the console shows rendered frames (`ConsoleIO::is_display`).
    display: bool,
    /// Between FRAMEBEGIN and FRAMEEND: frames are held back so an
    /// animation step appears all at once.
    frame_hold: bool,
    /// Reused frame buffer for `present`.
    frame: Vec<u32>,
    /// `WIDTH n`: printed text starts a new line at column n (0: off).
    print_width: usize,
    /// Set by `CHAIN`: the file to load and run once this program has
    /// stopped (the statement ends the run like `END`).
    pending_chain: Option<String>,
    /// Mouse buttons pressed since the last `MOUSE` read, and the most
    /// recent button pressed (`BUTTON`).
    mouse_latch: i64,
    last_button: i64,
    /// The NOTHING singleton (shared Rc, so `x IS NOTHING` holds by
    /// identity after `x=NOTHING`).
    nothing: Value,
}

impl<'a, C: ConsoleIO> Runtime<'a, C> {
    /// Runs `program` against any console backend (hosted queue,
    /// baremetal framebuffer, ...).
    pub fn program(&self) -> &Program {
        self.program.get()
    }

    /// Rebuilds DEF/DATA/class indexes for the current program
    /// (used by REPL sessions after edits).
    fn reset_program_state(&mut self) {
        self.functions.clear();
        self.data.clear();
        self.data_pos = 0;
        self.classes.clear();
        self.classes_scanned = false;
        self.collect_defs_and_data();
    }

    /// Full fresh-machine state (REPL NEW / LOAD): variable space,
    /// frames, error state, classes and program indexes.
    fn reset_state(&mut self) {
        self.vars.clear();
        self.arrays.clear();
        self.frames.clear();
        self.private_store.clear();
        self.private_calls.clear();
        self.call_stack.clear();
        self.local_shadow.clear();
        self.me_stack.clear();
        self.with_stack.clear();
        self.error_active = false;
        self.on_error = None;
        self.on_error_local = false;
        self.on_error_prev = None;
        self.error_saves.clear();
        self.data_saves.clear();
        self.return_value = None;
        self.err = 0;
        self.erl = 0;
        self.report = String::new();
        self.call_depth = 0;
        #[cfg(feature = "std")]
        {
            self.start_time = std::time::Instant::now();
        }
        self.reset_program_state();
    }

    pub fn with_console_io(program: &'a Program, console: C) -> Self {
        Self::with_program_ref(ProgramRef::Borrowed(program), console)
    }

    fn with_program_ref(program: ProgramRef<'a>, console: C) -> Self {
        let display = console.is_display();
        let mut runtime = Self {
            program,
            vars: HashMap::new(),
            arrays: HashMap::new(),
            console,
            rng: 0x5EED_1234_ABCD_0001,
            last_rnd: 0.0,
            hw_handles: HashMap::new(),
            hw_gpio: HashMap::new(),
            hw_next: 0,
            steps: 0,
            tab_row: 0,
            step_limit: None,
            trace_on: false,
            step_on: false,
            breaks: alloc::collections::BTreeSet::new(),
            step_last_line: None,
            call_depth: 0,
            call_depth_limit: DEFAULT_CALL_DEPTH,
            functions: HashMap::new(),
            data: Vec::new(),
            data_pos: 0,
            return_value: None,
            frames: Vec::new(),
            private_store: HashMap::new(),
            call_stack: Vec::new(),
            private_calls: Vec::new(),
            at_pct: crate::value::DEFAULT_AT_PCT,
            #[cfg(feature = "std")]
            start_time: std::time::Instant::now(),
            #[cfg(not(feature = "std"))]
            start_time: 0,
            on_error: None,
            on_error_local: false,
            on_error_prev: None,
            error_saves: Vec::new(),
            data_saves: Vec::new(),
            file_input_buf: HashMap::new(),
            error_active: false,
            err: 0,
            erl: 0,
            report: String::new(),
            files: default_files(),
            mem: vec![0; 65536],
            asm_cpu: None,
            p_percent: 0x8000,
            asm_next: 0x8000,
            classes: HashMap::new(),
            classes_scanned: false,
            me_stack: Vec::new(),
            with_stack: Vec::new(),
            local_shadow: Vec::new(),
            saved_pool: Vec::new(),
            str_pool: Vec::new(),
            events: VecDeque::new(),
            last_event: None,
            on_event: HashMap::new(),
            gfx: GfxState::new(),
            text: if display {
                crate::screen::TextScreen::new(80, 32, 1)
            } else {
                crate::screen::TextScreen::cursor_only(80, 32, 1)
            },
            display,
            frame_hold: false,
            frame: Vec::new(),
            print_width: 0,
            pending_chain: None,
            mouse_latch: 0,
            last_button: 0,
            nothing: Value::Obj(Rc::new(RefCell::new(ObjData {
                class: String::new(),
                fields: Rc::new(RefCell::new(HashMap::new())),
            }))),
        };
        runtime.collect_defs_and_data();
        runtime
    }

    // ---- Screen and display ------------------------------------------

    /// Prints bytes: through the text layer (cursor, `POS`/`VPOS`) and
    /// out to the console.
    pub(crate) fn out(&mut self, bytes: &[u8]) {
        if self.print_width == 0 {
            self.text.write(bytes);
            self.console.write(bytes);
            return;
        }
        // WIDTH n: a new line before any character that would land at
        // column n or beyond (the Python reference's rule).
        let mut wrapped = Vec::with_capacity(bytes.len() + 8);
        let mut col = self.text.pos();
        for &b in bytes {
            match b {
                b'\n' | b'\r' => col = 0,
                0x80..=0xBF => {}
                32.. if b != 127 => {
                    if col >= self.print_width {
                        wrapped.push(b'\n');
                        col = 0;
                    }
                    col += 1;
                }
                _ => {}
            }
            wrapped.push(b);
        }
        self.text.write(&wrapped);
        self.console.write(&wrapped);
    }

    /// Renders the whole screen and hands it to a display console.
    fn present_frame(&mut self, cursor: bool) {
        let gfx = &self.gfx;
        let rgb = |v: u32| gfx.rgb(v);
        let view = crate::screen::GraphicsView {
            width: gfx.width as usize,
            height: gfx.height as usize,
            pixels: &gfx.pixels,
            rgb: &rgb,
        };
        let (w, h) = crate::screen::render(&view, &self.text, cursor, &mut self.frame);
        self.console.present(w, h, &self.frame);
        self.gfx.dirty = false;
        self.text.dirty = false;
    }

    /// Shows the screen now on a display console (before waiting for
    /// input, at the end of a run). `cursor` draws the text cursor.
    pub(crate) fn show(&mut self, cursor: bool) {
        if self.display {
            self.present_frame(cursor);
        }
    }

    /// Called regularly while a program runs: presents a frame when the
    /// display wants one and something changed, and turns an Escape
    /// key press into the BBC `Escape` error.
    fn display_tick(&mut self) -> Result<()> {
        if !self.display {
            return Ok(());
        }
        if self.console.take_escape() {
            return Err(BasicError::new("Escape"));
        }
        if !self.frame_hold && (self.gfx.dirty || self.text.dirty) && self.console.frame_due() {
            self.present_frame(false);
        }
        Ok(())
    }

    /// Reads one line of input. On a display console this is an
    /// on-screen line editor (echo, Backspace/Delete, Enter; Escape
    /// raises the `Escape` error); other consoles read a line directly.
    pub(crate) fn input_line(&mut self) -> Result<Option<String>> {
        if !self.display {
            return Ok(self.console.read_line());
        }
        let mut line = String::new();
        loop {
            self.present_frame(true);
            let Some(c) = self.console.read_char() else {
                return Ok(None);
            };
            if self.console.take_escape() || c == '\u{1b}' {
                self.out(b"\n");
                return Err(BasicError::new("Escape"));
            }
            match c {
                '\r' | '\n' => {
                    self.out(b"\n");
                    self.present_frame(false);
                    return Ok(Some(line));
                }
                '\u{8}' | '\u{7f}' => {
                    if line.pop().is_some() {
                        self.out(&[127]);
                    }
                }
                c if (c as u32) >= 32 => {
                    line.push(c);
                    let mut buf = [0u8; 4];
                    self.out(c.encode_utf8(&mut buf).as_bytes());
                }
                _ => {}
            }
        }
    }

    /// One key for `GET`/`GET$`, showing the screen first on a display.
    fn get_key(&mut self) -> Result<Option<char>> {
        if !self.display {
            return Ok(self.console.read_char());
        }
        self.present_frame(true);
        let c = self.console.read_char();
        if self.console.take_escape() {
            return Err(BasicError::new("Escape"));
        }
        Ok(c)
    }

    /// `INKEY(n)` for n >= 0 on a display: waits up to n centiseconds.
    fn inkey_wait(&mut self, centiseconds: i64) -> Result<Option<char>> {
        if centiseconds > 0 {
            self.present_frame(false);
        } else {
            self.display_tick()?;
        }
        let c = self
            .console
            .wait_char(centiseconds.clamp(0, u32::MAX as i64) as u32);
        if self.console.take_escape() {
            return Err(BasicError::new("Escape"));
        }
        Ok(c)
    }

    /// Mouse position in machine pixels (bottom-left origin) and buttons.
    fn mouse_state(&mut self) -> (i64, i64, i64) {
        if !self.display {
            return (0, 0, 0);
        }
        let (fx, fy, buttons) = self.console.mouse();
        let (w, h) = (self.gfx.width, self.gfx.height);
        let (xs, ys) = crate::screen::frame_scale(w as usize, h as usize);
        let mx = (fx / xs as i64).clamp(0, w - 1);
        let my = (h - 1 - fy / ys as i64).clamp(0, h - 1);
        if buttons != 0 {
            self.mouse_latch |= buttons;
            self.last_button = if buttons & 1 != 0 {
                1
            } else if buttons & 4 != 0 {
                2
            } else {
                3
            };
        }
        (mx, my, buttons)
    }

    /// `MODE n` (and VDU 22): new graphics mode and a fresh text screen.
    fn set_screen_mode(&mut self, mode: i64) -> Result<()> {
        self.gfx.set_mode(mode)?;
        let pen = self.gfx.default_pen() as u32;
        self.text.set_mode(
            self.gfx.text_cols as usize,
            self.gfx.text_rows as usize,
            pen,
        );
        Ok(())
    }

    /// The text column after printing `pending` from the cursor (for
    /// `TAB(n)` and comma zones on a display, where the cursor really
    /// moves).
    fn column_after(&self, pending: &str) -> usize {
        let cols = self.text.cols();
        let mut col = self.text.pos();
        let mut bytes = pending.bytes();
        while let Some(b) = bytes.next() {
            match b {
                10 | 13 => col = 0,
                8 => col = col.saturating_sub(1),
                31 => {
                    col = bytes.next().unwrap_or(0) as usize;
                    bytes.next();
                }
                0x80..=0xBF => {}
                0..=31 | 127 => {}
                _ => {
                    col += 1;
                    if col > cols {
                        col = 1;
                    }
                }
            }
        }
        col
    }

    /// The VDU statement: the codes the Python reference implements.
    /// 7 bell, 8 cursor left, 9 next text zone, 10/13 newline, 11 start
    /// of line, 12 clear text, 16 clear graphics, 17 colour, 18 graphics
    /// colour, 19 palette, 20 default palette and colours, 22 mode,
    /// 25 plot, 29 graphics origin, 30 home, 31 move text cursor.
    /// Other codes are ignored.
    fn vdu(&mut self, values: &[i64]) -> Result<()> {
        let mut i = 0usize;
        let n = values.len();
        while i < n {
            let c = values[i] & 0xFF;
            match c {
                19 if i + 2 < n => {
                    // VDU 19,logical,physical[,r,g,b]. In modes of 16
                    // colours or fewer, physical is a BBC colour 0-15, or
                    // 16 to use the exact r,g,b that follow (BBC Master /
                    // RISC OS). Wider modes map logical to another entry.
                    let mask = self.gfx.ncolours - 1;
                    let logical = values[i + 1] & mask;
                    let physical = values[i + 2];
                    if self.gfx.ncolours <= 16 {
                        if physical == 16 && i + 5 < n {
                            let rgb = ((values[i + 3] & 255) << 16)
                                | ((values[i + 4] & 255) << 8)
                                | (values[i + 5] & 255);
                            self.gfx.palette_rgb.insert(logical, rgb as u32);
                            self.gfx.palette.remove(&logical);
                        } else {
                            self.gfx.palette.insert(logical, physical & 15);
                            self.gfx.palette_rgb.remove(&logical);
                        }
                    } else {
                        self.gfx.palette.insert(logical, physical & mask);
                    }
                    self.gfx.dirty = true;
                    i += 2;
                    for _ in 0..3 {
                        if i + 1 < n {
                            i += 1;
                        }
                    }
                }
                20 => {
                    self.gfx.palette.clear();
                    self.gfx.palette_rgb.clear();
                    self.gfx.dirty = true;
                    self.text.reset_colours();
                }
                17 if i + 1 < n => {
                    self.text.set_colour(values[i + 1], self.gfx.ncolours);
                    i += 1;
                }
                18 if i + 2 < n => {
                    self.gfx.gcol_mode = values[i + 1];
                    self.gfx.gcol_v = values[i + 2];
                    i += 2;
                }
                22 if i + 1 < n => {
                    self.set_screen_mode(values[i + 1])?;
                    i += 1;
                }
                25 if i + 3 < n => {
                    self.plot(values[i + 1], values[i + 2] as f64, values[i + 3] as f64);
                    i += 3;
                }
                29 if i + 2 < n => {
                    self.gfx.origin_x = values[i + 1];
                    self.gfx.origin_y = values[i + 2];
                    i += 2;
                }
                31 if i + 2 < n => {
                    self.text.tab(values[i + 1], values[i + 2]);
                    i += 2;
                }
                13 | 10 => self.out(b"\n"),
                12 => self.text.clear(),
                16 => self.gfx.clear_pixels(),
                8 => self.text.write(&[8]),
                9 => self.text.write(&[9]),
                11 => self.text.write(&[13]),
                30 => self.text.tab(0, 0),
                _ => {}
            }
            i += 1;
        }
        Ok(())
    }

    /// `PLOT k,x,y` (also VDU 25): move/draw with line styles, relative
    /// coordinates (k AND 8) and triangle fill (k = 80..87).
    fn plot(&mut self, k: i64, x: f64, y: f64) {
        if (80..=87).contains(&k) {
            let (tx, ty) = if k & 8 != 0 {
                (
                    (self.gfx.gx as f64 + x) as i64,
                    (self.gfx.gy as f64 + y) as i64,
                )
            } else {
                (
                    (x + self.gfx.origin_x as f64) as i64,
                    (y + self.gfx.origin_y as f64) as i64,
                )
            };
            let visited = self.gfx.visited.clone();
            if visited.len() >= 2 {
                let (a, b) = (visited[visited.len() - 2], visited[visited.len() - 1]);
                self.gfx.triangle(a, b, (tx, ty));
            }
            self.gfx.move_to(tx, ty);
            return;
        }
        let style = if k & 0x10 != 0 {
            1
        } else if k & 0x20 != 0 {
            2
        } else {
            0
        };
        if k & 8 != 0 {
            let tx = (self.gfx.gx as f64 + x) as i64;
            let ty = (self.gfx.gy as f64 + y) as i64;
            self.gfx.draw_to(tx, ty, style);
        } else if k & 4 != 0 {
            let tx = (x + self.gfx.origin_x as f64) as i64;
            let ty = (y + self.gfx.origin_y as f64) as i64;
            self.gfx.move_to(tx, ty);
        } else {
            let tx = (x + self.gfx.origin_x as f64) as i64;
            let ty = (y + self.gfx.origin_y as f64) as i64;
            self.gfx.draw_to(tx, ty, style);
        }
    }

    /// Sets an optional statement-count cap (`Program step limit`
    /// when exceeded). Default is unlimited; this exists for test
    /// harnesses and embedders that want a guardrail, never as a
    /// limit on hosted programs (game/event loops run forever).
    pub fn with_step_limit(mut self, limit: usize) -> Self {
        self.step_limit = Some(limit);
        self
    }

    /// Sets the nested user-call depth cap reported as `No room`
    /// (default [`DEFAULT_CALL_DEPTH`]). Calls nest on the host stack:
    /// a release build needs up to about 5.5 KB per level (calls inside
    /// FOR/IF/WHILE blocks; ~2.5-3.7 KB otherwise), a debug build up to
    /// ~300 KB. Raise the cap only on a correspondingly large stack.
    pub fn with_call_depth_limit(mut self, limit: usize) -> Self {
        self.call_depth_limit = limit;
        self
    }

    fn enter_call(&mut self) -> Result<()> {
        if self.call_depth >= self.call_depth_limit {
            return Err(BasicError::new("No room"));
        }
        self.call_depth += 1;
        Ok(())
    }

    fn leave_call(&mut self) {
        self.call_depth = self.call_depth.saturating_sub(1);
    }

    fn collect_defs_and_data(&mut self) {
        let lines = self.program().lines.clone();
        for (line_index, line) in lines.iter().enumerate() {
            for (stmt_idx, stmt) in line.statements.iter().enumerate() {
                match stmt {
                    Stmt::Def {
                        name,
                        params,
                        ret_params,
                        is_fn,
                        inline,
                        body,
                    } => {
                        let end = if inline.is_some() || stmts_contain_enddef(body) {
                            line_index
                        } else {
                            self.find_def_end(line_index)
                        };
                        self.functions.insert(
                            name.clone(),
                            Rc::new(FunctionDef {
                                start: line_index,
                                start_stmt: stmt_idx,
                                end,
                                params: shared_params(params),
                                ret_params: ret_params.clone(),
                                is_fn: *is_fn,
                                inline: inline.clone(),
                                inline_stmts: body.clone(),
                            }),
                        );
                    }
                    Stmt::Data(values) => {
                        for value in values {
                            let value = match value {
                                Expr::Number(n) => Value::Num(*n),
                                Expr::Str(s) => Value::Str(s.clone()),
                                _ => Value::Num(0.0),
                            };
                            self.data.push((line.number, value));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn find_def_end(&self, start: usize) -> usize {
        let mut depth = 0i32;
        for (index, line) in self.program().lines.iter().enumerate().skip(start) {
            for stmt in line.statements.iter() {
                match stmt {
                    Stmt::Def { .. } => {
                        if index > start && depth == 0 {
                            return index;
                        }
                        depth += 1;
                    }
                    Stmt::EndDef => {
                        depth -= 1;
                        if depth == 0 {
                            return index;
                        }
                    }
                    _ => {}
                }
            }
        }
        self.program().lines.len()
    }

    pub fn run(self) -> Result<String> {
        let (output, result) = self.run_capturing();
        result.map(|()| output)
    }

    /// Clears the variables for a `CHAIN`ed program, keeping the
    /// resident integers A%-Z% (@% lives elsewhere and is kept too).
    #[cfg(feature = "std")]
    fn reset_for_chain(&mut self) {
        let resident = self.resident_integers();
        self.reset_state();
        self.vars.extend(resident);
    }

    /// The resident integer variables A%-Z% and their values.
    fn resident_integers(&self) -> Vec<(String, Value)> {
        self.vars
            .iter()
            .filter(|(name, _)| {
                let b = name.as_bytes();
                b.len() == 2 && b[0].is_ascii_uppercase() && b[1] == b'%'
            })
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    /// If the program that just stopped ran `CHAIN`, loads the next one
    /// in its place (variables reset except A%-Z%). Returns whether
    /// there is a program to run, or the load error.
    fn load_chained(&mut self) -> Result<bool> {
        let Some(path) = self.pending_chain.take() else {
            return Ok(false);
        };
        #[cfg(feature = "std")]
        {
            let program = load_program_file(&path)?;
            self.program = ProgramRef::Owned(Rc::new(program));
            self.reset_for_chain();
            self.reset_program_state();
            Ok(true)
        }
        #[cfg(not(feature = "std"))]
        {
            let _ = path;
            Err(BasicError::new("CHAIN needs a filing system"))
        }
    }

    /// Runs the program and returns (captured output, outcome), so
    /// output produced before an error is not lost (the original
    /// interpreter renders errors onto the same screen as output).
    /// `CHAIN` runs the next program in the same runtime.
    pub fn run_capturing(mut self) -> (String, Result<()>) {
        loop {
            let result = self.run_once();
            match result {
                Ok(()) => match self.load_chained() {
                    Ok(true) => continue,
                    Ok(false) => return (self.console.into_output(), Ok(())),
                    Err(error) => return (self.console.into_output(), Err(error)),
                },
                Err(error) => return (self.console.into_output(), Err(error)),
            }
        }
    }

    fn run_once(&mut self) -> Result<()> {
        if self.program().lines.is_empty() {
            return Ok(());
        }
        match self.exec_lines(0, self.program().lines.len(), false) {
            Ok(Flow::End | Flow::Next | Flow::Return | Flow::JumpTo(_, _)) => Ok(()),
            Ok(Flow::Goto(line)) => Err(BasicError::at(format!("No such line {}", line), line)),
            Ok(Flow::Exit(kind)) => Err(BasicError::new(format!(
                "EXIT {} outside loop",
                kind.as_str()
            ))),
            Err(error) => Err(error),
        }
    }

    fn exec_lines(&mut self, start: usize, end: usize, stop_on_return: bool) -> Result<Flow> {
        self.exec_span(start, 0, end, usize::MAX, stop_on_return)
    }

    /// Executes a statement span (line, stmt) .. (end_line, end_stmt):
    /// whole lines from the first, a suffix of the first line, a
    /// prefix of the last line. Whole-line execution is the special
    /// case used by exec_lines. This is what makes same-line loop
    /// bodies (`FOR I=1 TO 3:PRINT I:NEXT`) run.
    /// ON ERROR dispatch shared by exec_span and exec_def_body:
    /// runs the registered handler (completed LOCAL handlers
    /// return from the owning PROC/FN; completed global handlers
    /// end the program), mirroring exec_span's longstanding logic.
    fn dispatch_error(&mut self, error: BasicError, index: usize, number: u32) -> Result<Flow> {
        let error = error.with_line(number);
        if self.error_active {
            return Err(error);
        }
        let Some(handler) = self.on_error.clone() else {
            return Err(error);
        };
        let was_local = self.on_error_local;
        self.on_error = None;
        self.err = error
            .code
            .unwrap_or_else(|| crate::error::error_code_for(&error.message));
        self.erl = error.line.unwrap_or(number);
        self.report = error.message.clone();
        self.error_active = true;
        let mut flow;
        let mut completed = true;
        match self.exec_inline_block(&handler, index, 0) {
            Ok(Flow::Next) => {
                // A handler that runs to completion
                // ends the program (the pre-existing
                // behavior: completed handler -> End).
                flow = Flow::End;
            }
            Ok(other) => {
                flow = other;
                completed = false;
            }
            Err(handler_error) => {
                self.error_active = false;
                return Err(handler_error);
            }
        }
        self.error_active = false;
        if was_local {
            // A LOCAL handler runs in the owning PROC/FN:
            // restore the handler saved for this frame and
            // leave the PROC (fall-through counts as
            // RETURN, as in the original executor).
            self.restore_error_from_frame_save();
            if completed {
                flow = Flow::Return;
            }
        }
        Ok(flow)
    }

    /// Executes a PROC/FN body: same-line statements first (via
    /// the inline-block executor, so loops, ON ERROR registration
    /// and error dispatch behave exactly as in the body lines),
    /// then the following body lines. A dynamic loop opened on
    /// the DEF line returns a JumpTo past its NEXT; execution
    /// resumes there inside the body span.
    fn exec_def_body(&mut self, def: &FunctionDef) -> Result<Flow> {
        let mut flow =
            match self.exec_inline_block(&def.inline_stmts, def.start, def.start_stmt + 1) {
                Ok(flow) => flow,
                Err(error) => {
                    let number = self.program().line_number(def.start).unwrap_or(0);
                    self.dispatch_error(error, def.start, number)?
                }
            };
        flow = match flow {
            Flow::Next => self.exec_lines(def.start + 1, def.end, true)?,
            Flow::JumpTo(tl, ts) => self.exec_span(tl, ts, def.end, usize::MAX, true)?,
            other => other,
        };
        loop {
            match flow {
                Flow::Goto(n) => {
                    // A GOTO from same-line DEF statements lands
                    // inside the body span: resume execution there
                    // rather than unwinding the activation (BBC
                    // keeps the PROC active for in-body targets).
                    let Some(tl) = self.program().index_of(n) else {
                        return Ok(flow);
                    };
                    if tl < def.start || tl > def.end {
                        return Ok(flow);
                    }
                    flow = self.exec_span(tl, 0, def.end, usize::MAX, true)?;
                }
                // Fell off the end of the program with no ENDPROC
                // found: the program ends, as inside a GOSUB.
                Flow::Next if def.end + 1 >= self.program().lines.len() => {
                    return Ok(Flow::End);
                }
                other => return Ok(other),
            }
        }
    }

    fn exec_span(
        &mut self,
        start_line: usize,
        start_stmt: usize,
        end_line: usize,
        end_stmt: usize,
        stop_on_return: bool,
    ) -> Result<Flow> {
        if self.call_depth == 0 && start_line == 0 && start_stmt == 0 {
            self.step_last_line = None;
        }
        let mut index = start_line;
        let mut stmt_from = start_stmt;
        'lines: while index < self.program().lines.len() {
            if index > end_line || (index == end_line && stmt_from >= end_stmt) {
                break;
            }
            let line = &self.program().lines[index];
            let number = line.number;
            let statements = line.statements.clone();
            // Debug hooks (per executed line; the Python reference
            // traces per IR op, so multi-statement lines print once
            // here where they may print per statement there).
            if self.step_on && self.step_last_line != Some(number as i64) {
                self.step_last_line = Some(number as i64);
                self.out(format!("[{number}] ").as_bytes());
                let _ = self.input_line()?;
            }
            if self.breaks.contains(&(number as i64)) {
                self.console
                    .write(format!("\nBreak at line {number}\n").as_bytes());
                return Ok(Flow::End);
            }
            if self.trace_on {
                self.out(format!("[{number}] ").as_bytes());
            }
            let mut si = stmt_from;
            while si < statements.len() {
                if index == end_line && si >= end_stmt {
                    break;
                }
                let stmt = &statements[si];
                self.steps += 1;
                if let Some(limit) = self.step_limit {
                    if self.steps > limit {
                        return Err(BasicError::at("Program step limit", number));
                    }
                }
                // Display consoles: show progress and honour Escape
                // every 256 statements (the check is one AND when idle).
                let result = if self.display && self.steps & 0xFF == 0 {
                    self.display_tick()
                        .and_then(|()| self.exec_stmt(stmt, index, si))
                } else {
                    self.exec_stmt(stmt, index, si)
                };
                let flow = match result {
                    Ok(flow) => flow,
                    Err(error) => self.dispatch_error(error, index, number)?,
                };
                match flow {
                    Flow::Next => {
                        si += 1;
                    }
                    Flow::Goto(target) => {
                        let target_index = self.program().index_of(target).ok_or_else(|| {
                            BasicError::at(format!("No such line {}", target), number)
                        })?;
                        // A GOTO from a LOCAL error handler escapes the
                        // PROC/FN body to the caller, abandoning this
                        // activation like the original. (Other gotos keep
                        // the existing range behaviour, e.g. the internal
                        // DEF-skip jump.)
                        if stop_on_return && (target_index < start_line || target_index > end_line)
                        {
                            return Ok(Flow::Goto(target));
                        }
                        index = target_index;
                        stmt_from = 0;
                        continue 'lines;
                    }
                    Flow::JumpTo(line_idx, stmt_idx) => {
                        if (line_idx, stmt_idx) >= (end_line, end_stmt) {
                            // Reached/passed this span's end (an inner
                            // loop's tail landing exactly on the closing
                            // statement): signal span completion so the
                            // owning loop can advance its counter.
                            return Ok(Flow::Next);
                        }
                        if (start_line, start_stmt) <= (line_idx, stmt_idx) {
                            index = line_idx;
                            stmt_from = stmt_idx;
                            continue 'lines;
                        }
                        return Ok(Flow::JumpTo(line_idx, stmt_idx));
                    }
                    Flow::Return => {
                        if stop_on_return {
                            return Ok(Flow::Return);
                        }
                        return Err(BasicError::at("Not in a PROC/FN", number));
                    }
                    Flow::Exit(ExitKind::Else) => {
                        si += 1;
                    }
                    Flow::Exit(kind) => return Ok(Flow::Exit(kind)),
                    Flow::End => return Ok(Flow::End),
                }
            }
            index += 1;
            stmt_from = 0;
        }
        Ok(Flow::Next)
    }

    fn exec_stmt(&mut self, stmt: &Stmt, line_index: usize, stmt_index: usize) -> Result<Flow> {
        match stmt {
            Stmt::Nop => Ok(Flow::Next),
            Stmt::Class { .. } => {
                let end = self.find_class_end(line_index);
                match self.program().line_number(end + 1) {
                    Some(line) => Ok(Flow::Goto(line)),
                    None => Ok(Flow::End),
                }
            }
            Stmt::EndClass
            | Stmt::ClassField { .. }
            | Stmt::MethodStart { .. }
            | Stmt::MethodEnd
            | Stmt::PropertyStart { .. }
            | Stmt::PropGet
            | Stmt::PropSet { .. }
            | Stmt::PropSectionEnd
            | Stmt::EndProperty => Ok(Flow::Next),
            Stmt::MemberAssign {
                base,
                member,
                value,
            } => {
                let value = self.eval(value)?;
                let obj = if base.eq_ignore_ascii_case("SUPER") {
                    self.super_proxy()?
                } else if base.eq_ignore_ascii_case("ME") {
                    self.me_stack
                        .last()
                        .cloned()
                        .ok_or_else(|| BasicError::new("Not in a method"))?
                } else {
                    self.get_var(base)?
                };
                self.assign_member_value(obj, member, value)?;
                Ok(Flow::Next)
            }
            Stmt::ArrayMemberAssign {
                name,
                indices,
                member,
                value,
            } => {
                let value = self.eval(value)?;
                let idx = self.eval_indices(indices)?;
                let obj = self
                    .arrays
                    .get(&name.to_ascii_uppercase())
                    .ok_or_else(|| BasicError::new("No such variable"))?
                    .get(&idx)?;
                self.assign_member_value(obj, member, value)?;
                Ok(Flow::Next)
            }
            Stmt::With(expr) => {
                let obj = self.eval(expr)?;
                match &obj {
                    Value::Obj(data) if !data.borrow().class.is_empty() => {}
                    _ => return Err(BasicError::new("Type mismatch")),
                }
                self.with_stack.push(obj);
                Ok(Flow::Next)
            }
            Stmt::EndWith => {
                self.with_stack.pop();
                Ok(Flow::Next)
            }
            Stmt::RaiseEvent { id, data } => {
                let id = self.eval(id)?.as_int()?;
                let data = match data {
                    Some(expr) => Some(self.eval(expr)?),
                    None => None,
                };
                self.events.push_back((id, data));
                Ok(Flow::Next)
            }
            Stmt::Wait => {
                let Some((eid, data)) = self.pop_event() else {
                    return Ok(Flow::Next);
                };
                let Some(handler) = self.on_event.get(&eid).cloned() else {
                    return Ok(Flow::Next);
                };
                match handler {
                    EventHandler::Proc { name, params } => {
                        if params.len() > 1 {
                            return Err(BasicError::new("Mistake"));
                        }
                        let args = if params.is_empty() {
                            Vec::new()
                        } else {
                            vec![data.unwrap_or(Value::Num(0.0))]
                        };
                        self.call_proc_values(&name, &args)?;
                        Ok(Flow::Next)
                    }
                    EventHandler::Gosub(target) => {
                        let target_index = self
                            .program()
                            .index_of(target)
                            .ok_or_else(|| BasicError::new(format!("No such line {target}")))?;
                        self.enter_call()?;
                        let result =
                            self.exec_lines(target_index, self.program().lines.len(), true);
                        self.leave_call();
                        match result? {
                            Flow::Return | Flow::Next => Ok(Flow::Next),
                            other => Ok(other),
                        }
                    }
                    EventHandler::Goto(target) => {
                        if self.program().index_of(target).is_none() {
                            return Err(BasicError::new(format!("No such line {target}")));
                        }
                        Ok(Flow::Goto(target))
                    }
                    EventHandler::Method {
                        obj: obj_name,
                        member,
                        wants_data,
                    } => {
                        let obj = if obj_name.eq_ignore_ascii_case("ME") {
                            self.me_stack
                                .last()
                                .cloned()
                                .ok_or_else(|| BasicError::new("Type mismatch"))?
                        } else {
                            self.get_var(&obj_name)?
                        };
                        match &obj {
                            Value::Obj(data) if !data.borrow().class.is_empty() => {}
                            _ => return Err(BasicError::new("Type mismatch")),
                        }
                        let args = if wants_data {
                            vec![data.unwrap_or(Value::Num(0.0))]
                        } else {
                            Vec::new()
                        };
                        self.call_method(obj, &member, &args)?;
                        Ok(Flow::Next)
                    }
                }
            }
            Stmt::OnEvent { id, handler } => {
                let id = self.eval(id)?.as_int()?;
                self.on_event.insert(id, handler.clone());
                Ok(Flow::Next)
            }
            Stmt::Mode(expr) => {
                let mode = self.eval(expr)?.as_int()?;
                self.set_screen_mode(mode)?;
                Ok(Flow::Next)
            }
            Stmt::Clg => {
                self.gfx.clear_pixels();
                Ok(Flow::Next)
            }
            Stmt::Chain(expr) => {
                let path = match self.eval(expr)? {
                    Value::Str(path) => path.to_string(),
                    _ => return Err(BasicError::new("Type mismatch")),
                };
                if !cfg!(feature = "std") {
                    return Err(BasicError::new("CHAIN needs a filing system"));
                }
                self.pending_chain = Some(path);
                Ok(Flow::End)
            }
            Stmt::Screen(op, args) => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.eval(arg)?);
                }
                match op {
                    ScreenOp::Cls => self.text.clear(),
                    ScreenOp::Colour => {
                        let n = values[0].as_int()?;
                        self.text.set_colour(n, self.gfx.ncolours);
                    }
                    ScreenOp::Tint => {
                        // Recorded only, as in the Python reference.
                        for value in &values {
                            value.as_int()?;
                        }
                    }
                    ScreenOp::Sound | ScreenOp::Envelope => {
                        // Silent: the reference only plays sounds when
                        // SOPHIE_SOUND=1, and stores the parameters.
                        for value in &values {
                            value.as_num()?;
                        }
                    }
                    ScreenOp::Line => {
                        let (ox, oy) = (self.gfx.origin_x as f64, self.gfx.origin_y as f64);
                        let n: Vec<f64> =
                            values.iter().map(Value::as_num).collect::<Result<_>>()?;
                        self.gfx.move_to((n[0] + ox) as i64, (n[1] + oy) as i64);
                        self.gfx.draw_to((n[2] + ox) as i64, (n[3] + oy) as i64, 0);
                    }
                    ScreenOp::Width => {
                        let w = values[0].as_int()?;
                        if w < 0 {
                            return Err(BasicError::new("Mistake"));
                        }
                        self.print_width = w as usize;
                    }
                    ScreenOp::FrameBegin => self.frame_hold = true,
                    ScreenOp::FrameEnd => {
                        self.frame_hold = false;
                        if self.display {
                            self.present_frame(false);
                        }
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::Gcol { mode, colour } => {
                let mode_value = match mode {
                    Some(expr) => Some(self.eval(expr)?.as_int()?),
                    None => None,
                };
                let colour = self.eval(colour)?.as_int()?;
                self.gfx.gcol_v = fg_index(colour, self.gfx.ncolours);
                if let Some(mode) = mode_value {
                    self.gfx.gcol_mode = mode;
                }
                Ok(Flow::Next)
            }
            Stmt::Move { x, y } => {
                let x = self.eval(x)?.as_num()?;
                let y = self.eval(y)?.as_num()?;
                let (ox, oy) = (self.gfx.origin_x, self.gfx.origin_y);
                self.gfx
                    .move_to((x + ox as f64) as i64, (y + oy as f64) as i64);
                Ok(Flow::Next)
            }
            Stmt::Draw { x, y } => {
                let x = self.eval(x)?.as_num()?;
                let y = self.eval(y)?.as_num()?;
                let (ox, oy) = (self.gfx.origin_x, self.gfx.origin_y);
                self.gfx
                    .draw_to((x + ox as f64) as i64, (y + oy as f64) as i64, 0);
                Ok(Flow::Next)
            }
            Stmt::Plot { k, x, y } => {
                let k = self.eval(k)?.as_int()?;
                let x = self.eval(x)?.as_num()?;
                let y = self.eval(y)?.as_num()?;
                self.plot(k, x, y);
                Ok(Flow::Next)
            }
            Stmt::Fill { x, y } => {
                let x = self.eval(x)?.as_num()?;
                let y = self.eval(y)?.as_num()?;
                let (ox, oy) = (self.gfx.origin_x, self.gfx.origin_y);
                self.gfx
                    .fill((x + ox as f64) as i64, (y + oy as f64) as i64);
                Ok(Flow::Next)
            }
            Stmt::Circle { x, y, r } => {
                let cx = self.eval(x)?.as_num()?;
                let cy = self.eval(y)?.as_num()?;
                let r = self.eval(r)?.as_num()?;
                let (ox, oy) = (self.gfx.origin_x as f64, self.gfx.origin_y as f64);
                let n = ((r.abs() as i64) * 4 + 8).max(8);
                self.gfx.move_to((cx + r + ox) as i64, (cy + oy) as i64);
                for i in 1..=n {
                    let angle = 2.0 * core::f64::consts::PI * i as f64 / n as f64;
                    self.gfx.draw_to(
                        (cx + r * float_cos(angle) + ox) as i64,
                        (cy + r * float_sin(angle) + oy) as i64,
                        0,
                    );
                }
                Ok(Flow::Next)
            }
            Stmt::Ellipse { x, y, a, b } => {
                let cx = self.eval(x)?.as_num()?;
                let cy = self.eval(y)?.as_num()?;
                let a = self.eval(a)?.as_num()?;
                let b = self.eval(b)?.as_num()?;
                let (ox, oy) = (self.gfx.origin_x as f64, self.gfx.origin_y as f64);
                let n = (((a.abs() + b.abs()) as i64) * 4 + 8).max(8);
                self.gfx.move_to((cx + a + ox) as i64, (cy + oy) as i64);
                for i in 1..=n {
                    let angle = 2.0 * core::f64::consts::PI * i as f64 / n as f64;
                    self.gfx.draw_to(
                        (cx + a * float_cos(angle) + ox) as i64,
                        (cy + b * float_sin(angle) + oy) as i64,
                        0,
                    );
                }
                Ok(Flow::Next)
            }
            Stmt::Rectangle { x, y, w, h, filled } => {
                let x = self.eval(x)?.as_num()?;
                let y = self.eval(y)?.as_num()?;
                let w = self.eval(w)?.as_num()?;
                let h = self.eval(h)?.as_num()?;
                let is_filled = match filled {
                    Some(expr) => self.eval(expr)?.truthy(),
                    None => false,
                };
                let (ox, oy) = (self.gfx.origin_x as f64, self.gfx.origin_y as f64);
                if is_filled {
                    self.gfx
                        .fill_rect((x + ox) as i64, (y + oy) as i64, w as i64, h as i64);
                } else {
                    let (x0, y0) = (x + ox, y + oy);
                    self.gfx.move_to(x0 as i64, y0 as i64);
                    self.gfx.draw_to((x0 + w) as i64, y0 as i64, 0);
                    self.gfx.draw_to((x0 + w) as i64, (y0 + h) as i64, 0);
                    self.gfx.draw_to(x0 as i64, (y0 + h) as i64, 0);
                    self.gfx.draw_to(x0 as i64, y0 as i64, 0);
                }
                Ok(Flow::Next)
            }
            Stmt::Origin { x, y } => {
                let x = self.eval(x)?.as_int()?;
                let y = self.eval(y)?.as_int()?;
                self.gfx.origin_x = x;
                self.gfx.origin_y = y;
                Ok(Flow::Next)
            }
            Stmt::Print { items, newline } => {
                let text = self.render_print(items, *newline, true)?;
                self.tab_row += text.matches('\n').count() as i64;
                self.out(text.as_bytes());
                Ok(Flow::Next)
            }
            Stmt::PrintHash {
                channel,
                items,
                newline,
            } => {
                let channel = self.eval(channel)?.as_int()?;
                let text = self.render_print(items, *newline, false)?;
                let handle = u32::try_from(channel).map_err(|_| BasicError::new("Bad channel"))?;
                self.files
                    .write(handle, text.as_bytes())
                    .map_err(|e| match e {
                        FileError::BadHandle => BasicError::new("Bad channel"),
                        FileError::Io | FileError::AccessDenied => BasicError::new("Access denied"),
                    })?;
                Ok(Flow::Next)
            }
            Stmt::MidAssign {
                target,
                start,
                len,
                value,
            } => {
                let start = self.eval(start)?.as_int()?;
                let length = match len {
                    Some(expr) => Some(self.eval(expr)?.as_int()?),
                    None => None,
                };
                let replacement = self.eval(value)?.as_str();
                let old = self.eval(target)?.as_str();
                let mut chars: Vec<char> = old.chars().collect();
                let pos = (start - 1).max(0) as usize;
                // BBC rule: substring assignment never changes the
                // target length. The Python reference defaults the
                // length to len(replacement) (growing the string);
                // the correct default is the remaining length.
                let seg_len = length
                    .map(|n| n.max(0) as usize)
                    .unwrap_or_else(|| chars.len().saturating_sub(pos));
                if pos > chars.len() {
                    chars.resize(pos, ' ');
                }
                let repl: Vec<char> = replacement.chars().collect();
                for k in 0..seg_len.min(repl.len()) {
                    if pos + k < chars.len() {
                        chars[pos + k] = repl[k];
                    } else {
                        chars.push(repl[k]);
                    }
                }
                let new_value: String = chars.iter().collect();
                match &**target {
                    Expr::Var(name) => {
                        self.set_var(name, Value::Str(new_value))?;
                    }
                    Expr::Call(name, indices) => {
                        self.assign_input_value(name, indices, Value::Str(new_value))?;
                    }
                    _ => return Err(BasicError::new("Mistake")),
                }
                Ok(Flow::Next)
            }
            Stmt::Assign {
                name,
                indices,
                value,
            } => {
                let value = self.eval(value)?;
                if indices.is_empty() {
                    // Unqualified property assignment inside WITH/ME.
                    let upper = name.to_ascii_uppercase();
                    let prop_obj = if !self.shadowed(&upper) {
                        self.member_object().filter(|obj| {
                            let in_fields = match obj {
                                Value::Obj(data) => {
                                    data.borrow().fields.borrow().contains_key(&upper)
                                }
                                _ => false,
                            };
                            !in_fields
                                && obj.obj_class().is_some_and(|class| {
                                    self.classes
                                        .get(&class)
                                        .is_some_and(|cls| cls.props.contains(&upper))
                                })
                        })
                    } else {
                        None
                    };
                    match prop_obj {
                        Some(obj) => {
                            self.call_method(obj, &format!("{upper}#SET"), &[value])?;
                        }
                        None => self.set_var(name, value)?,
                    }
                } else {
                    let idx = self.eval_indices(indices)?;
                    let value = self.coerce_index_value(name, value);
                    let array = self
                        .arrays
                        .get_mut(name)
                        .ok_or_else(|| BasicError::new("Bad subscript"))?;
                    array.set(&idx, value)?;
                }
                Ok(Flow::Next)
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                // A NEXT in an inline branch exits the current loop
                // iteration (BBC semantics; the Python reference
                // rejects this form with Mistake - divergence noted).
                // Loops opening and closing inside the branch run
                // list-locally (see exec_inline_block). A false inner
                // IF signals ExitKind::Else (BBC: skip to the first
                // ELSE on the line); catch it here and run this
                // IF's else_body.
                if self.eval(cond)?.truthy() {
                    match self.exec_inline_block(then_body, line_index, stmt_index + 1)? {
                        Flow::Exit(ExitKind::Else) if !else_body.is_empty() => self
                            .exec_inline_block(
                                else_body,
                                line_index,
                                stmt_index + 1 + then_body.len(),
                            ),
                        other => Ok(other),
                    }
                } else {
                    self.exec_inline_block(else_body, line_index, stmt_index + 1 + then_body.len())
                }
            }
            Stmt::For {
                var,
                start,
                end,
                step,
            } => self.exec_for(var, start, end, step.as_ref(), line_index, stmt_index),
            Stmt::Swap(a, b) => {
                let av = self.get_var(a)?;
                let bv = self.get_var(b)?;
                self.set_var(a, bv)?;
                self.set_var(b, av)?;
                Ok(Flow::Next)
            }
            Stmt::SwapArray {
                left_name,
                left_indices,
                right_name,
                right_indices,
            } => {
                let left_indices = self.eval_indices(left_indices)?;
                let right_indices = self.eval_indices(right_indices)?;
                let left_key = left_name.to_ascii_uppercase();
                let right_key = right_name.to_ascii_uppercase();
                let left_value = self
                    .arrays
                    .get(&left_key)
                    .ok_or_else(|| BasicError::new("No such array"))?
                    .get(&left_indices)?;
                let right_value = self
                    .arrays
                    .get(&right_key)
                    .ok_or_else(|| BasicError::new("No such array"))?
                    .get(&right_indices)?;
                self.arrays
                    .get_mut(&left_key)
                    .ok_or_else(|| BasicError::new("No such array"))?
                    .set(&left_indices, right_value)?;
                self.arrays
                    .get_mut(&right_key)
                    .ok_or_else(|| BasicError::new("No such array"))?
                    .set(&right_indices, left_value)?;
                Ok(Flow::Next)
            }
            Stmt::Local(names) => {
                self.localize_names(names)?;
                Ok(Flow::Next)
            }
            Stmt::Private(names) => {
                self.localize_private(names)?;
                Ok(Flow::Next)
            }
            Stmt::OnError { handler, local } => {
                if *local {
                    self.save_error_for_frame();
                }
                self.on_error_prev = self.on_error.clone();
                self.on_error_local = *local;
                self.on_error = Some(handler.clone());
                Ok(Flow::Next)
            }
            Stmt::OnErrorOff => {
                self.on_error = None;
                self.on_error_local = false;
                Ok(Flow::Next)
            }
            Stmt::RestoreError => {
                self.on_error = self.on_error_prev.clone();
                self.on_error_local = false;
                Ok(Flow::Next)
            }
            Stmt::OnDispatch {
                index,
                gosub,
                targets,
            } => {
                let sel = self.eval(index)?.as_int()?;
                if sel >= 1 && (sel as usize) <= targets.len() {
                    let target = self.eval(&targets[(sel - 1) as usize])?.as_int()? as u32;
                    if *gosub {
                        let target_index = self
                            .program()
                            .index_of(target)
                            .ok_or_else(|| BasicError::new(format!("No such line {}", target)))?;
                        self.enter_call()?;
                        let result =
                            self.exec_lines(target_index, self.program().lines.len(), true);
                        self.leave_call();
                        match result? {
                            Flow::Return | Flow::Next => Ok(Flow::Next),
                            other => Ok(other),
                        }
                    } else {
                        if self.program().index_of(target).is_none() {
                            return Err(BasicError::new(format!("No such line {}", target)));
                        }
                        Ok(Flow::Goto(target))
                    }
                } else {
                    Ok(Flow::Next)
                }
            }
            Stmt::Error { code, message } => {
                let code = match code {
                    Some(expr) => self.eval(expr)?.as_int()?,
                    None => 0,
                };
                let message = self.eval(message)?.as_str();
                Err(BasicError::new(message).with_code(code))
            }
            Stmt::Case(expr) => self.exec_case(expr, line_index),
            Stmt::When { .. } | Stmt::Otherwise { .. } | Stmt::EndCase => Ok(Flow::Next),
            Stmt::IfBlock { cond } => self.exec_if_block(cond, line_index),
            Stmt::Else | Stmt::ElseWithIf(_) | Stmt::EndIf => Ok(Flow::Next),
            Stmt::Next(_) => Ok(Flow::Exit(ExitKind::Next)),
            Stmt::While(cond) => self.exec_while(cond, line_index, stmt_index),
            Stmt::EndWhile => Ok(Flow::Next),
            Stmt::Repeat => self.exec_repeat(line_index, stmt_index),
            Stmt::Until(_) => Ok(Flow::Next),
            Stmt::Goto(line) => {
                if self.program().index_of(*line).is_none() {
                    return Err(BasicError::new(format!("No such line {}", line)));
                }
                Ok(Flow::Goto(*line))
            }
            Stmt::Gosub(line) => {
                let target = self
                    .program()
                    .index_of(*line)
                    .ok_or_else(|| BasicError::new(format!("No such line {}", line)))?;
                self.enter_call()?;
                let result = self.exec_lines(target, self.program().lines.len(), true);
                self.leave_call();
                match result? {
                    Flow::Return => Ok(Flow::Next),
                    // Ran off the end of the program inside the
                    // subroutine without RETURN: the program ends
                    // (BBC), it does not resume at the caller.
                    Flow::Next => Ok(Flow::End),
                    other => Ok(other),
                }
            }
            Stmt::Return => Ok(Flow::Return),
            Stmt::Exit(kind) => {
                if kind == "PROC" || kind == "FN" || kind == "PROC/FN" {
                    Ok(Flow::Return)
                } else {
                    Ok(Flow::Exit(ExitKind::from_name(kind)))
                }
            }
            Stmt::ReturnValue(expr) => {
                self.return_value = Some(self.eval(expr)?);
                Ok(Flow::Return)
            }
            Stmt::Def { body, .. } => {
                // One-line definitions (ENDPROC among the same-line
                // body statements): falling through skips the rest
                // of this line, like a bare DEF line skip.
                if stmts_contain_enddef(body) {
                    return Ok(Flow::Next);
                }
                let end = self
                    .functions
                    .values()
                    .find(|def| def.start == line_index)
                    .map(|def| def.end)
                    .unwrap_or(line_index);
                match self.program().line_number(end + 1) {
                    Some(line) => Ok(Flow::Goto(line)),
                    None => Ok(Flow::End),
                }
            }
            Stmt::EndDef => Ok(Flow::Return),
            Stmt::ProcCall {
                name,
                args,
                ret_args,
            } => self.call_proc(name, args, ret_args),
            Stmt::Data(_) => Ok(Flow::Next),
            Stmt::Read(names) => {
                for name in names {
                    let (_, value) = self
                        .data
                        .get(self.data_pos)
                        .cloned()
                        .ok_or_else(|| BasicError::new("No more DATA"))?;
                    self.data_pos += 1;
                    self.set_var(name, value)?;
                }
                Ok(Flow::Next)
            }
            Stmt::Library(_) => Err(BasicError::new(
                "LIBRARY requires the file loader (run_file)",
            )),
            Stmt::Use { .. } => Err(BasicError::new("USE requires the file loader (run_file)")),
            Stmt::Restore(target) => {
                self.data_pos = match target {
                    Some(expr) => {
                        let line = self.eval(expr)?.as_num()? as u32;
                        self.data
                            .iter()
                            .position(|(data_line, _)| *data_line >= line)
                            .unwrap_or(self.data.len())
                    }
                    None => 0,
                };
                Ok(Flow::Next)
            }
            Stmt::End | Stmt::Stop => Ok(Flow::End),
            Stmt::Dim(defs) => {
                for (name, dims) in defs {
                    let sizes = self.eval_indices(dims)?;
                    self.arrays.insert(
                        name.to_ascii_uppercase(),
                        Array::new(&sizes, name.ends_with('$')),
                    );
                }
                Ok(Flow::Next)
            }
            Stmt::DimBytes(defs) => {
                for (name, size_expr) in defs {
                    if name.ends_with('$') {
                        return Err(BasicError::new("Mistake"));
                    }
                    let size = self.eval(size_expr)?.as_int()?;
                    if size <= 0 {
                        return Err(BasicError::new("Bad subscript"));
                    }
                    let addr = self.asm_next;
                    if addr + size > 0x10000 {
                        return Err(BasicError::new("No room"));
                    }
                    for offset in 0..size {
                        self.mem[(addr + offset) as usize] = 0;
                    }
                    self.asm_next = addr + size;
                    self.set_var(name, Value::Num(addr as f64))?;
                }
                Ok(Flow::Next)
            }
            Stmt::Input(items) => {
                // Original model: prompts print verbatim, each
                // physical line is split on commas into a field queue
                // (a "? " marker precedes every line read), and fields
                // are coerced per variable type.
                let mut fields: VecDeque<String> = VecDeque::new();
                for (prompt, name, indices) in items {
                    if let Some(prompt) = prompt {
                        self.out(prompt.as_bytes());
                    }
                    if fields.is_empty() {
                        self.out(b"? ");
                        let line = self.input_line()?.unwrap_or_default();
                        fields = line
                            .split(',')
                            .map(|field| field.trim().to_string())
                            .collect();
                    }
                    let token = fields.pop_front().unwrap_or_default();
                    let value = if name.ends_with('$') {
                        Value::Str(token)
                    } else if name.ends_with('%') {
                        let n: f64 = token
                            .parse()
                            .map_err(|_| BasicError::new("Type mismatch"))?;
                        if !n.is_finite() {
                            return Err(BasicError::new("Type mismatch"));
                        }
                        Value::Num(floor_f64(n + 0.5))
                    } else {
                        let n: f64 = token
                            .parse()
                            .map_err(|_| BasicError::new("Type mismatch"))?;
                        if !n.is_finite() {
                            return Err(BasicError::new("Type mismatch"));
                        }
                        Value::Num(n)
                    };
                    self.assign_input_value(name, indices, value)?;
                }
                Ok(Flow::Next)
            }
            Stmt::InputHash { channel, names } => {
                let channel = self.eval(channel)?.as_int()?;
                let handle = u32::try_from(channel).map_err(|_| BasicError::new("Bad channel"))?;
                for (name, indices) in names {
                    let buffer = self.file_input_buf.entry(handle).or_default();
                    if buffer.is_empty() {
                        let line = match self.files.read_line(handle) {
                            Ok(Some(line)) => line,
                            Ok(None) => return Err(BasicError::new("No more DATA")),
                            Err(FileError::BadHandle) => {
                                return Err(BasicError::new("Bad channel"))
                            }
                            Err(FileError::Io) | Err(FileError::AccessDenied) => {
                                return Err(BasicError::new("Cannot read file"))
                            }
                        };
                        *buffer = line
                            .trim_end_matches(['\n', '\r'])
                            .split(',')
                            .map(|field| field.trim().to_string())
                            .collect();
                    }
                    let token = buffer.pop_front().unwrap_or_default();
                    let value = if name.ends_with('$') {
                        Value::Str(token)
                    } else {
                        Value::Num(token.parse::<f64>().unwrap_or(0.0))
                    };
                    self.assign_input_value(name, indices, value)?;
                }
                Ok(Flow::Next)
            }
            Stmt::LineInput { channel, targets } => {
                for (name, indices) in targets {
                    let line = match channel {
                        Some(chan_expr) => {
                            let handle = u32::try_from(self.eval(chan_expr)?.as_int()?)
                                .map_err(|_| BasicError::new("Bad channel"))?;
                            match self.files.read_line(handle) {
                                Ok(Some(raw)) => raw.trim_end_matches(['\n', '\r']).to_string(),
                                Ok(None) => return Err(BasicError::new("No more DATA")),
                                Err(FileError::BadHandle) => {
                                    return Err(BasicError::new("Bad channel"))
                                }
                                Err(FileError::Io) | Err(FileError::AccessDenied) => {
                                    return Err(BasicError::new("Cannot read file"))
                                }
                            }
                        }
                        None => self.input_line()?.unwrap_or_default(),
                    };
                    if channel.is_some() && !name.ends_with('$') {
                        return Err(BasicError::new("Type mismatch"));
                    }
                    if indices.is_empty() {
                        self.set_var(name, Value::Str(line))?;
                    } else {
                        let idx = self.eval_indices(indices)?;
                        let value = self.coerce_index_value(name, Value::Str(line));
                        let array = self
                            .arrays
                            .get_mut(&name.to_ascii_uppercase())
                            .ok_or_else(|| BasicError::new("Bad subscript"))?;
                        array.set(&idx, value)?;
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::Randomize(seed) => {
                match seed {
                    Some(expr) => {
                        let n = self.eval(expr)?.as_int()? as u64;
                        self.rng = splitmix64(n ^ 0x9E37_79B9_7F4A_7C15);
                        if self.rng == 0 {
                            self.rng = 0x5EED_1234_ABCD_0001;
                        }
                    }
                    None => {
                        #[cfg(feature = "std")]
                        {
                            let nanos = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_nanos() as u64)
                                .unwrap_or(0);
                            self.rng = splitmix64(nanos ^ 0xA076_1D64_78BD_642F);
                            if self.rng == 0 {
                                self.rng = 0x5EED_1234_ABCD_0001;
                            }
                        }
                        #[cfg(not(feature = "std"))]
                        {
                            self.rng = 0x5EED_1234_ABCD_0001;
                        }
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::HwClose(handle_expr) => {
                let handle = self.eval(handle_expr)?.as_int()?;
                self.hw_handles.remove(&handle);
                Ok(Flow::Next)
            }
            Stmt::Vdu(codes) => {
                let mut values: Vec<i64> = Vec::with_capacity(codes.len());
                for expr in codes {
                    values.push(self.eval(expr)?.as_int()?);
                }
                self.vdu(&values)?;
                Ok(Flow::Next)
            }
            Stmt::HwCall(args) => {
                // Hosted fake hardware bridge (see hw_command).
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.eval(arg)?);
                }
                self.hw_command(&values)?;
                Ok(Flow::Next)
            }
            Stmt::BputHash { channel, bytes } => {
                let handle = u32::try_from(self.eval(channel)?.as_int()?)
                    .map_err(|_| BasicError::new("Bad channel"))?;
                for byte_expr in bytes {
                    let byte = (self.eval(byte_expr)?.as_int()? & 0xFF) as u8;
                    self.files.write_byte(handle, byte).map_err(|e| match e {
                        FileError::BadHandle => BasicError::new("Bad channel"),
                        FileError::Io | FileError::AccessDenied => BasicError::new("Access denied"),
                    })?;
                }
                Ok(Flow::Next)
            }
            Stmt::PtrHashAssign { channel, value } => {
                let handle = u32::try_from(self.eval(channel)?.as_int()?)
                    .map_err(|_| BasicError::new("Bad channel"))?;
                let pos = self.eval(value)?.as_int()?;
                self.files.seek(handle, pos).map_err(|e| match e {
                    FileError::BadHandle => BasicError::new("Bad channel"),
                    FileError::Io | FileError::AccessDenied => BasicError::new("Bad number"),
                })?;
                Ok(Flow::Next)
            }
            Stmt::GetHash {
                channel,
                name,
                indices,
            } => {
                let handle = u32::try_from(self.eval(channel)?.as_int()?)
                    .map_err(|_| BasicError::new("Bad channel"))?;
                let map_read_err = |e: FileError| match e {
                    FileError::BadHandle => BasicError::new("Bad channel"),
                    FileError::Io | FileError::AccessDenied => BasicError::new("Access denied"),
                };
                let mut bytes: Vec<u8> = Vec::new();
                loop {
                    match self.files.read_byte(handle).map_err(map_read_err)? {
                        None => break,
                        Some(b'\r') => {
                            // Consume the LF of a CRLF pair as one break.
                            match self.files.read_byte(handle).map_err(map_read_err)? {
                                Some(b'\n') | None => {}
                                Some(_) => {
                                    let pos = self.files.tell(handle).map_err(map_read_err)?;
                                    self.files.seek(handle, pos - 1).map_err(map_read_err)?;
                                }
                            }
                            break;
                        }
                        Some(b'\n') => break,
                        Some(b) => bytes.push(b),
                    }
                }
                let text: String = bytes.iter().map(|b| *b as char).collect();
                self.assign_input_value(name, indices, Value::Str(text))?;
                Ok(Flow::Next)
            }
            Stmt::PutHash { channel, value } => {
                let handle = u32::try_from(self.eval(channel)?.as_int()?)
                    .map_err(|_| BasicError::new("Bad channel"))?;
                let text = match self.eval(value)? {
                    Value::Str(s) => s,
                    _ => return Err(BasicError::new("Type mismatch")),
                };
                let bytes: Vec<u8> = text
                    .chars()
                    .map(|c| if (c as u32) <= 0xFF { c as u8 } else { b'?' })
                    .collect();
                self.files.write(handle, &bytes).map_err(|e| match e {
                    FileError::BadHandle => BasicError::new("Bad channel"),
                    FileError::Io | FileError::AccessDenied => BasicError::new("Access denied"),
                })?;
                Ok(Flow::Next)
            }
            Stmt::Cpu(name) => {
                match name.as_deref() {
                    None => {
                        let current = match self.asm_cpu {
                            Some(AsmCpu::M6502) => "6502",
                            Some(AsmCpu::Z80) => "Z80",
                            Some(AsmCpu::X86) => "8086",
                            Some(AsmCpu::Arm(1)) => "ARMv1",
                            Some(AsmCpu::Arm(2)) => "ARMv2",
                            Some(AsmCpu::Arm(_)) => "ARMv3",
                            None => "none",
                        };
                        self.out(format!("CPU {current}\n").as_bytes());
                    }
                    Some(n) if n == "?" || n == "LIST" => {
                        self.console
                            .write(b"CPUs: 6502 8086 ARMv1 ARMv2 ARMv3 Z80\n");
                    }
                    Some(n) => match n {
                        "6502" | "6502A" => {
                            self.asm_cpu = Some(AsmCpu::M6502);
                        }
                        "Z80" | "Z80A" | "Z800" | "Z180" | "Z280" | "EZ80" | "HD64180"
                        | "Z80180" => {
                            self.asm_cpu = Some(AsmCpu::Z80);
                        }
                        "8086" | "8088" | "X86-16" | "X86_16" => {
                            self.asm_cpu = Some(AsmCpu::X86);
                        }
                        "ARM1" | "ARMV1" => {
                            self.asm_cpu = Some(AsmCpu::Arm(1));
                        }
                        "ARM2" | "ARMV2" => {
                            self.asm_cpu = Some(AsmCpu::Arm(2));
                        }
                        "ARM3" | "ARMV3" => {
                            self.asm_cpu = Some(AsmCpu::Arm(3));
                        }
                        _ => return Err(BasicError::new("Bad CPU")),
                    },
                }
                Ok(Flow::Next)
            }
            Stmt::Call(expr) => {
                let value = self.eval(expr)?;
                match value {
                    Value::Obj(_) => Err(BasicError::new("Type mismatch")),
                    Value::Str(_) => Err(BasicError::new("CALL string not supported")),
                    Value::Num(n) => {
                        self.run_native_code(n as i64)?;
                        Ok(Flow::Next)
                    }
                }
            }
            Stmt::Asm { addr, lines } => {
                if self.asm_cpu.is_none() {
                    return Err(BasicError::new("No CPU selected"));
                }
                let target = match addr {
                    Some(expr) => self.eval(expr)?.as_int()?,
                    None => self.p_percent,
                };
                let bytes = match self.asm_cpu {
                    Some(AsmCpu::M6502) => assemble_6502(lines, target as u16),
                    Some(AsmCpu::Z80) => assemble_z80(lines, target as u16),
                    Some(AsmCpu::X86) => assemble_8086(lines, target as u16),
                    Some(AsmCpu::Arm(_)) => assemble_arm(lines, target as u16),
                    None => unreachable!("checked above"),
                }
                .map_err(BasicError::new)?;
                for (offset, byte) in bytes.iter().enumerate() {
                    let index = (target as usize + offset) & 0xFFFF;
                    self.mem[index] = *byte;
                }
                self.p_percent = target + bytes.len() as i64;
                Ok(Flow::Next)
            }
            Stmt::Poke { width, addr, value } => {
                let base = self.eval(addr)?.as_int()? as u16;
                if *width == 0 {
                    let text = self.eval(value)?.as_str();
                    let mut offset = 0u16;
                    for b in text.bytes() {
                        self.mem[base.wrapping_add(offset) as usize] = b;
                        offset = offset.wrapping_add(1);
                    }
                    // BBC $ stores are CR-terminated (13), as in the
                    // Python reference (assign.py).
                    self.mem[base.wrapping_add(offset) as usize] = 13;
                    return Ok(Flow::Next);
                }
                let stored = self.eval(value)?.as_int()? as u64;
                self.mem[base as usize] = (stored & 0xFF) as u8;
                if *width == 4 {
                    for i in 1..4u16 {
                        self.mem[base.wrapping_add(i) as usize] =
                            ((stored >> (8 * i)) & 0xFF) as u8;
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::CloseHash(channel) => {
                let channel = self.eval(channel)?.as_int()?;
                if channel == 0 {
                    self.files.close_all();
                } else {
                    let handle =
                        u32::try_from(channel).map_err(|_| BasicError::new("Bad channel"))?;
                    if !self.files.close(handle) {
                        return Err(BasicError::new("Bad channel"));
                    }
                }
                Ok(Flow::Next)
            }
        }
    }

    fn exec_case(&mut self, expr: &Expr, line_index: usize) -> Result<Flow> {
        let selector = self.eval(expr)?;
        let (clauses, end_index) = self.find_case_parts(line_index)?;
        for (position, clause_index) in clauses.iter().enumerate() {
            let next = clauses.get(position + 1).copied().unwrap_or(end_index);
            let body_start = clause_index + 1;
            let clause_stmt = self.program().lines[*clause_index].statements[0].clone();
            match &clause_stmt {
                Stmt::When { tests, body } => {
                    let mut matched = false;
                    for test in tests {
                        if self.case_matches(test, &selector)? {
                            matched = true;
                            break;
                        }
                    }
                    if matched {
                        for (pos, stmt) in body.iter().enumerate() {
                            match self.exec_stmt(stmt, *clause_index, pos + 1)? {
                                Flow::Next => {}
                                other => return Ok(other),
                            }
                        }
                        match self.exec_lines(body_start, next, true)? {
                            Flow::Next => {}
                            other => return Ok(other),
                        }
                        return self.after_index(end_index);
                    }
                }
                Stmt::Otherwise { body } => {
                    for (pos, stmt) in body.iter().enumerate() {
                        match self.exec_stmt(stmt, *clause_index, pos + 1)? {
                            Flow::Next => {}
                            other => return Ok(other),
                        }
                    }
                    match self.exec_lines(body_start, next, true)? {
                        Flow::Next => {}
                        other => return Ok(other),
                    }
                    return self.after_index(end_index);
                }
                _ => {}
            }
        }
        self.after_index(end_index)
    }

    fn find_case_parts(&self, start: usize) -> Result<(Vec<usize>, usize)> {
        let mut depth = 0i32;
        let mut clauses = Vec::new();
        for (index, line) in self.program().lines.iter().enumerate().skip(start) {
            for stmt in line.statements.iter() {
                match stmt {
                    Stmt::Case(_) => depth += 1,
                    Stmt::When { .. } | Stmt::Otherwise { .. } if depth == 1 => clauses.push(index),
                    Stmt::EndCase => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok((clauses, index));
                        }
                    }
                    _ => {}
                }
            }
        }
        Err(BasicError::new("Mistake"))
    }

    fn case_matches(&mut self, test: &CaseTest, selector: &Value) -> Result<bool> {
        match test {
            CaseTest::Value(expr) => {
                let value = self.eval(expr)?;
                Ok(compare(&value, selector)? == core::cmp::Ordering::Equal)
            }
            CaseTest::Range(start, end) => {
                let start = self.eval(start)?;
                let end = self.eval(end)?;
                Ok(compare(&start, selector)? != core::cmp::Ordering::Greater
                    && compare(selector, &end)? != core::cmp::Ordering::Greater)
            }
            CaseTest::Compare(op, expr) => {
                let value = self.eval(expr)?;
                let ordering = compare(selector, &value)?;
                Ok(match op {
                    BinOp::Eq => ordering == core::cmp::Ordering::Equal,
                    BinOp::Ne => ordering != core::cmp::Ordering::Equal,
                    BinOp::Lt => ordering == core::cmp::Ordering::Less,
                    BinOp::Le => ordering != core::cmp::Ordering::Greater,
                    BinOp::Gt => ordering == core::cmp::Ordering::Greater,
                    BinOp::Ge => ordering != core::cmp::Ordering::Less,
                    _ => false,
                })
            }
        }
    }

    fn after_index(&self, index: usize) -> Result<Flow> {
        match self.program().line_number(index + 1) {
            Some(line) => Ok(Flow::Goto(line)),
            None => Ok(Flow::End),
        }
    }

    /// Saves the current ON ERROR triple into the top frame (once),
    /// mirroring `LOCAL ERROR` / `ON ERROR LOCAL` in the original.
    fn save_error_for_frame(&mut self) {
        if let Some(slot) = self.error_saves.last_mut() {
            if slot.is_none() {
                *slot = Some((
                    self.on_error.clone(),
                    self.on_error_local,
                    self.on_error_prev.clone(),
                ));
            }
        }
    }

    /// Takes the top frame's saved ON ERROR triple (if any) and
    /// installs it as the current handler state.
    fn restore_error_from_frame_save(&mut self) {
        if let Some(Some((handler, local, prev))) = self.error_saves.last_mut().map(|s| s.take()) {
            self.on_error = handler;
            self.on_error_local = local;
            self.on_error_prev = prev;
        }
    }

    fn localize_names(&mut self, names: &[String]) -> Result<()> {
        if self.frames.is_empty() {
            return Err(BasicError::new("Mistake"));
        }
        // LOCAL ERROR / LOCAL DATA save runtime state into the frame
        // instead of creating local variables of those names.
        for name in names {
            match name.to_ascii_uppercase().as_str() {
                "ERROR" => self.save_error_for_frame(),
                "DATA" => {
                    if let Some(slot) = self.data_saves.last_mut() {
                        if slot.is_none() {
                            *slot = Some((self.data_pos, self.data.clone()));
                        }
                    }
                }
                _ => {}
            }
        }
        let mut saved = Vec::with_capacity(names.len());
        for name in names {
            let key = name.to_ascii_uppercase();
            if key == "ERROR" || key == "DATA" {
                continue;
            }
            saved.push((key.clone(), self.vars.get(&key).cloned()));
            self.vars.insert(key, Value::default_for_name(name));
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.extend(saved);
        }
        if let Some(top) = self.local_shadow.last_mut() {
            let top = Rc::make_mut(top);
            for name in names {
                let key = name.to_ascii_uppercase();
                if key != "ERROR" && key != "DATA" && !top.iter().any(|n| &**n == key.as_str()) {
                    top.push(Rc::from(key.as_str()));
                }
            }
        }
        Ok(())
    }

    fn localize_private(&mut self, names: &[String]) -> Result<()> {
        // Persistent per-definition PRIVATE storage (mirrors SOPHIE's
        // private_store): values survive across calls and are restored into
        // the variable map on entry; the overwritten globals are saved in the
        // current frame and restored on exit, when current values are written
        // back to the persistent store.
        if self.frames.is_empty() {
            return Err(BasicError::new("Mistake"));
        }
        let Some(key) = self.call_stack.last().cloned() else {
            return Err(BasicError::new("Mistake"));
        };
        let recursive_activation = self.call_stack[..self.call_stack.len() - 1]
            .iter()
            .any(|active| active == &key);
        for name in names {
            let var_key = name.to_ascii_uppercase();
            if self
                .private_calls
                .last()
                .is_some_and(|active| active.contains(&var_key))
            {
                continue;
            }
            let existed = self
                .private_store
                .get(&key)
                .is_some_and(|store| store.contains_key(&var_key));
            if existed && recursive_activation {
                // Sync the enclosing activation's current value into the
                // shared store before loading it for this activation.
                if let Some(current) = self.vars.get(&var_key).cloned() {
                    self.private_store
                        .get_mut(&key)
                        .unwrap()
                        .insert(var_key.clone(), current);
                }
            }
            let saved_value = self.vars.get(&var_key).cloned();
            self.frames
                .last_mut()
                .unwrap()
                .push((var_key.clone(), saved_value));
            self.private_calls.last_mut().unwrap().push(var_key.clone());
            let store = self.private_store.entry(key.clone()).or_default();
            let value = store
                .entry(var_key.clone())
                .or_insert_with(|| Value::default_for_name(name))
                .clone();
            self.vars.insert(var_key, value);
        }
        Ok(())
    }

    fn restore_frame(&mut self) {
        // Write back this activation's PRIVATE values to the persistent
        // per-definition store before saved globals are restored below.
        let private_names = self.private_calls.last().cloned().unwrap_or_default();
        let recursive_activation = self.call_stack.last().is_some_and(|key| {
            self.call_stack[..self.call_stack.len() - 1]
                .iter()
                .any(|active| active == key)
        });
        if let (Some(key), Some(names)) = (self.call_stack.last(), self.private_calls.last()) {
            if let Some(store) = self.private_store.get_mut(key) {
                for name in names.iter() {
                    if let Some(value) = self.vars.get(name).cloned() {
                        store.insert(name.clone(), value);
                    }
                }
            }
        }
        self.private_calls.pop();
        if let Some(Some((handler, local, prev))) = self.error_saves.pop() {
            self.on_error = handler;
            self.on_error_local = local;
            self.on_error_prev = prev;
        }
        if let Some(Some((pos, data))) = self.data_saves.pop() {
            self.data_pos = pos;
            self.data = data;
        }
        if let Some(frame) = self.frames.pop() {
            for (name, old) in frame.into_iter().rev() {
                // A recursive PRIVATE activation shares the per-definition
                // store with its caller: leave the shared current value in
                // place on exit instead of restoring the entry snapshot.
                // The outermost activation restores the global as usual.
                if recursive_activation && private_names.contains(&name) {
                    continue;
                }
                match old {
                    Some(value) => {
                        self.vars.insert(name, value);
                    }
                    None => {
                        self.vars.remove(&name);
                    }
                }
            }
        }
    }

    fn exec_if_block(&mut self, cond: &Expr, line_index: usize) -> Result<Flow> {
        let (else_index, end_index) = self.find_if_parts(line_index)?;
        let branch = if self.eval(cond)?.truthy() {
            (line_index + 1, else_index.unwrap_or(end_index))
        } else {
            match else_index {
                Some(index) => {
                    // ELSE IF on the else line: evaluate its condition
                    // in turn (recursing for block form, which shares
                    // this construct's ENDIF).
                    let nested =
                        self.program().lines[index]
                            .statements
                            .iter()
                            .find_map(|s| match s {
                                Stmt::ElseWithIf(inner) => Some((**inner).clone()),
                                _ => None,
                            });
                    if let Some(inner) = nested {
                        return self.exec_else_if(&inner, index, end_index);
                    }
                    (index + 1, end_index)
                }
                None => (end_index, end_index),
            }
        };
        if branch.0 < branch.1 {
            match self.exec_lines(branch.0, branch.1, true)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        match self.program().line_number(end_index + 1) {
            Some(line) => Ok(Flow::Goto(line)),
            None => Ok(Flow::End),
        }
    }

    fn else_line_stmt_index(&self, else_index: usize) -> usize {
        self.program().lines[else_index]
            .statements
            .iter()
            .position(|stmt| matches!(stmt, Stmt::ElseWithIf(_)))
            .unwrap_or(0)
    }

    fn exec_else_if(&mut self, inner: &Stmt, else_index: usize, end_index: usize) -> Result<Flow> {
        match inner {
            Stmt::IfBlock { cond } => self.exec_if_block(cond, else_index),
            other => {
                match self.exec_stmt(other, else_index, self.else_line_stmt_index(else_index))? {
                    Flow::Next => match self.program().line_number(end_index + 1) {
                        Some(line) => Ok(Flow::Goto(line)),
                        None => Ok(Flow::End),
                    },
                    flow => Ok(flow),
                }
            }
        }
    }

    fn find_if_parts(&self, start: usize) -> Result<(Option<usize>, usize)> {
        // Called on an ELSE IF line itself: its inner IF is the subject
        // and the shared ENDIF closes it, so start at depth 1.
        let mut depth = if self.program().lines.get(start).is_some_and(|line| {
            line.statements
                .iter()
                .any(|s| matches!(s, Stmt::ElseWithIf(_)))
        }) {
            1
        } else {
            0
        };
        let mut else_index = None;
        for (index, line) in self.program().lines.iter().enumerate().skip(start) {
            for stmt in line.statements.iter() {
                match stmt {
                    Stmt::IfBlock { .. } => depth += 1,
                    Stmt::ElseWithIf(_) if depth == 1 => {
                        if index != start && else_index.is_none() {
                            else_index = Some(index);
                        }
                    }
                    Stmt::Else if depth == 1 => {
                        if else_index.is_none() {
                            else_index = Some(index);
                        }
                    }
                    Stmt::EndIf => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok((else_index, index));
                        }
                    }
                    _ => {}
                }
            }
        }
        Err(BasicError::new("Mistake"))
    }

    fn call_proc(
        &mut self,
        name: &str,
        args: &[Expr],
        ret_args: &[Option<String>],
    ) -> Result<Flow> {
        // Object method statement: obj.method(args) / SUPER.m() / ME.m().
        // Library aliases keep their dotted-name resolution below.
        if name.contains('.') {
            let base = name.split('.').next().unwrap_or("");
            if base.eq_ignore_ascii_case("SUPER")
                || base.eq_ignore_ascii_case("ME")
                || self.dotted_object_base(base).is_some()
            {
                self.call_dotted(name, args)?;
                return Ok(Flow::Next);
            }
        }
        let lookup = fn_key_cow(name);
        if !self.functions.contains_key(&*lookup) && !self.shadowed(&lookup) {
            // Unqualified call to a method of the current object
            // (including inherited methods, copied down at class
            // registration).
            self.ensure_classes()?;
            if let Some(obj) = self.member_object() {
                let callable = obj.obj_class().is_some_and(|class| {
                    self.classes.get(&class).is_some_and(|cls| {
                        cls.props.contains(&*lookup) || cls.methods.contains_key(&*lookup)
                    })
                });
                if callable {
                    let values = self.eval_args(args)?;
                    self.call_method(obj, &lookup, values.as_slice())?;
                    return Ok(Flow::Next);
                }
            }
        }
        let def = self
            .functions
            .get(&*lookup)
            .cloned()
            .ok_or_else(|| BasicError::new(format!("No such FN/PROC {}", name)))?;
        if args.len() != def.params.len() {
            return Err(BasicError::new("Mistake"));
        }
        let mut values = Vec::with_capacity(args.len());
        let mut outputs = Vec::new();
        for (index, (arg, explicit)) in args.iter().zip(ret_args.iter()).enumerate() {
            let param = &def.params[index];
            let declared = def
                .ret_params
                .iter()
                .any(|name| name.eq_ignore_ascii_case(param));
            let caller = explicit.clone().or_else(|| {
                if declared {
                    if let Expr::Var(caller) = arg {
                        Some(caller.clone())
                    } else {
                        None
                    }
                } else {
                    None
                }
            });
            if let Some(caller) = caller {
                let initial = self
                    .vars
                    .get(&caller.to_ascii_uppercase())
                    .cloned()
                    .unwrap_or_else(|| Value::default_for_name(param));
                outputs.push((index, caller));
                values.push(initial);
            } else {
                values.push(self.eval(arg)?);
            }
        }
        self.run_proc_body(&def, &lookup, &values, outputs)
    }

    /// Calls a PROC by name with already-evaluated argument values
    /// (event handlers and other internal callers).
    fn call_proc_values(&mut self, name: &str, values: &[Value]) -> Result<Flow> {
        let lookup = fn_key_cow(name);
        let def = self
            .functions
            .get(&*lookup)
            .cloned()
            .ok_or_else(|| BasicError::new(format!("No such FN/PROC {}", name)))?;
        if values.len() != def.params.len() {
            return Err(BasicError::new("Mistake"));
        }
        self.run_proc_body(&def, &lookup, values, Vec::new())
    }

    fn run_proc_body(
        &mut self,
        def: &FunctionDef,
        lookup: &str,
        values: &[Value],
        outputs: Vec<(usize, String)>,
    ) -> Result<Flow> {
        self.enter_call()?;
        self.local_shadow.push(def.params.clone());
        let saved = match self.bind_params(&def.params, values) {
            Ok(saved) => saved,
            Err(error) => {
                self.local_shadow.pop();
                self.leave_call();
                return Err(error);
            }
        };
        self.frames.push(Vec::new());
        self.error_saves.push(None);
        self.data_saves.push(None);
        {
            let mut key_string = self.str_pool.pop().unwrap_or_default();
            key_string.clear();
            key_string.push_str(lookup);
            self.call_stack.push((false, key_string));
        }
        self.private_calls.push(Vec::new());
        let result: Result<Flow> = self.exec_def_body(def);
        let mut out_values = Vec::with_capacity(outputs.len());
        for (index, caller) in &outputs {
            let param = &def.params[*index];
            let value = self
                .vars
                .get(&param.to_ascii_uppercase())
                .cloned()
                .unwrap_or_else(|| Value::default_for_name(caller));
            out_values.push((caller.clone(), value));
        }
        self.restore_frame();
        if let Some((_, recycled)) = self.call_stack.pop() {
            self.str_pool.push(recycled);
        }
        self.local_shadow.pop();
        self.leave_call();
        self.restore_params(saved);
        for (caller, value) in out_values {
            self.set_var(&caller, value)?;
        }
        match result? {
            Flow::Return | Flow::Next => Ok(Flow::Next),
            Flow::Exit(ExitKind::Proc | ExitKind::Fn) => Ok(Flow::Next),
            other => Ok(other),
        }
    }

    fn call_fn(&mut self, name: &str, args: &[Expr]) -> Result<Value> {
        let lookup = fn_key_cow(name);
        let def = self
            .functions
            .get(&*lookup)
            .cloned()
            .ok_or_else(|| BasicError::new(format!("No such FN/PROC {}", name)))?;
        if !def.is_fn {
            return Err(BasicError::new("Type mismatch"));
        }
        self.enter_call()?;
        let values = match self.eval_args(args) {
            Ok(values) => values,
            Err(error) => {
                self.leave_call();
                return Err(error);
            }
        };
        self.local_shadow.push(def.params.clone());
        let saved = match self.bind_params(&def.params, values.as_slice()) {
            Ok(saved) => saved,
            Err(error) => {
                self.local_shadow.pop();
                self.leave_call();
                return Err(error);
            }
        };
        self.frames.push(Vec::new());
        self.error_saves.push(None);
        self.data_saves.push(None);
        {
            let mut key_string = self.str_pool.pop().unwrap_or_default();
            key_string.clear();
            key_string.push_str(&lookup);
            self.call_stack.push((true, key_string));
        }
        self.private_calls.push(Vec::new());
        let result = if let Some(inline) = &def.inline {
            self.eval(inline)
        } else {
            // Same-line body statements (DEF FNf(N) IF ...) run first;
            // fall through to the following body lines if they complete.
            let flow: Result<Flow> = self.exec_def_body(&def);
            match flow {
                Ok(Flow::Return | Flow::Next | Flow::Exit(_)) => Ok(self
                    .return_value
                    .take()
                    .unwrap_or_else(|| Value::default_for_name(name))),
                Ok(Flow::Goto(target)) => Err(BasicError::new(format!("GOTO {} from FN", target))),
                Ok(Flow::JumpTo(line_idx, _)) => Err(BasicError::new(format!(
                    "GOTO {} from FN",
                    self.program().line_number(line_idx).unwrap_or(0)
                ))),
                Ok(Flow::End) => Err(BasicError::new("END from FN")),
                Err(error) => Err(error),
            }
        };
        self.restore_frame();
        if let Some((_, recycled)) = self.call_stack.pop() {
            self.str_pool.push(recycled);
        }
        self.local_shadow.pop();
        self.leave_call();
        self.restore_params(saved);
        result
    }

    fn eval_args(&mut self, args: &[Expr]) -> Result<ArgValues> {
        if args.len() <= 4 {
            let mut buf: [Value; 4] = core::array::from_fn(|_| Value::Num(0.0));
            for (index, arg) in args.iter().enumerate() {
                buf[index] = self.eval(arg)?;
            }
            Ok(ArgValues::Small(buf, args.len()))
        } else {
            let mut values = Vec::with_capacity(args.len());
            for arg in args {
                values.push(self.eval(arg)?);
            }
            Ok(ArgValues::Heap(values))
        }
    }

    fn bind_params(
        &mut self,
        params: &[Rc<str>],
        values: &[Value],
    ) -> Result<Vec<(Rc<str>, Option<Value>)>> {
        if params.len() != values.len() {
            return Err(BasicError::new("Mistake"));
        }
        let mut saved = self.saved_pool.pop().unwrap_or_default();
        saved.clear();
        saved.reserve(params.len());
        for (param, value) in params.iter().zip(values.iter()) {
            let old = var_get(&self.vars, param).cloned();
            saved.push((param.clone(), old));
            self.set_var(param, value.clone())?;
        }
        Ok(saved)
    }

    fn restore_params(&mut self, mut saved: Vec<(Rc<str>, Option<Value>)>) {
        while let Some((param, old)) = saved.pop() {
            match old {
                Some(value) => var_insert(&mut self.vars, &param, value),
                None => {
                    self.vars.remove(&*param);
                    if param.bytes().any(|b| b.is_ascii_lowercase()) {
                        self.vars.remove(&param.to_ascii_uppercase());
                    }
                }
            }
        }
        self.saved_pool.push(saved);
    }

    fn find_class_end(&self, start: usize) -> usize {
        let mut depth = 0i32;
        for (index, line) in self.program().lines.iter().enumerate().skip(start) {
            for stmt in line.statements.iter() {
                match stmt {
                    Stmt::Class { .. } => depth += 1,
                    Stmt::EndClass => {
                        depth -= 1;
                        if depth == 0 {
                            return index;
                        }
                    }
                    _ => {}
                }
            }
        }
        self.program().lines.len()
    }

    fn ensure_classes(&mut self) -> Result<()> {
        if !self.classes_scanned {
            self.scan_classes().map_err(|e| e.without_line())?;
            self.classes_scanned = true;
        }
        Ok(())
    }

    /// Collects CLASS definitions from the program (mirrors the
    /// original's scan_classes): fields, methods and properties,
    /// with nested classes flattened to `Outer.Inner` names.
    /// Interface problems surface here, as they do in the original
    /// when the first object is created.
    /// Finalizes the currently open method's span at (li, si).
    /// One-line methods (FUNCTION name(args):=expr) have no
    /// ENDFUNCTION/ENDPROC marker, so a following MethodStart,
    /// Class start or EndClass closes the previous method.
    fn close_method(
        classes: &mut HashMap<String, ClassDef>,
        method: &mut Option<(String, String)>,
        li: usize,
        si: usize,
    ) {
        if let Some((mclass, mkey)) = method.take() {
            if let Some(cls) = classes.get_mut(&mclass) {
                if let Some(m) = cls.methods.get_mut(&mkey) {
                    m.end_line = li;
                    m.end_stmt = si;
                }
            }
        }
    }

    fn scan_classes(&mut self) -> Result<()> {
        #[derive(PartialEq)]
        enum Section {
            Get,
            Set,
        }
        let mut classes: HashMap<String, ClassDef> = HashMap::new();
        let mut cur: Option<String> = None;
        let mut stack: Vec<Option<String>> = Vec::new();
        let mut method: Option<(String, String)> = None;
        // Active PROPERTY state.
        let mut prop_name: Option<String> = None;
        let mut prop_class = String::new();
        let mut prop_params: Vec<String> = Vec::new();
        let mut prop_start = (0usize, 0usize);
        let mut prop_get: Option<(usize, usize, usize, usize)> = None;
        let mut prop_set: Option<(Vec<String>, usize, usize, usize, usize)> = None;
        let mut section: Option<Section> = None;
        let mut section_params: Vec<String> = Vec::new();
        let mut section_start = (0usize, 0usize);

        for (li, line) in self.program().lines.iter().enumerate() {
            for (si, stmt) in line.statements.iter().enumerate() {
                if prop_name.is_some() {
                    match stmt {
                        Stmt::PropGet => {
                            section = Some(Section::Get);
                            section_start = (li, si);
                        }
                        Stmt::PropSet { params } => {
                            section = Some(Section::Set);
                            section_params = params.clone();
                            section_start = (li, si);
                        }
                        Stmt::PropSectionEnd => {
                            match section {
                                Some(Section::Get) => {
                                    prop_get = Some((section_start.0, section_start.1, li, si));
                                }
                                Some(Section::Set) => {
                                    prop_set = Some((
                                        section_params.clone(),
                                        section_start.0,
                                        section_start.1,
                                        li,
                                        si,
                                    ));
                                }
                                None => {}
                            }
                            section = None;
                        }
                        Stmt::EndProperty => {
                            let name = prop_name.take().unwrap();
                            let class = prop_class.clone();
                            let had_sections = prop_get.is_some() || prop_set.is_some();
                            if let Some(cls) = classes.get_mut(&class) {
                                if let Some((gl, gs, el, es)) = prop_get.take() {
                                    cls.methods.insert(
                                        name.clone(),
                                        MethodDef {
                                            params: Rc::new(Vec::new()),
                                            is_fn: true,
                                            start_line: gl,
                                            start_stmt: gs + 1,
                                            end_line: el,
                                            end_stmt: es,
                                        },
                                    );
                                }
                                if let Some((params, gl, gs, el, es)) = prop_set.take() {
                                    cls.methods.insert(
                                        format!("{name}#SET"),
                                        MethodDef {
                                            params: shared_params(&params),
                                            is_fn: true,
                                            start_line: gl,
                                            start_stmt: gs + 1,
                                            end_line: el,
                                            end_stmt: es,
                                        },
                                    );
                                }
                                if !had_sections {
                                    // Shorthand PROPERTY name[(params)] body.
                                    let (params, is_fn) = if prop_params.is_empty() {
                                        (Vec::new(), true)
                                    } else {
                                        (prop_params.clone(), true)
                                    };
                                    let key = if params.is_empty() {
                                        name.clone()
                                    } else {
                                        format!("{name}#SET")
                                    };
                                    cls.methods.insert(
                                        key,
                                        MethodDef {
                                            params: shared_params(&params),
                                            is_fn,
                                            start_line: prop_start.0,
                                            start_stmt: prop_start.1 + 1,
                                            end_line: li,
                                            end_stmt: si,
                                        },
                                    );
                                }
                            }
                            prop_get = None;
                            prop_set = None;
                            section = None;
                            method = None;
                        }
                        _ => {}
                    }
                    continue;
                }
                match stmt {
                    Stmt::Class {
                        name,
                        parent,
                        implements,
                    } => {
                        Self::close_method(&mut classes, &mut method, li, si);
                        let full = match &cur {
                            Some(prefix) => format!("{prefix}.{name}"),
                            None => name.clone(),
                        };
                        stack.push(cur.clone());
                        cur = Some(full.clone());
                        classes.insert(full, ClassDef::new(parent.clone(), implements.clone()));
                        method = None;
                    }
                    Stmt::EndClass => {
                        Self::close_method(&mut classes, &mut method, li, si);
                        cur = stack.pop().unwrap_or_default();
                    }
                    _ => {
                        let Some(class_name) = cur.clone() else {
                            continue;
                        };
                        match stmt {
                            Stmt::ClassField { names, .. } | Stmt::Private(names)
                                if method.is_none() =>
                            {
                                let private = matches!(stmt, Stmt::Private(_))
                                    || matches!(stmt, Stmt::ClassField { private: true, .. });
                                if let Some(cls) = classes.get_mut(&class_name) {
                                    for field in names {
                                        let key = field.to_ascii_uppercase();
                                        cls.fields
                                            .entry(key.clone())
                                            .or_insert_with(|| Value::default_for_name(&key));
                                        if private {
                                            cls.private.insert(key.clone());
                                            cls.public.remove(&key);
                                        } else {
                                            cls.public.insert(key.clone());
                                            cls.private.remove(&key);
                                        }
                                    }
                                }
                            }
                            Stmt::PropertyStart { name, params } => {
                                if let Some(cls) = classes.get_mut(&class_name) {
                                    cls.props.insert(name.clone());
                                }
                                prop_name = Some(name.clone());
                                prop_class = class_name;
                                prop_params = params.clone();
                                prop_start = (li, si);
                                prop_get = None;
                                prop_set = None;
                                section = None;
                                method = None;
                            }
                            Stmt::MethodStart {
                                name,
                                params,
                                is_fn,
                            } => {
                                Self::close_method(&mut classes, &mut method, li, si);
                                let key = if let Some(cls) = classes.get(&class_name) {
                                    if cls.props.contains(name) {
                                        format!("{name}#SET")
                                    } else {
                                        name.clone()
                                    }
                                } else {
                                    name.clone()
                                };
                                if let Some(cls) = classes.get_mut(&class_name) {
                                    cls.methods.insert(
                                        key.clone(),
                                        MethodDef {
                                            params: shared_params(params),
                                            is_fn: *is_fn,
                                            start_line: li,
                                            start_stmt: si + 1,
                                            end_line: li,
                                            end_stmt: si,
                                        },
                                    );
                                }
                                method = Some((class_name, key));
                            }
                            Stmt::MethodEnd | Stmt::EndDef => {
                                Self::close_method(&mut classes, &mut method, li, si);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Self::close_method(
            &mut classes,
            &mut method,
            self.program().lines.len().saturating_sub(1),
            usize::MAX,
        );
        // Inheritance resolution: copy parent members down (the
        // original repeats until stable for multi-level chains).
        for _ in 0..=classes.len() {
            let names: Vec<String> = classes.keys().cloned().collect();
            for name in names {
                let parent = classes.get(&name).and_then(|cls| cls.parent.clone());
                let Some(parent) = parent else { continue };
                if !classes.contains_key(&parent) {
                    continue;
                }
                let (pfields, pmethods, pprops, pprivate) = {
                    let p = classes.get(&parent).unwrap();
                    (
                        p.fields.clone(),
                        p.methods.clone(),
                        p.props.clone(),
                        p.private.clone(),
                    )
                };
                let cls = classes.get_mut(&name).unwrap();
                let public = cls.public.clone();
                for (field, default) in pfields {
                    cls.fields.entry(field).or_insert(default);
                }
                for (method_name, def) in pmethods {
                    cls.methods.entry(method_name).or_insert(def);
                }
                cls.props.extend(pprops);
                cls.private.extend(pprivate);
                cls.private.retain(|key| !public.contains(key));
            }
        }
        // Interface conformance.
        let class_names: Vec<String> = classes.keys().cloned().collect();
        for name in &class_names {
            let implements = classes.get(name).unwrap().implements.clone();
            for iface in &implements {
                let Some(iface_def) = classes.get(iface) else {
                    return Err(BasicError::new(format!("No such class {iface}")));
                };
                let required: Vec<(String, usize)> = iface_def
                    .methods
                    .iter()
                    .map(|(m, def)| (m.clone(), def.params.len()))
                    .collect();
                let cls = classes.get(name).unwrap();
                for (mname, argc) in required {
                    let Some(def) = cls.methods.get(&mname) else {
                        return Err(BasicError::new(format!("No such method {mname} in {name}")));
                    };
                    if def.params.len() != argc {
                        return Err(BasicError::new(format!("Arguments for {mname} in {name}")));
                    }
                }
            }
        }
        self.classes = classes;
        Ok(())
    }

    fn new_object(&mut self, cname: &str, args: &[Value]) -> Result<Value> {
        self.ensure_classes()?;
        let key = cname.to_ascii_uppercase();
        let (fields, has_new) = {
            let Some(cls) = self.classes.get(&key) else {
                return Err(BasicError::new("No such class"));
            };
            (cls.fields.clone(), cls.methods.contains_key("NEW"))
        };
        if !args.is_empty() && !has_new {
            return Err(BasicError::new("Mistake"));
        }
        let obj = Value::Obj(Rc::new(RefCell::new(ObjData {
            class: key,
            fields: Rc::new(RefCell::new(fields)),
        })));
        if has_new {
            self.call_method(obj.clone(), "NEW", args)?;
        }
        Ok(obj)
    }

    fn call_method(&mut self, obj: Value, name: &str, args: &[Value]) -> Result<Value> {
        self.ensure_classes()?;
        let key = name.to_ascii_uppercase();
        let class_name = obj.obj_class().unwrap_or_default();
        let def = self
            .classes
            .get(&class_name)
            .and_then(|cls| cls.methods.get(&key))
            .cloned()
            .ok_or_else(|| BasicError::new("No such method"))?;
        if def.params.len() != args.len() {
            return Err(BasicError::new("Mistake"));
        }
        self.enter_call()?;
        self.local_shadow.push(def.params.clone());
        let saved = match self.bind_params(&def.params, args) {
            Ok(saved) => saved,
            Err(error) => {
                self.local_shadow.pop();
                self.leave_call();
                return Err(error);
            }
        };
        self.frames.push(Vec::new());
        self.error_saves.push(None);
        self.data_saves.push(None);
        {
            let mut key_string = self.str_pool.pop().unwrap_or_default();
            key_string.clear();
            key_string.push_str(&class_name);
            key_string.push('.');
            key_string.push_str(&key);
            self.call_stack.push((def.is_fn, key_string));
        }
        self.private_calls.push(Vec::new());
        let with_base = self.with_stack.len();
        self.me_stack.push(obj.clone());
        // A non-LOCAL ON ERROR handler is not run inside a method:
        // errors propagate to the call site (Python semantics), so
        // ERL names the caller's line. LOCAL handlers stay active.
        let saved_error_state = (
            self.on_error.clone(),
            self.on_error_local,
            self.on_error_prev.clone(),
        );
        if !self.on_error_local {
            self.on_error = None;
        }
        let raw = self.exec_span(
            def.start_line,
            def.start_stmt,
            def.end_line,
            def.end_stmt,
            true,
        );
        let result = match raw {
            Ok(Flow::Return | Flow::Next | Flow::Exit(_)) => {
                Ok(self.return_value.take().unwrap_or_else(|| {
                    if def.is_fn {
                        Value::default_for_name(name)
                    } else {
                        Value::Num(0.0)
                    }
                }))
            }
            Ok(Flow::Goto(target)) => Err(BasicError::new(format!("GOTO {target} from method"))),
            Ok(Flow::JumpTo(line_idx, _)) => Err(BasicError::new(format!(
                "GOTO {} from method",
                self.program().line_number(line_idx).unwrap_or(0)
            ))),
            Ok(Flow::End) => Err(BasicError::new("END from method")),
            Err(error) => Err(error),
        };
        self.me_stack.pop();
        self.with_stack.truncate(with_base);
        self.restore_frame();
        self.on_error = saved_error_state.0;
        self.on_error_local = saved_error_state.1;
        self.on_error_prev = saved_error_state.2;
        if let Some((_, recycled)) = self.call_stack.pop() {
            self.str_pool.push(recycled);
        }
        self.local_shadow.pop();
        self.leave_call();
        self.restore_params(saved);
        match result {
            Ok(value) => Ok(value),
            Err(mut error) => {
                // The original's synthetic method bodies carry no
                // line of their own: ERL names the call-site line,
                // which the enclosing span attaches on propagation.
                error.line = None;
                Err(error)
            }
        }
    }

    fn assign_member_value(&mut self, obj: Value, member: &str, value: Value) -> Result<()> {
        let class_name = obj
            .obj_class()
            .filter(|class| !class.is_empty())
            .ok_or_else(|| BasicError::new("Type mismatch"))?;
        self.ensure_classes()?;
        let member_upper = member.to_ascii_uppercase();
        let is_prop = self
            .classes
            .get(&class_name)
            .is_some_and(|cls| cls.props.contains(&member_upper));
        if is_prop {
            self.call_method(obj, &format!("{member_upper}#SET"), &[value])?;
        } else {
            let has_field = match &obj {
                Value::Obj(data) => data.borrow().fields.borrow().contains_key(&member_upper),
                _ => false,
            };
            if !has_field {
                return Err(BasicError::new("No such field"));
            }
            if !self.may_access_private(&obj, &member_upper) {
                return Err(BasicError::new("No such field"));
            }
            let value = coerce_field_value(member, value)?;
            if let Value::Obj(data) = &obj {
                data.borrow()
                    .fields
                    .borrow_mut()
                    .insert(member_upper, value);
            }
        }
        Ok(())
    }

    fn member_object(&self) -> Option<Value> {
        self.with_stack
            .last()
            .or_else(|| self.me_stack.last())
            .cloned()
    }

    fn shadowed(&self, key_upper: &str) -> bool {
        self.local_shadow
            .iter()
            .any(|frame| frame.iter().any(|name| &**name == key_upper))
            || self
                .private_calls
                .iter()
                .any(|frame| frame.iter().any(|name| name == key_upper))
    }

    fn may_access_private(&self, obj: &Value, member: &str) -> bool {
        let Some(obj_class) = obj.obj_class() else {
            return false;
        };
        let Some(cls) = self.classes.get(&obj_class) else {
            return true;
        };
        if !cls.private.contains(member) {
            return true;
        }
        let Some(me) = self.me_stack.last() else {
            return false;
        };
        let mut cname = me.obj_class();
        let mut seen: HashSet<String> = HashSet::new();
        while let Some(current) = cname {
            if current == obj_class {
                return true;
            }
            if !seen.insert(current.clone()) {
                break;
            }
            cname = self
                .classes
                .get(&current)
                .and_then(|cls| cls.parent.clone());
        }
        false
    }

    fn super_proxy(&mut self) -> Result<Value> {
        let obj = self
            .me_stack
            .last()
            .cloned()
            .ok_or_else(|| BasicError::new("SUPER outside method"))?;
        let class_name = obj.obj_class().unwrap_or_default();
        let parent = self
            .classes
            .get(&class_name)
            .and_then(|cls| cls.parent.clone())
            .filter(|parent| self.classes.contains_key(parent))
            .ok_or_else(|| BasicError::new("No superclass"))?;
        let fields = match &obj {
            Value::Obj(data) => data.borrow().fields.clone(),
            _ => unreachable!(),
        };
        Ok(Value::Obj(Rc::new(RefCell::new(ObjData {
            class: parent,
            fields,
        }))))
    }

    /// Reads `member` (field or property GET) from an object value.
    fn read_member(&mut self, obj: Value, member: &str) -> Result<Value> {
        self.ensure_classes()?;
        let member = member.to_ascii_uppercase();
        let class_name = obj
            .obj_class()
            .ok_or_else(|| BasicError::new("Type mismatch"))?;
        let is_prop = self
            .classes
            .get(&class_name)
            .is_some_and(|cls| cls.props.contains(&member));
        if is_prop {
            return self.call_method(obj, &member, &[]);
        }
        let field = match &obj {
            Value::Obj(data) => data.borrow().fields.borrow().get(&member).cloned(),
            _ => None,
        };
        match field {
            Some(value) => {
                if !self.may_access_private(&obj, &member) {
                    return Err(BasicError::new("No such field"));
                }
                Ok(value)
            }
            None => Err(BasicError::new("No such field")),
        }
    }

    /// Resolves the base of a dotted name: SUPER/ME are special,
    /// anything else is a variable.
    fn resolve_dotted_base(&mut self, base: &str) -> Result<Value> {
        if base.eq_ignore_ascii_case("SUPER") {
            self.super_proxy()
        } else if base.eq_ignore_ascii_case("ME") {
            self.me_stack
                .last()
                .cloned()
                .ok_or_else(|| BasicError::new("Not in a method"))
        } else {
            self.get_var(base)
        }
    }

    /// Evaluates a dotted variable (`a.b.c`) as chained member reads.
    fn read_dotted(&mut self, name: &str) -> Result<Value> {
        let mut parts = name.split('.');
        let base = parts.next().unwrap_or("");
        let mut obj = self.resolve_dotted_base(base)?;
        for member in parts {
            obj = self.read_member(obj, member)?;
        }
        Ok(obj)
    }

    /// Evaluates a dotted call (`a.b.c(args)`) as chained reads
    /// ending in a method call.
    fn call_dotted(&mut self, name: &str, args: &[Expr]) -> Result<Value> {
        let parts: Vec<&str> = name.split('.').collect();
        let Some((member, chain)) = parts.split_last() else {
            return self.eval_call(name, args);
        };
        let mut obj = self.resolve_dotted_base(chain[0])?;
        for intermediate in &chain[1..] {
            obj = self.read_member(obj, intermediate)?;
        }
        let values = self.eval_args(args)?;
        self.call_method(obj, member, values.as_slice())
    }

    /// If `base` currently holds an object (or is SUPER/ME), returns
    /// it for a dotted member call; otherwise None so library-style
    /// dotted names keep their existing resolution.
    fn dotted_object_base(&mut self, base: &str) -> Option<Value> {
        if base.eq_ignore_ascii_case("SUPER") {
            return self.super_proxy().ok();
        }
        if base.eq_ignore_ascii_case("ME") {
            return self.me_stack.last().cloned();
        }
        match self.get_var(base) {
            Ok(obj @ Value::Obj(_)) => Some(obj),
            _ => None,
        }
    }

    fn pop_event(&mut self) -> Option<(i64, Option<Value>)> {
        let event = self.events.pop_front();
        if let Some(event) = &event {
            self.last_event = Some(event.clone());
        }
        event
    }

    /// Executes a nested statement list (an inline IF branch or an
    /// ON ERROR handler) whose statements are not part of any
    /// program line's statement vec. Loops whose terminator is in
    /// the same list (FOR...NEXT / WHILE...ENDWHILE / REPEAT...UNTIL
    /// written inside a one-line THEN or ON ERROR clause) execute
    /// list-locally; anything else delegates to exec_stmt, so
    /// multi-line spans keep the existing span-based behavior.
    /// FOR opened inside an inline block whose NEXT is on a later
    /// program line (BBC dynamic FOR/NEXT): each pass runs the
    /// rest of the inline slice, then the following program lines
    /// up to (but excluding) the matching NEXT.
    #[allow(clippy::too_many_arguments)]
    fn exec_inline_for_dyn(
        &mut self,
        var: &str,
        start: &Expr,
        end: &Expr,
        step: Option<&Expr>,
        rest: &[Stmt],
        line_index: usize,
        rest_base: usize,
        for_stmt: usize,
    ) -> Result<Flow> {
        // for_stmt is already a notional (flattened) index.
        let (next_line, next_stmt) = self.find_matching(line_index, for_stmt, "NEXT")?;
        let start_value = self.eval(start)?.as_num()?;
        let end_value = self.eval(end)?.as_num()?;
        let step_value = match step {
            Some(expr) => self.eval(expr)?.as_num()?,
            None => 1.0,
        };
        if step_value == 0.0 {
            return Err(BasicError::new("Mistake"));
        }
        let mut value = start_value;
        let mut exited = false;
        'dyn_for: loop {
            let keep_going = if step_value > 0.0 {
                value <= end_value
            } else {
                value >= end_value
            };
            if !keep_going {
                break;
            }
            self.set_var(var, Value::Num(value))?;
            // An Else signal here means a false inner IF found no
            // ELSE on its line segment: the pass is complete (BBC
            // skips to end of line, NEXT still runs). Shapes where
            // the ELSE belongs after NEXT error at find_matching.
            let mut b2_line = line_index + 1;
            let mut b2_stmt = 0;
            match self.exec_inline_block(rest, line_index, rest_base)? {
                Flow::Next | Flow::Exit(ExitKind::Next) | Flow::Exit(ExitKind::Else) => {}
                Flow::JumpTo(tl, ts) if (tl, ts) <= (next_line, next_stmt) => {
                    // Inner dynamic loop finished at its NEXT; resume
                    // this pass from its landing point.
                    b2_line = tl;
                    b2_stmt = ts;
                }
                Flow::Exit(ExitKind::For) => {
                    exited = true;
                    break 'dyn_for;
                }
                other => return Ok(other),
            }
            match self.exec_span(b2_line, b2_stmt, next_line, next_stmt, true)? {
                Flow::Next | Flow::Exit(ExitKind::Else) => {}
                Flow::Exit(ExitKind::For) => {
                    exited = true;
                    break 'dyn_for;
                }
                other => return Ok(other),
            }
            value += step_value;
        }
        if !exited {
            self.set_var(var, Value::Num(value))?;
        }
        Ok(Flow::JumpTo(next_line, next_stmt + 1))
    }

    /// WHILE opened inside an inline block whose ENDWHILE is on a
    /// later program line (dynamic counterpart of exec_inline_for_dyn).
    #[allow(clippy::too_many_arguments)]
    fn exec_inline_while_dyn(
        &mut self,
        cond: &Expr,
        rest: &[Stmt],
        line_index: usize,
        rest_base: usize,
        while_stmt: usize,
    ) -> Result<Flow> {
        let (end_line, end_stmt) = self.find_matching(line_index, while_stmt, "ENDWHILE")?;
        'dyn_while: loop {
            if !self.eval(cond)?.truthy() {
                break;
            }
            let mut b2_line = line_index + 1;
            let mut b2_stmt = 0;
            match self.exec_inline_block(rest, line_index, rest_base)? {
                Flow::Next | Flow::Exit(ExitKind::Else) => {}
                Flow::JumpTo(tl, ts) if (tl, ts) <= (end_line, end_stmt) => {
                    b2_line = tl;
                    b2_stmt = ts;
                }
                Flow::Exit(ExitKind::While) => break 'dyn_while,
                other => return Ok(other),
            }
            match self.exec_span(b2_line, b2_stmt, end_line, end_stmt, true)? {
                Flow::Next | Flow::Exit(ExitKind::Else) => {}
                Flow::Exit(ExitKind::While) => break 'dyn_while,
                other => return Ok(other),
            }
        }
        Ok(Flow::JumpTo(end_line, end_stmt + 1))
    }

    /// REPEAT opened inside an inline block whose UNTIL is on a
    /// later program line.
    #[allow(clippy::too_many_arguments)]
    fn exec_inline_repeat_dyn(
        &mut self,
        rest: &[Stmt],
        line_index: usize,
        rest_base: usize,
        repeat_stmt: usize,
    ) -> Result<Flow> {
        let (until_line, until_stmt) = self.find_matching(line_index, repeat_stmt, "UNTIL")?;
        let until_cond = match self.program().lines[until_line].statements.get(until_stmt) {
            Some(Stmt::Until(expr)) => expr.clone(),
            _ => return Err(BasicError::new("Mistake")),
        };
        'dyn_repeat: loop {
            let mut b2_line = line_index + 1;
            let mut b2_stmt = 0;
            match self.exec_inline_block(rest, line_index, rest_base)? {
                Flow::Next | Flow::Exit(ExitKind::Else) => {}
                Flow::JumpTo(tl, ts) if (tl, ts) <= (until_line, until_stmt) => {
                    b2_line = tl;
                    b2_stmt = ts;
                }
                Flow::Exit(ExitKind::Repeat) => break 'dyn_repeat,
                other => return Ok(other),
            }
            match self.exec_span(b2_line, b2_stmt, until_line, until_stmt, true)? {
                Flow::Next | Flow::Exit(ExitKind::Else) => {}
                Flow::Exit(ExitKind::Repeat) => break 'dyn_repeat,
                other => return Ok(other),
            }
            if self.eval(&until_cond)?.truthy() {
                break;
            }
        }
        Ok(Flow::JumpTo(until_line, until_stmt + 1))
    }

    fn exec_inline_block(
        &mut self,
        stmts: &[Stmt],
        line_index: usize,
        base: usize,
    ) -> Result<Flow> {
        let mut pos = 0usize;
        while pos < stmts.len() {
            self.steps += 1;
            if let Some(limit) = self.step_limit {
                if self.steps > limit {
                    return Err(BasicError::at(
                        "Program step limit",
                        self.program().lines[line_index].number,
                    ));
                }
            }
            if self.display && self.steps & 0xFF == 0 {
                self.display_tick()?;
            }
            match &stmts[pos] {
                Stmt::For {
                    var,
                    start,
                    end,
                    step,
                } => {
                    if let Some(next_pos) = Self::find_local_match(stmts, pos, "NEXT") {
                        let start_value = self.eval(start)?.as_num()?;
                        let end_value = self.eval(end)?.as_num()?;
                        let step_value = match step {
                            Some(expr) => self.eval(expr)?.as_num()?,
                            None => 1.0,
                        };
                        if step_value == 0.0 {
                            return Err(BasicError::new("Mistake"));
                        }
                        let var = var.clone();
                        let mut value = start_value;
                        let mut exited = false;
                        loop {
                            let keep_going = if step_value > 0.0 {
                                value <= end_value
                            } else {
                                value >= end_value
                            };
                            if !keep_going {
                                break;
                            }
                            self.set_var(&var, Value::Num(value))?;
                            match self.exec_inline_block(
                                &stmts[pos + 1..next_pos],
                                line_index,
                                base + pos + 1,
                            )? {
                                Flow::Next | Flow::Exit(ExitKind::Next) => {}
                                Flow::Exit(ExitKind::For) => {
                                    exited = true;
                                    break;
                                }
                                other => return Ok(other),
                            }
                            value += step_value;
                        }
                        if !exited {
                            self.set_var(&var, Value::Num(value))?;
                        }
                        pos = next_pos + 1;
                        continue;
                    }
                    return self.exec_inline_for_dyn(
                        var,
                        start,
                        end,
                        step.as_ref(),
                        &stmts[pos + 1..],
                        line_index,
                        base + pos + 1,
                        base + pos,
                    );
                }
                Stmt::While(cond) => {
                    if let Some(end_pos) = Self::find_local_match(stmts, pos, "ENDWHILE") {
                        let cond = cond.clone();
                        while self.eval(&cond)?.truthy() {
                            match self.exec_inline_block(
                                &stmts[pos + 1..end_pos],
                                line_index,
                                base + pos + 1,
                            )? {
                                Flow::Next => {}
                                Flow::Exit(ExitKind::While) => break,
                                other => return Ok(other),
                            }
                        }
                        pos = end_pos + 1;
                        continue;
                    }
                    return self.exec_inline_while_dyn(
                        cond,
                        &stmts[pos + 1..],
                        line_index,
                        base + pos + 1,
                        base + pos,
                    );
                }
                Stmt::Repeat => {
                    if let Some(until_pos) = Self::find_local_match(stmts, pos, "UNTIL") {
                        let until_cond = match &stmts[until_pos] {
                            Stmt::Until(expr) => expr.clone(),
                            _ => return Err(BasicError::new("Mistake")),
                        };
                        loop {
                            match self.exec_inline_block(
                                &stmts[pos + 1..until_pos],
                                line_index,
                                base + pos + 1,
                            )? {
                                Flow::Next => {}
                                Flow::Exit(ExitKind::Repeat) => break,
                                other => return Ok(other),
                            }
                            if self.eval(&until_cond)?.truthy() {
                                break;
                            }
                        }
                        pos = until_pos + 1;
                        continue;
                    }
                    return self.exec_inline_repeat_dyn(
                        &stmts[pos + 1..],
                        line_index,
                        base + pos + 1,
                        base + pos,
                    );
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    if self.eval(cond)?.truthy() {
                        match self.exec_inline_block(then_body, line_index, base + pos)? {
                            Flow::Next => {}
                            Flow::Exit(ExitKind::Else) if !else_body.is_empty() => {
                                match self.exec_inline_block(
                                    else_body,
                                    line_index,
                                    base + pos + then_body.len() + 1,
                                )? {
                                    Flow::Next => {}
                                    other => return Ok(other),
                                }
                            }
                            other => return Ok(other),
                        }
                    } else if else_body.is_empty() {
                        // No ELSE of our own: BBC jumps to the first
                        // ELSE on the line (an enclosing IF's else_body).
                        return Ok(Flow::Exit(ExitKind::Else));
                    } else {
                        match self.exec_inline_block(
                            else_body,
                            line_index,
                            base + pos + then_body.len() + 1,
                        )? {
                            Flow::Next => {}
                            other => return Ok(other),
                        }
                    }
                    pos += 1;
                    continue;
                }
                _ => {}
            }
            match self.exec_stmt(&stmts[pos], line_index, base + pos)? {
                Flow::Next => {}
                other => return Ok(other),
            }
            pos += 1;
        }
        Ok(Flow::Next)
    }

    fn find_local_match(stmts: &[Stmt], start: usize, closing: &str) -> Option<usize> {
        let mut depth = 0i32;
        for (idx, stmt) in stmts.iter().enumerate().skip(start + 1) {
            let (open, close) = match closing {
                "NEXT" => (is_for(stmt), is_next(stmt)),
                "ENDWHILE" => (is_while(stmt), is_endwhile(stmt)),
                "UNTIL" => (is_repeat(stmt), is_until(stmt)),
                _ => (false, false),
            };
            if open {
                depth += 1;
            }
            if close {
                let closed = match stmt {
                    Stmt::Next(vars) => vars.len().max(1) as i32,
                    _ => 1,
                };
                depth -= closed;
                if depth < 0 {
                    return Some(idx);
                }
            }
        }
        None
    }

    fn exec_for(
        &mut self,
        var: &str,
        start: &Expr,
        end: &Expr,
        step: Option<&Expr>,
        line_index: usize,
        for_stmt: usize,
    ) -> Result<Flow> {
        let (next_line, next_stmt) = self.find_matching(line_index, for_stmt, "NEXT")?;
        let start_value = self.eval(start)?.as_num()?;
        let end_value = self.eval(end)?.as_num()?;
        let step_value = match step {
            Some(expr) => self.eval(expr)?.as_num()?,
            None => 1.0,
        };
        if step_value == 0.0 {
            return Err(BasicError::new("Mistake"));
        }
        let mut value = start_value;
        let mut exited = false;
        loop {
            let keep_going = if step_value > 0.0 {
                value <= end_value
            } else {
                value >= end_value
            };
            if !keep_going {
                break;
            }
            self.set_var(var, Value::Num(value))?;
            let body_flow = self.exec_span(line_index, for_stmt + 1, next_line, next_stmt, true)?;
            match body_flow {
                Flow::Next => {}
                Flow::Exit(ExitKind::Next) => {}
                Flow::Exit(ExitKind::For) => {
                    exited = true;
                    break;
                }
                other => return Ok(other),
            }
            value += step_value;
        }
        if !exited {
            // Loop variable ends at the first failing value.
            self.set_var(var, Value::Num(value))?;
        }
        Ok(Flow::JumpTo(next_line, next_stmt + 1))
    }

    fn exec_while(&mut self, cond: &Expr, line_index: usize, while_stmt: usize) -> Result<Flow> {
        let (end_line, end_stmt) = self.find_matching(
            line_index,
            self.notional_index(line_index, while_stmt),
            "ENDWHILE",
        )?;
        while self.eval(cond)?.truthy() {
            match self.exec_span(line_index, while_stmt + 1, end_line, end_stmt, true)? {
                Flow::Next => {}
                Flow::Exit(ExitKind::While) => break,
                other => return Ok(other),
            }
        }
        Ok(Flow::JumpTo(end_line, end_stmt + 1))
    }

    fn exec_repeat(&mut self, line_index: usize, repeat_stmt: usize) -> Result<Flow> {
        let (until_line, until_stmt) = self.find_matching(
            line_index,
            self.notional_index(line_index, repeat_stmt),
            "UNTIL",
        )?;
        let until_cond = match self.program().lines[until_line].statements.get(until_stmt) {
            Some(Stmt::Until(expr)) => expr.clone(),
            _ => return Err(BasicError::new("Mistake")),
        };
        loop {
            match self.exec_span(line_index, repeat_stmt + 1, until_line, until_stmt, true)? {
                Flow::Next => {}
                Flow::Exit(ExitKind::Repeat) => break,
                other => return Ok(other),
            }
            if self.eval(&until_cond)?.truthy() {
                break;
            }
        }
        Ok(Flow::JumpTo(until_line, until_stmt + 1))
    }

    /// Finds the closer matching the opener at (start_line,
    /// start_stmt). The scan begins *after* that opener statement:
    /// openers earlier on the same line belong to outer loops (two
    /// REPEATs on one line previously matched the inner loop to the
    /// outer UNTIL and hung).
    /// Number of flattened statement events before top-level
    /// statement `top_idx` on a line (an inline IF counts as one
    /// event itself plus its branch statements, in order). This
    /// is the index space find_matching scans in.
    fn notional_index(&self, line_index: usize, top_idx: usize) -> usize {
        fn count_events(stmt: &Stmt) -> usize {
            1 + match stmt {
                Stmt::If {
                    then_body,
                    else_body,
                    ..
                } => then_body
                    .iter()
                    .chain(else_body.iter())
                    .map(count_events)
                    .sum::<usize>(),
                _ => 0,
            }
        }
        self.program().lines[line_index]
            .statements
            .iter()
            .take(top_idx)
            .map(count_events)
            .sum()
    }

    /// Finds the closer matching the opener at flattened position
    /// `start_stmt` (notional index within `start_line`, see
    /// notional_index). The scan walks a flattened event stream
    /// (descending into inline IF bodies) so loops opened inside
    /// inline branches count toward depth. Returns the closer's
    /// top-level (line, stmt) position; a closer nested inside an
    /// inline IF returns the position just after that IF.
    fn find_matching(
        &self,
        start_line: usize,
        start_stmt: usize,
        closing: &str,
    ) -> Result<(usize, usize)> {
        #[derive(PartialEq)]
        enum Walk {
            Continue,
            Matched,
            MatchedNested,
        }
        fn count_events(stmt: &Stmt) -> usize {
            1 + match stmt {
                Stmt::If {
                    then_body,
                    else_body,
                    ..
                } => then_body
                    .iter()
                    .chain(else_body.iter())
                    .map(count_events)
                    .sum::<usize>(),
                _ => 0,
            }
        }
        #[allow(clippy::too_many_arguments)]
        fn walk(
            stmt: &Stmt,
            closing: &str,
            depth: &mut i32,
            flat: &mut usize,
            skip_until: Option<usize>,
            nested: bool,
            entry_depth: i32,
            opener_in_body: bool,
        ) -> Walk {
            let my_flat = *flat;
            *flat += 1;
            let skipped = skip_until.is_some_and(|limit| my_flat <= limit);
            if !skipped {
                let (open, close) = match closing {
                    "NEXT" => (is_for(stmt), is_next(stmt)),
                    "ENDWHILE" => (is_while(stmt), is_endwhile(stmt)),
                    "UNTIL" => (is_repeat(stmt), is_until(stmt)),
                    _ => (false, false),
                };
                if open {
                    *depth += 1;
                    return Walk::Continue;
                }
                if close {
                    // NEXT var1,var2,... closes one loop per variable.
                    let closed = match stmt {
                        Stmt::Next(vars) => vars.len().max(1) as i32,
                        _ => 1,
                    };
                    if nested && *depth <= entry_depth {
                        // Closer for an opener outside this body:
                        // ignore it unless the sought opener is in
                        // this body, where it is the match.
                        return if opener_in_body {
                            *depth -= closed;
                            Walk::MatchedNested
                        } else {
                            Walk::Continue
                        };
                    }
                    *depth -= closed;
                    if *depth < 0 {
                        return if nested {
                            Walk::MatchedNested
                        } else {
                            Walk::Matched
                        };
                    }
                    if nested && *depth < entry_depth {
                        // Overshoot: also matched an opener outside
                        // the body (multi-var NEXT).
                        return Walk::MatchedNested;
                    }
                    return Walk::Continue;
                }
            }
            if let Stmt::If {
                then_body,
                else_body,
                ..
            } = stmt
            {
                let body_entry = *depth;
                for sub in then_body.iter().chain(else_body.iter()) {
                    match walk(
                        sub,
                        closing,
                        depth,
                        flat,
                        skip_until,
                        true,
                        body_entry,
                        opener_in_body,
                    ) {
                        Walk::Continue => {}
                        _ => return Walk::MatchedNested,
                    }
                }
            }
            Walk::Continue
        }
        let mut depth = 0i32;
        for (index, line) in self.program().lines.iter().enumerate().skip(start_line) {
            let mut flat = 0usize;
            let skip_until = if index == start_line {
                Some(start_stmt)
            } else {
                None
            };
            for (stmt_idx, stmt) in line.statements.iter().enumerate() {
                // Does the sought opener (at notional start_stmt)
                // live inside this top-level statement's body?
                let opener_here = index == start_line
                    && flat <= start_stmt
                    && start_stmt < flat + count_events(stmt);
                let entry_depth = depth;
                match walk(
                    stmt,
                    closing,
                    &mut depth,
                    &mut flat,
                    skip_until,
                    false,
                    entry_depth,
                    opener_here,
                ) {
                    Walk::Matched => return Ok((index, stmt_idx)),
                    Walk::MatchedNested => return Ok((index, stmt_idx + 1)),
                    Walk::Continue => {}
                }
            }
        }
        Err(BasicError::new("Mistake"))
    }

    fn eval_indices(&mut self, exprs: &[Expr]) -> Result<Vec<usize>> {
        let mut out = Vec::with_capacity(exprs.len());
        for expr in exprs {
            let n = self.eval(expr)?.as_num()?;
            if n < 0.0 {
                return Err(BasicError::new("Bad subscript"));
            }
            out.push(n as usize);
        }
        Ok(out)
    }

    fn eval(&mut self, expr: &Expr) -> Result<Value> {
        match expr {
            Expr::Number(n) => Ok(Value::Num(*n)),
            Expr::Str(s) => Ok(Value::Str(s.clone())),
            Expr::Var(name) => {
                let upper = name.to_ascii_uppercase();
                match upper.as_str() {
                    "TIME$" => return Ok(Value::Str(time_dollar_string())),
                    "PAGE" => return Ok(self.vars.get("PAGE").cloned().unwrap_or(Value::Num(0.0))),
                    "NOTHING" => return Ok(self.nothing.clone()),
                    "EVENTCOUNT" => {
                        return Ok(Value::Num(self.events.len() as f64));
                    }
                    "EVENTDATA" => {
                        return Ok(self
                            .last_event
                            .as_ref()
                            .and_then(|(_, data)| data.clone())
                            .unwrap_or(Value::Num(0.0)));
                    }
                    "WHAT" | "EVENTTYPE" => {
                        return Ok(Value::Num(
                            self.last_event
                                .as_ref()
                                .map(|(id, _)| *id as f64)
                                .unwrap_or(0.0),
                        ));
                    }
                    "WAITNEXTEVENT" => {
                        return Ok(Value::Num(
                            self.pop_event().map(|(id, _)| id as f64).unwrap_or(0.0),
                        ));
                    }
                    _ => {}
                }
                if name.contains('.') {
                    return self.read_dotted(name);
                }
                // Unqualified property/method of the WITH/ME object
                // (fields fall through to get_var's member lookup).
                if !self.shadowed(&upper) {
                    if let Some(obj) = self.member_object() {
                        let in_fields = match &obj {
                            Value::Obj(data) => data.borrow().fields.borrow().contains_key(&upper),
                            _ => false,
                        };
                        if !in_fields {
                            let callable = obj.obj_class().is_some_and(|class| {
                                self.classes.get(&class).is_some_and(|cls| {
                                    cls.props.contains(&upper) || cls.methods.contains_key(&upper)
                                })
                            });
                            if callable {
                                return self.call_method(obj, &upper, &[]);
                            }
                        }
                    }
                }
                self.get_var(name)
            }
            Expr::New { class, args } => {
                let values = self.eval_args(args)?;
                self.new_object(class, values.as_slice())
            }
            Expr::MemberAccess { base, member } => {
                let obj = self.eval(base)?;
                self.read_member(obj, member)
            }
            Expr::MemberCall { base, member, args } => {
                let obj = self.eval(base)?;
                let values = self.eval_args(args)?;
                self.call_method(obj, member, values.as_slice())
            }
            Expr::Peek { width, addr } => {
                let base = self.eval(addr)?.as_int()? as u16;
                if *width == 0 {
                    let mut text = String::new();
                    let mut a = base;
                    loop {
                        let b = self.mem[a as usize];
                        if b == 0 || b == 13 {
                            break;
                        }
                        text.push(b as char);
                        a = a.wrapping_add(1);
                        if a == base {
                            break;
                        }
                    }
                    Ok(Value::Str(text))
                } else if *width == 1 {
                    Ok(Value::Num(self.mem[base as usize] as f64))
                } else {
                    let mut value = 0u64;
                    for i in 0..4u16 {
                        value |= (self.mem[base.wrapping_add(i) as usize] as u64) << (8 * i);
                    }
                    Ok(Value::Num(value as f64))
                }
            }
            Expr::Call(name, args) => {
                if name.contains('.') {
                    let base = name.split('.').next().unwrap_or("");
                    if base.eq_ignore_ascii_case("SUPER")
                        || base.eq_ignore_ascii_case("ME")
                        || self.dotted_object_base(base).is_some()
                    {
                        return self.call_dotted(name, args);
                    }
                }
                if self.arrays.contains_key(&name.to_ascii_uppercase()) {
                    let indices = self.eval_indices(args)?;
                    let array = self.arrays.get(&name.to_ascii_uppercase()).unwrap();
                    return array.get(&indices);
                }
                self.eval_call(name, args)
            }
            Expr::Unary(UnOp::Neg, expr) => Ok(Value::Num(-self.eval(expr)?.as_num()?)),
            Expr::Unary(UnOp::Not, expr) => Ok(Value::Num(if self.eval(expr)?.truthy() {
                0.0
            } else {
                -1.0
            })),
            Expr::Binary(op, left, right) => {
                if *op == BinOp::And {
                    let left_value = self.eval(left)?;
                    if !left_value.truthy() {
                        return Ok(Value::Num(0.0));
                    }
                    return Ok(Value::Num(if self.eval(right)?.truthy() {
                        -1.0
                    } else {
                        0.0
                    }));
                }
                if *op == BinOp::Or {
                    let left_value = self.eval(left)?;
                    if left_value.truthy() {
                        return Ok(Value::Num(-1.0));
                    }
                    return Ok(Value::Num(if self.eval(right)?.truthy() {
                        -1.0
                    } else {
                        0.0
                    }));
                }
                let left_value = self.eval(left)?;
                let right_value = self.eval(right)?;
                self.eval_binary(*op, left_value, right_value)
            }
        }
    }

    fn eval_binary(&self, op: BinOp, left: Value, right: Value) -> Result<Value> {
        match op {
            BinOp::Add => {
                if matches!(left, Value::Str(_)) || matches!(right, Value::Str(_)) {
                    Ok(Value::Str(format!("{}{}", left.as_str(), right.as_str())))
                } else {
                    Ok(Value::Num(left.as_num()? + right.as_num()?))
                }
            }
            BinOp::Sub => Ok(Value::Num(left.as_num()? - right.as_num()?)),
            BinOp::Mul => Ok(Value::Num(left.as_num()? * right.as_num()?)),
            BinOp::Div => {
                let divisor = right.as_num()?;
                if divisor == 0.0 {
                    return Err(BasicError::new("Division by zero"));
                }
                Ok(Value::Num(left.as_num()? / divisor))
            }
            BinOp::Mod => {
                let divisor = right.as_num()?;
                if divisor == 0.0 {
                    return Err(BasicError::new("Division by zero"));
                }
                Ok(Value::Num(left.as_num()? % divisor))
            }
            BinOp::IDiv => {
                let divisor = right.as_num()?;
                if divisor == 0.0 {
                    return Err(BasicError::new("Division by zero"));
                }
                Ok(Value::Num(trunc_f64(left.as_num()? / divisor)))
            }
            BinOp::Pow => {
                let base = left.as_num()?;
                let expo = right.as_num()?;
                if base == 0.0 && expo < 0.0 {
                    return Err(BasicError::new("Division by zero"));
                }
                if base < 0.0 && expo != trunc_f64(expo) {
                    return Err(BasicError::new("Log range"));
                }
                let result = pow_f64(base, expo);
                if result.is_nan() {
                    Err(BasicError::new("Log range"))
                } else if result.is_infinite() {
                    Err(BasicError::new("Number too big"))
                } else {
                    Ok(Value::Num(result))
                }
            }
            BinOp::Eq => Ok(bool_value(
                compare(&left, &right)? == core::cmp::Ordering::Equal,
            )),
            BinOp::Ne => Ok(bool_value(
                compare(&left, &right)? != core::cmp::Ordering::Equal,
            )),
            BinOp::Lt => Ok(bool_value(
                compare(&left, &right)? == core::cmp::Ordering::Less,
            )),
            BinOp::Le => Ok(bool_value(
                compare(&left, &right)? != core::cmp::Ordering::Greater,
            )),
            BinOp::Gt => Ok(bool_value(
                compare(&left, &right)? == core::cmp::Ordering::Greater,
            )),
            BinOp::Ge => Ok(bool_value(
                compare(&left, &right)? != core::cmp::Ordering::Less,
            )),
            BinOp::Is => Ok(bool_value(values_identical(&left, &right))),
            BinOp::IsNot => Ok(bool_value(!values_identical(&left, &right))),
            BinOp::And | BinOp::Or => unreachable!(),
        }
    }

    fn run_native_code(&mut self, addr: i64) -> Result<i64> {
        let Some(kind) = self.asm_cpu else {
            return Err(BasicError::new("No CPU selected"));
        };
        // Execute until RTS/RET reaches a sentinel halt instruction planted
        // at 0xFFFE (the byte there is restored afterwards).
        let memory = core::mem::replace(&mut self.mem, vec![0; 65536]);
        let result = match kind {
            AsmCpu::M6502 => {
                let mut cpu = Mos6502::with_memory(memory, addr as u16);
                let saved = cpu.read(0xFFFE);
                cpu.write(0xFFFE, 0x00); // BRK
                cpu.stack_push(0xFF);
                cpu.stack_push(0xFE);
                cpu.run(1_000_000);
                let result = cpu.a as i64;
                let mut mem = cpu.into_memory();
                mem[0xFFFE] = saved;
                self.mem = mem;
                result
            }
            AsmCpu::Z80 => {
                let mut cpu = Z80::with_memory(memory, addr as u16);
                let saved = cpu.read(0xFFFE);
                cpu.write(0xFFFE, 0x76); // HALT
                cpu.stack_push(0xFF);
                cpu.stack_push(0xFE);
                cpu.run(1_000_000);
                let result = cpu.a as i64;
                let mut mem = cpu.into_memory();
                mem[0xFFFE] = saved;
                self.mem = mem;
                result
            }
            AsmCpu::X86 => {
                let mut cpu = X86::with_memory(memory, addr as u16);
                let saved = cpu.read(0xFFFE);
                cpu.write(0xFFFE, 0xCC); // INT3
                cpu.stack_push(0xFF);
                cpu.stack_push(0xFE);
                cpu.run(1_000_000);
                let result = cpu.ax as u8 as i64;
                let mut mem = cpu.into_memory();
                mem[0xFFFE] = saved;
                self.mem = mem;
                result
            }
            AsmCpu::Arm(_) => {
                let mut cpu = Arm::with_memory(memory, addr as u16);
                // LR already holds the sentinel (0xFFFFFFF0); also plant
                // a SWI word at the wrapped sentinel address 0xFFF0 so
                // either return path halts. Bytes restored afterwards.
                let mut saved = [0u8; 4];
                for (i, slot) in saved.iter_mut().enumerate() {
                    *slot = cpu.read(0xFFF0 + i as u16);
                }
                for (i, byte) in [0x00u8, 0x00, 0x00, 0xEF].iter().enumerate() {
                    cpu.write(0xFFF0 + i as u16, *byte); // SWI 0
                }
                cpu.run(1_000_000);
                let result = cpu.r[0] as u32 as i64;
                let mut mem = cpu.into_memory();
                mem[0xFFF0..0xFFF4].copy_from_slice(&saved);
                self.mem = mem;
                result
            }
        };
        Ok(result)
    }

    fn hw_command(&mut self, values: &[Value]) -> Result<Value> {
        if values.len() >= 3 {
            let op = values[1].as_str();
            let pin = values[2].as_int()?;
            match op.as_str() {
                "gpio.read" => {
                    return Ok(Value::Num(*self.hw_gpio.get(&pin).unwrap_or(&0) as f64));
                }
                "gpio.write" => {
                    let v = if values
                        .get(3)
                        .map(|v| v.as_int().unwrap_or(0) != 0)
                        .unwrap_or(false)
                    {
                        1
                    } else {
                        0
                    };
                    self.hw_gpio.insert(pin, v);
                }
                "gpio.toggle" => {
                    let cur = *self.hw_gpio.get(&pin).unwrap_or(&0);
                    let next = if cur == 0 { 1 } else { 0 };
                    self.hw_gpio.insert(pin, next);
                    return Ok(Value::Num(next as f64));
                }
                _ => {}
            }
        }
        Ok(Value::Num(0.0))
    }

    fn eval_call(&mut self, name: &str, args: &[Expr]) -> Result<Value> {
        let upper_cow = upper_cow(name);
        let upper: &str = &upper_cow;
        if upper == "OPENOUT" || upper == "OPENIN" || upper == "OPENUP" {
            if args.len() != 1 {
                return Err(BasicError::new("Mistake"));
            }
            let path = self.eval(&args[0])?.as_str();
            let (handle, fail_msg) = match upper {
                "OPENIN" => (self.files.open_read(&path), "No such file"),
                "OPENUP" => (self.files.open_update(&path), "No such file"),
                _ => (self.files.open_write(&path), "Cannot open file"),
            };
            let handle = handle.ok_or_else(|| BasicError::new(fail_msg))?;
            return Ok(Value::Num(handle as f64));
        }
        if upper == "GET$" {
            return Ok(Value::Str(
                self.get_key()?.map(|c| c.to_string()).unwrap_or_default(),
            ));
        }
        if upper == "GET" {
            return Ok(Value::Num(
                self.get_key()?.map(|c| c as i64 as f64).unwrap_or(-1.0),
            ));
        }
        if upper == "INKEY$" {
            if self.display {
                self.display_tick()?;
            }
            return Ok(Value::Str(
                self.console
                    .poll_char()
                    .map(|c| c.to_string())
                    .unwrap_or_default(),
            ));
        }
        if upper == "INKEY" {
            // INKEY(n), n >= 0: wait up to n centiseconds for a key and
            // return its code, or -1. Text consoles keep the reference's
            // 0 (they cannot wait for single keys).
            if self.display && args.len() == 1 {
                let n = self.eval(&args[0])?.as_int()?;
                if n >= 0 {
                    let key = self.inkey_wait(n)?;
                    return Ok(Value::Num(key.map(|c| c as i64 as f64).unwrap_or(-1.0)));
                }
            }
            return Ok(Value::Num(0.0));
        }
        match upper {
            "POS" if args.is_empty() => return Ok(Value::Num(self.text.pos() as f64)),
            "VPOS" if args.is_empty() => return Ok(Value::Num(self.text.vpos() as f64)),
            "MOUSEX" if args.is_empty() => return Ok(Value::Num(self.mouse_state().0 as f64)),
            "MOUSEY" if args.is_empty() => return Ok(Value::Num(self.mouse_state().1 as f64)),
            "MOUSE" if args.is_empty() => {
                // Buttons held now, plus any pressed since the last read.
                let (_, _, held) = self.mouse_state();
                let latched = core::mem::take(&mut self.mouse_latch);
                return Ok(Value::Num((held | latched) as f64));
            }
            "BUTTON" if args.is_empty() => {
                self.mouse_state();
                return Ok(Value::Num(self.last_button as f64));
            }
            _ => {}
        }
        if upper == "USR" && args.len() == 1 {
            let addr = self.eval(&args[0])?.as_int()?;
            return Ok(Value::Num(self.run_native_code(addr)? as f64));
        }
        if matches!(upper, "EOF#" | "PTR#" | "BGET#" | "EXT#") && args.len() == 1 {
            let handle = u32::try_from(self.eval(&args[0])?.as_int()?)
                .map_err(|_| BasicError::new("Bad channel"))?;
            let map_err = |e: FileError| match e {
                FileError::BadHandle => BasicError::new("Bad channel"),
                FileError::Io | FileError::AccessDenied => BasicError::new("Bad number"),
            };
            let value = match upper {
                "EOF#" => {
                    if self.files.is_eof(handle) {
                        -1.0
                    } else {
                        0.0
                    }
                }
                "PTR#" => self.files.tell(handle).map_err(map_err)? as f64,
                "BGET#" => match self.files.read_byte(handle).map_err(map_err)? {
                    Some(b) => b as f64,
                    None => -1.0,
                },
                _ => self.files.file_len(handle).map_err(map_err)? as f64,
            };
            return Ok(Value::Num(value));
        }
        if (upper == "SUM" || upper == "SUMLEN") && args.len() == 1 {
            let name = match &args[0] {
                Expr::Var(n) => n.clone(),
                Expr::Call(n, call_args) if call_args.is_empty() => n.clone(),
                _ => return Err(BasicError::new("Mistake")),
            };
            let key = name.to_ascii_uppercase();
            let array = self
                .arrays
                .get(&key)
                .ok_or_else(|| BasicError::new("No such variable"))?;
            if upper == "SUMLEN" {
                if !key.ends_with('$') {
                    return Err(BasicError::new("Type mismatch"));
                }
                let total: usize = array
                    .data
                    .iter()
                    .map(|v| match v {
                        Value::Str(s) => s.chars().count(),
                        _ => 0,
                    })
                    .sum();
                return Ok(Value::Num(total as f64));
            }
            if key.ends_with('$') {
                let mut text = String::new();
                for v in &array.data {
                    if let Value::Str(s) = v {
                        text.push_str(s);
                    }
                }
                return Ok(Value::Str(text));
            }
            let mut total = 0.0f64;
            for v in &array.data {
                total += v.as_num()?;
            }
            return Ok(Value::Num(total));
        }
        if upper == "EVAL" && args.len() == 1 {
            let text = self.eval(&args[0])?.as_str();
            let expr = parse_expression(&text)?;
            return self.eval(&expr);
        }
        let fn_stripped = upper.strip_prefix("FN").unwrap_or(upper);
        let fn_name: alloc::borrow::Cow<'_, str> = if fn_stripped.contains('.') {
            alloc::borrow::Cow::Owned(fn_stripped.replace('.', "_"))
        } else {
            alloc::borrow::Cow::Borrowed(fn_stripped)
        };
        if self
            .functions
            .get(fn_name.as_ref())
            .is_some_and(|def| def.is_fn)
        {
            return self.call_fn(&fn_name, args);
        }
        if upper == "WAITNEXTEVENT" && args.is_empty() {
            return Ok(Value::Num(
                self.pop_event().map(|(id, _)| id as f64).unwrap_or(0.0),
            ));
        }
        if upper == "POINT" && args.len() == 2 {
            let x = self.eval(&args[0])?.as_int()?;
            let y = self.eval(&args[1])?.as_int()?;
            // Origin-relative, like drawing (as on the BBC Micro).
            let (x, y) = (x + self.gfx.origin_x, y + self.gfx.origin_y);
            return Ok(Value::Num(self.gfx.point(x, y) as f64));
        }
        // Unqualified method of the WITH/ME object.
        if !self.shadowed(upper) {
            if let Some(obj) = self.member_object() {
                let callable = obj.obj_class().is_some_and(|class| {
                    self.classes.get(&class).is_some_and(|cls| {
                        cls.props.contains(upper) || cls.methods.contains_key(upper)
                    })
                });
                if callable {
                    let values = self.eval_args(args)?;
                    return self.call_method(obj, upper, values.as_slice());
                }
            }
        }
        if upper == "PI" && args.is_empty() {
            return Ok(Value::Num(core::f64::consts::PI));
        }
        if upper == "TRUE" && args.is_empty() {
            return Ok(Value::Num(-1.0));
        }
        if upper == "FALSE" && args.is_empty() {
            return Ok(Value::Num(0.0));
        }
        let values = self.eval_args(args)?;
        let values = values.as_slice();
        match upper {
            "ABS" => one_num(values, f64::abs),
            "DEG" => one_num(values, f64::to_degrees),
            "RAD" => one_num(values, f64::to_radians),
            // PRINT ~expr hex output marker (see parse_print_items).
            "HEXPRINT" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_int()?;
                Ok(Value::Str(format!("{:X}", n as u32)))
            }
            "HWCAPS" => {
                let handle = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_int()?;
                match self.hw_handles.get(&handle).map(|s| s.as_str()) {
                    Some("fake") => Ok(Value::Str("gpio,i2c,spi,uart,adc,pwm".to_string())),
                    Some("ft232h") => Ok(Value::Str("gpio,i2c,spi".to_string())),
                    Some(_) => Ok(Value::Str(String::new())),
                    None => Err(BasicError::new("Bad handle")),
                }
            }
            "HWOPEN" => {
                let device = values.first().map(|v| v.as_str()).unwrap_or_default();
                self.hw_next += 1;
                let handle = self.hw_next;
                self.hw_handles.insert(handle, device);
                Ok(Value::Num(handle as f64))
            }
            "HW" => self.hw_command(values),
            "INT" => one_num(values, floor_f64),
            "SGN" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_num()?;
                Ok(Value::Num(if n < 0.0 {
                    -1.0
                } else if n > 0.0 {
                    1.0
                } else {
                    0.0
                }))
            }
            "SQR" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_num()?;
                if n < 0.0 {
                    Err(BasicError::new("Negative root"))
                } else {
                    Ok(Value::Num(sqrt_f64(n)))
                }
            }
            "SIN" => one_num(values, float_sin),
            "COS" => one_num(values, float_cos),
            "TAN" => one_num(values, float_tan),
            "ATN" => one_num(values, float_atan),
            "ACS" | "ASN" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_num()?;
                if !(-1.0..=1.0).contains(&n) {
                    Err(BasicError::new("Negative root"))
                } else if upper == "ACS" {
                    Ok(Value::Num(float_acos(n)))
                } else {
                    Ok(Value::Num(float_asin(n)))
                }
            }
            "EXP" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_num()?;
                let result = float_exp(n);
                if result.is_infinite() {
                    Err(BasicError::new("Exp range"))
                } else {
                    Ok(Value::Num(result))
                }
            }
            "LN" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_num()?;
                if n <= 0.0 {
                    Err(BasicError::new("Log range"))
                } else {
                    Ok(Value::Num(float_ln(n)))
                }
            }
            "LOG" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_num()?;
                if n <= 0.0 {
                    Err(BasicError::new("Log range"))
                } else {
                    Ok(Value::Num(float_log10(n)))
                }
            }
            "ROUND" => {
                // BBC additive rule: floor(x + 0.5). (The original
                // ignores any places argument; the native compiler
                // keeps its own documented scaling behaviour.)
                one_num(values, |x| floor_f64(x + 0.5))
            }
            "RND" => {
                if values.is_empty() {
                    let v = self.next_random();
                    self.last_rnd = v;
                    Ok(Value::Num(v))
                } else {
                    let n = values[0].as_int()?;
                    if n < 0 {
                        // RND(-n) reseeds and returns -n (BBC/Python).
                        self.rng = splitmix64((-n) as u64 ^ 0x9E37_79B9_7F4A_7C15);
                        if self.rng == 0 {
                            self.rng = 0x5EED_1234_ABCD_0001;
                        }
                        self.last_rnd = n as f64;
                        Ok(Value::Num(n as f64))
                    } else if n == 0 {
                        Ok(Value::Num(self.last_rnd))
                    } else {
                        let v = 1.0 + trunc_f64(self.next_random() * n as f64);
                        self.last_rnd = v;
                        Ok(Value::Num(v))
                    }
                }
            }
            "LEN" => {
                let s = one_str(values)?;
                Ok(Value::Num(s.chars().count() as f64))
            }
            "LEFT$" => {
                let s = one_str(values)?;
                let n = values
                    .get(1)
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_int()?;
                Ok(Value::Str(s.chars().take(n.max(0) as usize).collect()))
            }
            "RIGHT$" => {
                let s = one_str(values)?;
                let n = values
                    .get(1)
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_int()?;
                let chars: Vec<char> = s.chars().collect();
                let start = chars.len().saturating_sub(n.max(0) as usize);
                Ok(Value::Str(chars[start..].iter().collect()))
            }
            "MID$" => {
                let s = one_str(values)?;
                let start = values
                    .get(1)
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_int()?;
                let len = values
                    .get(2)
                    .map(|v| v.as_int())
                    .transpose()?
                    .unwrap_or(i64::MAX);
                let chars: Vec<char> = s.chars().collect();
                let begin = (start.max(1) as usize - 1).min(chars.len());
                let end = begin.saturating_add(len.max(0) as usize).min(chars.len());
                Ok(Value::Str(chars[begin..end].iter().collect()))
            }
            "CHR$" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_int()?;
                let ch =
                    char::from_u32(n.max(0) as u32).ok_or_else(|| BasicError::new("Bad number"))?;
                Ok(Value::Str(ch.to_string()))
            }
            "ASC" => {
                let s = one_str(values)?;
                Ok(Value::Num(
                    s.chars().next().map(|c| c as u32).unwrap_or(0) as f64
                ))
            }
            "STR$" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_num()?;
                // BBC: byte 3 of @% enables @% formatting for STR$;
                // otherwise STR$ uses the default G9 form.
                let text = if (self.at_pct >> 24) & 0xFF != 0 {
                    format_number_at(n, self.at_pct as i64)
                } else {
                    format_number(n)
                };
                Ok(Value::Str(text))
            }
            "VAL" => {
                let s = one_str(values)?;
                // Original semantics: whole-string float parse, 0 on
                // any failure (including non-finite results).
                let n = s
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0);
                Ok(Value::Num(n))
            }
            "INSTR" => {
                let haystack = one_str(values)?;
                let needle = values
                    .get(1)
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_str();
                let start = values
                    .get(2)
                    .map(|v| v.as_int())
                    .transpose()?
                    .unwrap_or(1)
                    .max(1) as usize;
                let hay_chars: Vec<char> = haystack.chars().collect();
                let needle_chars: Vec<char> = needle.chars().collect();
                let begin = start.saturating_sub(1);
                let mut found = 0usize;
                if !needle_chars.is_empty() && begin <= hay_chars.len() {
                    for i in begin..=hay_chars.len().saturating_sub(needle_chars.len()) {
                        if hay_chars[i..].starts_with(&needle_chars) {
                            found = i + 1;
                            break;
                        }
                    }
                }
                Ok(Value::Num(found as f64))
            }
            "STRING$" => {
                let n = values
                    .first()
                    .ok_or_else(|| BasicError::new("Mistake"))?
                    .as_int()?;
                let ch = match values.get(1) {
                    Some(Value::Str(text)) => text
                        .chars()
                        .next()
                        .ok_or_else(|| BasicError::new("Bad number"))?,
                    Some(value) => char::from_u32(value.as_num()? as u32)
                        .ok_or_else(|| BasicError::new("Bad number"))?,
                    None => return Err(BasicError::new("Mistake")),
                };
                Ok(Value::Str(
                    core::iter::repeat_n(ch, n.max(0) as usize).collect(),
                ))
            }
            _ => Err(BasicError::new(format!("No such FN/PROC {}", name))),
        }
    }

    fn next_random(&mut self) -> f64 {
        self.rng = self
            .rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.rng >> 11) as f64) / ((1u64 << 53) as f64)
    }

    fn get_var(&self, name: &str) -> Result<Value> {
        if name.eq_ignore_ascii_case("PI") {
            return Ok(Value::Num(core::f64::consts::PI));
        }
        if name.eq_ignore_ascii_case("TRUE") {
            return Ok(Value::Num(-1.0));
        }
        if name.eq_ignore_ascii_case("FALSE") {
            return Ok(Value::Num(0.0));
        }
        if name.eq_ignore_ascii_case("ERR") {
            return Ok(Value::Num(self.err as f64));
        }
        if name.eq_ignore_ascii_case("TIME") {
            #[cfg(feature = "std")]
            let elapsed = self.start_time.elapsed().as_secs_f64() * 100.0;
            #[cfg(not(feature = "std"))]
            let elapsed = self.start_time as f64;
            return Ok(Value::Num(elapsed as i64 as f64));
        }
        if name.eq_ignore_ascii_case("ERL") {
            return Ok(Value::Num(self.erl as f64));
        }
        if name.eq_ignore_ascii_case("REPORT$") {
            return Ok(Value::Str(self.report.clone()));
        }
        if name.eq_ignore_ascii_case("P%") {
            return Ok(Value::Num(self.p_percent as f64));
        }
        if name == "@%" {
            return Ok(Value::Num(self.at_pct as f64));
        }
        let owned_key;
        let key: &str = if name.bytes().any(|b| b.is_ascii_lowercase()) {
            owned_key = name.to_ascii_uppercase();
            &owned_key
        } else {
            name
        };
        // Unqualified field of the current WITH/ME object, unless a
        // parameter/LOCAL/PRIVATE of the same name shadows it.
        if !self.shadowed(key) {
            if let Some(obj) = self.member_object() {
                let field = match &obj {
                    Value::Obj(data) => data.borrow().fields.borrow().get(key).cloned(),
                    _ => None,
                };
                if let Some(value) = field {
                    if !self.may_access_private(&obj, key) {
                        return Err(BasicError::new("No such field"));
                    }
                    return Ok(value);
                }
            }
        }
        var_get(&self.vars, key)
            .cloned()
            .ok_or_else(|| BasicError::new("No such variable"))
    }

    fn set_var(&mut self, name: &str, value: Value) -> Result<()> {
        let owned_key;
        let key: &str = if name.bytes().any(|b| b.is_ascii_lowercase()) {
            owned_key = name.to_ascii_uppercase();
            &owned_key
        } else {
            name
        };
        if !matches!(key, "P%" | "@%" | "TIME") && !self.shadowed(key) {
            if let Some(obj) = self.member_object() {
                let has_field = match &obj {
                    Value::Obj(data) => data.borrow().fields.borrow().contains_key(key),
                    _ => false,
                };
                if has_field {
                    if !self.may_access_private(&obj, key) {
                        return Err(BasicError::new("No such field"));
                    }
                    let value = coerce_field_value(name, value)?;
                    if let Value::Obj(data) = &obj {
                        data.borrow()
                            .fields
                            .borrow_mut()
                            .insert(key.to_string(), value);
                    }
                    return Ok(());
                }
            }
        }
        let value = coerce_for_name(name, value)?;
        if name.eq_ignore_ascii_case("P%") {
            self.p_percent = value.as_int()?;
            return Ok(());
        }
        if name == "@%" {
            self.at_pct = value.as_int()? as u32;
            return Ok(());
        }
        if name.eq_ignore_ascii_case("TIME") {
            #[cfg(feature = "std")]
            {
                self.start_time = std::time::Instant::now();
            }
            return Ok(());
        }
        var_insert(&mut self.vars, name, value);
        Ok(())
    }

    fn assign_input_value(&mut self, name: &str, indices: &[Expr], value: Value) -> Result<()> {
        if indices.is_empty() {
            self.set_var(name, value)
        } else {
            let idx = self.eval_indices(indices)?;
            let value = self.coerce_index_value(name, value);
            let array = self
                .arrays
                .get_mut(&name.to_ascii_uppercase())
                .ok_or_else(|| BasicError::new("No such variable"))?;
            array.set(&idx, value)
        }
    }

    fn coerce_index_value(&self, name: &str, value: Value) -> Value {
        coerce_for_name(name, value).unwrap_or_else(|_| Value::default_for_name(name))
    }

    fn render_tab(&mut self, text: &mut String, args: &[Expr], display: bool) -> Result<()> {
        let target_col = self.eval(&args[0])?.as_int()?.max(0) as usize;
        if display {
            // The cursor really moves on a display: TAB(x,y) prints what
            // came before it, then moves the cursor; TAB(n) pads from the
            // true cursor column (a new line first if already past it,
            // as on the BBC Micro).
            if args.len() == 2 {
                let row = self.eval(&args[1])?.as_int()?;
                let before = core::mem::take(text);
                self.out(before.as_bytes());
                self.text.tab(target_col as i64, row);
                return Ok(());
            }
            let cur_col = self.column_after(text);
            if target_col > cur_col {
                text.push_str(&" ".repeat(target_col - cur_col));
            } else if target_col < cur_col {
                text.push('\n');
                text.push_str(&" ".repeat(target_col));
            }
            return Ok(());
        }
        if args.len() == 2 {
            let target_row = self.eval(&args[1])?.as_int()?.max(0);
            let cur_row = self.tab_row + text.matches('\n').count() as i64;
            if target_row > cur_row {
                text.push_str(&"\n".repeat((target_row - cur_row) as usize));
            }
        }
        let line_start = text.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let cur_col = text[line_start..].chars().count();
        // BBC TAB: if the cursor is already past the target column,
        // move to a new line first, then pad to the column. (The
        // Python reference overwrites screen cells instead; this
        // intentionally follows BBC BASIC.)
        if target_col > cur_col {
            text.push_str(&" ".repeat(target_col - cur_col));
        } else if target_col < cur_col {
            text.push('\n');
            text.push_str(&" ".repeat(target_col));
        }
        Ok(())
    }

    /// Builds the text of a PRINT. `to_screen` is false for `PRINT#`.
    fn render_print(
        &mut self,
        items: &[PrintItem],
        newline: bool,
        to_screen: bool,
    ) -> Result<String> {
        let display = self.display && to_screen;
        let mut text = String::new();
        for (index, item) in items.iter().enumerate() {
            // On a display the cursor moves as each item prints, so
            // POS/VPOS inside a PRINT see the text before them.
            if display && !text.is_empty() {
                let before = core::mem::take(&mut text);
                self.out(before.as_bytes());
            }
            if let Expr::Call(name, args) = &item.expr {
                if name.eq_ignore_ascii_case("SPC") && args.len() == 1 {
                    // SPC(n): n spaces (PRINT only).
                    let n = self.eval(&args[0])?.as_int()?.clamp(0, 255) as usize;
                    text.push_str(&" ".repeat(n));
                    continue;
                }
                if name.eq_ignore_ascii_case("TAB") && (args.len() == 1 || args.len() == 2) {
                    self.render_tab(&mut text, args, display)?;
                    continue;
                }
            }
            let value = self.eval(&item.expr)?;
            let raw = match &value {
                Value::Num(n) => {
                    if !n.is_finite() {
                        return Err(BasicError::new("Number too big"));
                    }
                    format_number_at(*n, self.at_pct as i64)
                }
                Value::Str(s) => s.clone(),
                Value::Obj(_) => return Err(BasicError::new("Type mismatch")),
            };
            if index == 0 && matches!(value, Value::Num(_)) {
                let width = (self.at_pct & 0xFF) as usize;
                text.push_str(&format!("{raw:>width$}"));
            } else {
                text.push_str(&raw);
            }
            if item.sep == PrintSep::Comma {
                let column = if display {
                    self.column_after(&text)
                } else {
                    text.rsplit('\n').next().unwrap_or("").chars().count()
                };
                text.push_str(&" ".repeat(8 - (column % 8)));
            }
        }
        if newline {
            text.push('\n');
        }
        Ok(text)
    }
}

impl<C: ConsoleIO> Runtime<'static, C> {
    /// Creates a runtime owning its program text (REPL sessions,
    /// which rebuild the program as lines are edited).
    pub fn with_owned_program(program: Rc<Program>, console: C) -> Self {
        Self::with_program_ref(ProgramRef::Owned(program), console)
    }
}

impl<'a> Runtime<'a, QueueConsole> {
    pub fn new(program: &'a Program, input: Vec<String>) -> Self {
        Self::with_console_io(program, QueueConsole::new(input))
    }

    pub fn with_console(program: &'a Program, console: QueueConsole) -> Self {
        Self::with_console_io(program, console)
    }
}

/// Shared parameter-name list for FunctionDef/MethodDef: built
/// once at registration so calls clone Rc handles, not Strings.
fn shared_params(params: &[String]) -> Rc<Vec<Rc<str>>> {
    Rc::new(params.iter().map(|p| Rc::from(p.as_str())).collect())
}

/// Uppercase key without allocating when already uppercase.
fn upper_cow(name: &str) -> alloc::borrow::Cow<'_, str> {
    if name.bytes().all(|b| !b.is_ascii_lowercase()) {
        alloc::borrow::Cow::Borrowed(name)
    } else {
        alloc::borrow::Cow::Owned(name.to_ascii_uppercase())
    }
}

/// FN/PROC lookup key (uppercase, '.' -> '_') without allocating
/// in the common already-normalised case.
fn fn_key_cow(name: &str) -> alloc::borrow::Cow<'_, str> {
    let upper = upper_cow(name);
    match upper {
        alloc::borrow::Cow::Borrowed(stripped) if !stripped.contains('.') => {
            alloc::borrow::Cow::Borrowed(stripped)
        }
        cow => alloc::borrow::Cow::Owned(cow.replace('.', "_")),
    }
}

/// Evaluated call arguments: inline storage for the common
/// small-arity case (no heap allocation per call).
enum ArgValues {
    Small([Value; 4], usize),
    Heap(Vec<Value>),
}

impl ArgValues {
    fn as_slice(&self) -> &[Value] {
        match self {
            ArgValues::Small(buf, len) => &buf[..*len],
            ArgValues::Heap(values) => values,
        }
    }
}

/// Whether a statement list contains an ENDPROC/ENDFUNCTION at
/// its top level or inside an inline IF branch.
fn stmts_contain_enddef(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|stmt| match stmt {
        Stmt::EndDef => true,
        Stmt::If {
            then_body,
            else_body,
            ..
        } => stmts_contain_enddef(then_body) || stmts_contain_enddef(else_body),
        _ => false,
    })
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// BBC TIME$ string: "%a,%d %b %y.%H:%M:%S" (Python reference format).
/// The hosted std build computes UTC (std has no local-time zone API
/// without a crate); bare-metal builds return an empty string.
#[cfg(feature = "std")]
fn time_dollar_string() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let secs_of_day = secs.rem_euclid(86400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let weekday = (days + 4).rem_euclid(7) as usize;
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{},{:02} {} {:02}.{:02}:{:02}:{:02}",
        DAYS[weekday],
        d,
        MONTHS[(m - 1) as usize],
        year.rem_euclid(100),
        hour,
        minute,
        second
    )
}

#[cfg(not(feature = "std"))]
fn time_dollar_string() -> String {
    String::new()
}

/// Variable lookup without allocating: exact (already-uppercase
/// parser) names hit directly; the uppercase fallback only runs
/// for mixed-case callers.
fn var_get<'a>(vars: &'a HashMap<String, Value>, name: &str) -> Option<&'a Value> {
    vars.get(name)
        .or_else(|| vars.get(&name.to_ascii_uppercase()))
}

/// Variable store without allocating when the slot already exists.
fn var_insert(vars: &mut HashMap<String, Value>, name: &str, value: Value) {
    if let Some(slot) = vars.get_mut(name) {
        *slot = value;
        return;
    }
    let upper = name.to_ascii_uppercase();
    if upper != name {
        if let Some(slot) = vars.get_mut(&upper) {
            *slot = value;
            return;
        }
    }
    vars.insert(upper, value);
}

/// Field-store coercion (mirrors the original's `coerce` for object
/// fields): stricter than plain variables - a string into a numeric
/// field (or vice versa) is a Type mismatch. Objects pass through.
fn coerce_field_value(name: &str, value: Value) -> Result<Value> {
    if matches!(value, Value::Obj(_)) {
        return Ok(value);
    }
    if name.ends_with('$') {
        return match value {
            Value::Str(_) => Ok(value),
            _ => Err(BasicError::new("Type mismatch")),
        };
    }
    if name.ends_with('%') {
        let rounded = floor_f64(value.as_num()? + 0.5);
        return Ok(Value::Num(rounded as i64 as i32 as f64));
    }
    match value {
        Value::Num(_) => Ok(value),
        _ => Err(BasicError::new("Type mismatch")),
    }
}

fn coerce_for_name(name: &str, value: Value) -> Result<Value> {
    if matches!(value, Value::Obj(_)) {
        return Ok(value);
    }
    if name.ends_with('$') {
        Ok(Value::Str(value.as_str()))
    } else if name.ends_with('%') {
        // Integer variables round half-up (floor(x + 0.5)) and wrap
        // to signed 32-bit, as in the original.
        let rounded = floor_f64(value.as_num()? + 0.5);
        Ok(Value::Num(rounded as i64 as i32 as f64))
    } else {
        Ok(value)
    }
}

/// `IS` identity: object identity for objects (NOTHING compares
/// equal to NOTHING), value equality otherwise.
fn values_identical(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Obj(a), Value::Obj(b)) => {
            Rc::ptr_eq(a, b) || (a.borrow().class.is_empty() && b.borrow().class.is_empty())
        }
        _ => left == right,
    }
}

fn bool_value(value: bool) -> Value {
    Value::Num(if value { -1.0 } else { 0.0 })
}

fn one_num(values: &[Value], f: impl Fn(f64) -> f64) -> Result<Value> {
    let value = values
        .first()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .as_num()?;
    Ok(Value::Num(f(value)))
}

fn one_str(values: &[Value]) -> Result<String> {
    Ok(values
        .first()
        .ok_or_else(|| BasicError::new("Mistake"))?
        .as_str())
}

fn is_for(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::For { .. })
}
fn is_next(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Next(_))
}
fn is_while(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::While(_))
}
fn is_endwhile(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::EndWhile)
}
fn is_repeat(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Repeat)
}
fn is_until(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Until(_))
}

/// One stored REPL program line: raw body (for LIST) + parsed form.
#[derive(Clone)]
struct StoredLine {
    body: String,
    statements: Rc<Vec<Stmt>>,
}

const REPL_HELP: &str = "  AUTO [start[,step]]\n  RENUMBER [start[,step]]\n  LVAR\n  LIST [n|a-b|a-|-b]\n  LOAD/SAVE/APPEND file\n  EDIT [n]\n  TRACE ON|OFF\n  STEP ON|OFF\n  BREAK/UNBREAK [n]\n  NEW\n  OLD\n  RUN\n  QUIT\n";

/// Interactive session: a persistent interpreter plus a stored
/// program edited line by line (mirrors the original's
/// `enter_line` semantics: numbered lines store/replace/delete,
/// unnumbered lines are commands or immediate statements).
pub struct Session<C: ConsoleIO = QueueConsole> {
    rt: Runtime<'static, C>,
    keys: alloc::collections::BTreeMap<i64, String>,
    lines: HashMap<u32, StoredLine>,
    auto: Option<(u32, u32)>,
    old_program: Option<HashMap<u32, StoredLine>>,
    quit: bool,
}

impl<C: ConsoleIO> Session<C> {
    pub fn new(console: C) -> Self {
        Self {
            rt: Runtime::with_owned_program(
                Rc::new(Program {
                    lines: Vec::new(),
                    source: String::new(),
                }),
                console,
            ),
            keys: Default::default(),
            lines: HashMap::new(),
            auto: None,
            old_program: None,
            quit: false,
        }
    }

    pub fn is_quit(&self) -> bool {
        self.quit
    }

    pub fn prompt(&self) -> String {
        match self.auto {
            Some((next, _)) => format!("AUTO {next}> "),
            None => "> ".to_string(),
        }
    }

    /// Drains buffered console output (queue consoles; direct
    /// consoles write through and return "").
    pub fn take_output(&mut self) -> String {
        self.rt.console.take_output()
    }

    /// Reads the next console input line (the REPL command loop
    /// and BASIC INPUT share the same console).
    pub fn read_line(&mut self) -> Option<String> {
        match self.rt.input_line() {
            Ok(line) => line,
            // Escape at the prompt just abandons the line.
            Err(_) => {
                self.rt.out(b"\nEscape\n");
                Some(String::new())
            }
        }
    }

    /// Sets the nested-call depth cap for programs run in this session
    /// (see [`Runtime::with_call_depth_limit`]).
    pub fn set_call_depth_limit(&mut self, limit: usize) {
        self.rt.call_depth_limit = limit;
    }

    /// Prints text through the screen (the REPL prompt, messages).
    pub fn emit(&mut self, text: &str) {
        self.rt.out(text.as_bytes());
    }

    /// Shows the current screen on a display console (after a command
    /// finishes, before waiting at the prompt).
    pub fn refresh(&mut self) {
        self.rt.show(false);
    }

    fn write_out(&mut self, text: &str) {
        self.rt.out(text.as_bytes());
    }

    fn print_error(&mut self, message: &str) {
        self.write_out(&format!("\n{message}\n"));
    }

    /// Enters one typed line (without its terminator).
    pub fn enter_line(&mut self, raw: &str) {
        let raw = raw.trim_end();
        if let Some((next, _step)) = self.auto {
            let text = raw.trim();
            if text.is_empty() {
                return;
            }
            if text == "." || text.eq_ignore_ascii_case("AUTO OFF") {
                self.auto = None;
                self.write_out("AUTO OFF\n");
                return;
            }
            if !text.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                self.enter_numbered(next, text);
                return;
            }
        }
        let trimmed = raw.trim_start();
        let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            if let Ok(ln) = digits.parse::<u32>() {
                let body = trimmed[digits.len()..].trim();
                self.enter_numbered(ln, body);
                return;
            }
        }
        self.immediate(raw.trim());
    }

    fn enter_numbered(&mut self, ln: u32, body: &str) {
        if body.is_empty() {
            self.lines.remove(&ln);
        } else {
            match crate::parser::parse_program(&format!("{ln} {body}")) {
                Ok(parsed) if parsed.lines.len() == 1 => {
                    self.lines.insert(
                        ln,
                        StoredLine {
                            body: body.to_string(),
                            statements: parsed.lines[0].statements.clone(),
                        },
                    );
                }
                Ok(_) => {
                    self.print_error("Mistake");
                    return;
                }
                Err(error) => {
                    self.print_error(&error.message);
                    return;
                }
            }
        }
        self.rebuild_program();
        if let Some((_, step)) = self.auto {
            self.auto = Some((ln.saturating_add(step), step));
        }
    }

    fn rebuild_program(&mut self) {
        let lines: Vec<Line> = self
            .lines
            .iter()
            .map(|(number, stored)| Line {
                number: *number,
                statements: stored.statements.clone(),
            })
            .collect();
        self.rt.program = ProgramRef::Owned(Rc::new(Program {
            lines,
            source: String::new(),
        }));
        self.rt.reset_program_state();
    }

    fn immediate(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let upper = text.to_ascii_uppercase();
        if upper == "QUIT" || upper == "EXIT" {
            self.quit = true;
            return;
        }
        if upper == "RUN" {
            self.run_stored();
            return;
        }
        if upper == "NEW" {
            self.old_program = Some(core::mem::take(&mut self.lines));
            self.rt.reset_state();
            self.rebuild_program();
            return;
        }
        if upper == "OLD" {
            match self.old_program.clone() {
                Some(old) => {
                    self.lines = old;
                    self.rebuild_program();
                }
                None => self.write_out("No old program\n"),
            }
            return;
        }
        if upper == "HELP" {
            self.write_out(REPL_HELP);
            return;
        }
        if upper == "AUTO" || upper.starts_with("AUTO ") {
            self.auto_command(text);
            return;
        }
        if upper == "LIST" || upper == "LISTO" || upper.starts_with("LIST ") {
            self.list_command(text, upper == "LISTO");
            return;
        }
        if upper == "RENUMBER" || upper.starts_with("RENUMBER ") {
            self.renumber_command(text);
            return;
        }
        if upper == "LVAR" {
            self.lvar_command();
            return;
        }
        if upper == "KEY" || upper.starts_with("KEY ") {
            let arg = text[3..].trim();
            let mut entered = false;
            if !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(n) = arg.parse::<i64>() {
                    if let Some(cmd) = self.keys.get(&n).cloned() {
                        entered = true;
                        self.enter_line(&cmd);
                    }
                }
            }
            if !entered {
                let list: Vec<String> = self.keys.keys().map(|k| k.to_string()).collect();
                self.write_out(&format!("Keys: {}\n", list.join(" ")));
            }
            return;
        }
        if upper == "TRACE" || upper.starts_with("TRACE ") {
            let arg = text[5..].trim().to_ascii_uppercase();
            let on = arg != "OFF" && arg != "0";
            self.rt.trace_on = on;
            self.write_out(if on { "TRACE ON\n" } else { "TRACE OFF\n" });
            return;
        }
        if upper == "STEP" || upper.starts_with("STEP ") {
            let arg = text[4..].trim().to_ascii_uppercase();
            if matches!(arg.as_str(), "ON" | "OFF" | "1" | "0") {
                let on = matches!(arg.as_str(), "ON" | "1");
                self.rt.step_on = on;
                self.rt.step_last_line = None;
                self.write_out(if on { "STEP ON\n" } else { "STEP OFF\n" });
            }
            return;
        }
        if upper == "BREAK" || upper.starts_with("BREAK ") {
            let arg = text[5..].trim();
            if arg.is_empty() {
                let list: Vec<String> = self.rt.breaks.iter().map(|n| n.to_string()).collect();
                self.write_out(&format!("Breakpoints: {}\n", list.join(" ")));
            } else if let Ok(n) = arg.parse::<i64>() {
                self.rt.breaks.insert(n);
            }
            return;
        }
        if upper == "UNBREAK" || upper.starts_with("UNBREAK ") {
            let arg = text[7..].trim();
            if let Ok(n) = arg.parse::<i64>() {
                self.rt.breaks.remove(&n);
            } else {
                self.rt.breaks.clear();
            }
            return;
        }
        if upper == "EDIT" || upper.starts_with("EDIT ") {
            self.edit_command(text);
            return;
        }
        if upper.starts_with("LOAD ")
            || upper.starts_with("SAVE ")
            || upper.starts_with("SAVEO ")
            || upper.starts_with("APPEND ")
        {
            self.file_command(text);
            return;
        }
        if text.starts_with('*') {
            self.star_command(text);
            return;
        }
        self.exec_immediate(text);
    }

    fn auto_command(&mut self, text: &str) {
        let arg = text[4..].trim();
        if arg.eq_ignore_ascii_case("OFF") {
            self.auto = None;
            self.write_out("AUTO OFF\n");
            return;
        }
        let compact: String = arg.chars().filter(|c| !c.is_whitespace()).collect();
        let (start, step) = if compact.is_empty() {
            let step = 10u32;
            let start = self
                .lines
                .keys()
                .max()
                .map(|max| max.saturating_add(step))
                .unwrap_or(10);
            (start, step)
        } else {
            let parts: Vec<&str> = compact.split(',').collect();
            let parse = |s: &str| s.parse::<u32>().ok();
            let start = parts.first().and_then(|s| parse(s));
            let step = if parts.len() > 1 {
                parse(parts[1])
            } else {
                Some(10)
            };
            match (start, step) {
                (Some(start), Some(step)) if parts.len() <= 2 && step > 0 => (start, step),
                _ => {
                    self.print_error("Mistake");
                    return;
                }
            }
        };
        self.auto = Some((start, step));
        self.write_out(&format!("AUTO {start},{step}\n"));
    }

    fn list_command(&mut self, text: &str, listo: bool) {
        if listo {
            self.print_list(None, None);
            return;
        }
        let arg: String = text[4..].chars().filter(|c| !c.is_whitespace()).collect();
        if arg.is_empty() {
            self.print_list(None, None);
            return;
        }
        if let Ok(n) = arg.parse::<u32>() {
            self.print_list(Some(n), Some(n));
            return;
        }
        if let Some((a, b)) = arg.split_once('-') {
            let lo = if a.is_empty() {
                None
            } else {
                match a.parse::<u32>() {
                    Ok(n) => Some(n),
                    Err(_) => {
                        self.print_error("Mistake");
                        return;
                    }
                }
            };
            let hi = if b.is_empty() {
                None
            } else {
                match b.parse::<u32>() {
                    Ok(n) => Some(n),
                    Err(_) => {
                        self.print_error("Mistake");
                        return;
                    }
                }
            };
            if lo.is_none() && hi.is_none() {
                self.print_error("Mistake");
                return;
            }
            self.print_list(lo, hi);
            return;
        }
        self.print_error("Mistake");
    }

    fn print_list(&mut self, lo: Option<u32>, hi: Option<u32>) {
        let mut out = String::new();
        let mut numbers: Vec<u32> = self.lines.keys().copied().collect();
        numbers.sort_unstable();
        for number in &numbers {
            let stored = &self.lines[number];
            if lo.is_some_and(|lo| *number < lo) || hi.is_some_and(|hi| *number > hi) {
                continue;
            }
            out.push_str(&format!("{number} {}\n", stored.body));
        }
        self.write_out(&out);
    }

    fn renumber_command(&mut self, text: &str) {
        let arg: String = text[8..].chars().filter(|c| !c.is_whitespace()).collect();
        let (start, step) = (10u32, 10u32);
        let (start, step) = if arg.is_empty() {
            (start, step)
        } else {
            let parts: Vec<&str> = arg.split(',').collect();
            let s = parts.first().and_then(|p| p.parse::<u32>().ok());
            let st = if parts.len() > 1 {
                parts[1].parse::<u32>().ok()
            } else {
                Some(10)
            };
            match (s, st) {
                (Some(s), Some(st)) if parts.len() <= 2 && st > 0 => (s, st),
                _ => {
                    self.print_error("Mistake");
                    return;
                }
            }
        };
        self.renumber(start, step);
    }

    fn renumber(&mut self, start: u32, step: u32) {
        if step == 0 {
            self.print_error("Mistake");
            return;
        }
        let old_keys: Vec<u32> = self.lines.keys().cloned().collect();
        let mut mapping: HashMap<u32, u32> = HashMap::new();
        for (i, old) in old_keys.iter().enumerate() {
            mapping.insert(*old, start + (i as u32) * step);
        }
        let old_lines = core::mem::take(&mut self.lines);
        let mut new_lines: HashMap<u32, StoredLine> = HashMap::new();
        for old in old_keys {
            let stored = old_lines.get(&old).unwrap().clone();
            let new_number = mapping[&old];
            // Rewrite GOTO/GOSUB/RESTORE line references in the body.
            let rewritten = rewrite_line_refs(&stored.body, &mapping);
            match crate::parser::parse_program(&format!("{new_number} {rewritten}")) {
                Ok(parsed) if parsed.lines.len() == 1 => {
                    new_lines.insert(
                        new_number,
                        StoredLine {
                            body: rewritten,
                            statements: parsed.lines[0].statements.clone(),
                        },
                    );
                }
                _ => {
                    self.lines = old_lines;
                    self.print_error("Mistake");
                    return;
                }
            }
        }
        self.lines = new_lines;
        self.rebuild_program();
    }

    /// Line-oriented EDIT session (mirrors the Python reference):
    /// EDIT [n] lists line n (or the whole program), EDIT PROC|FN
    /// [name] lists matching definitions, then prompts EDIT> for
    /// F needle / R old>>new / L / D n / numbered replacements /
    /// replacement text for the current line, until blank/Q.
    fn edit_command(&mut self, text: &str) {
        let rest = text[4..].trim();
        let upper_rest = rest.to_ascii_uppercase();
        let mut cur: Option<u32> = None;
        if upper_rest.starts_with("PROC") || upper_rest.starts_with("FN") {
            let mut parts = rest.split_whitespace();
            let kind = parts.next().unwrap_or("").to_ascii_uppercase();
            let name = parts.next().map(|s| s.to_string());
            let mut nums: Vec<u32> = self.lines.keys().copied().collect();
            nums.sort_unstable();
            for n in nums {
                let Some(stored) = self.lines.get(&n) else {
                    continue;
                };
                let trimmed = stored.body.trim_start().to_ascii_uppercase();
                let head = format!("DEF {kind}");
                if !trimmed.starts_with(&head) {
                    continue;
                }
                if let Some(name) = &name {
                    let after = trimmed[head.len()..].trim_start();
                    let word: String = after
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
                        .collect();
                    if !word.eq_ignore_ascii_case(name) {
                        continue;
                    }
                }
                let body = self.lines[&n].body.clone();
                self.write_out(&format!("{n} {body}\n"));
            }
        } else if let Ok(n) = rest.parse::<u32>() {
            cur = Some(n);
            if let Some(stored) = self.lines.get(&n) {
                let body = stored.body.clone();
                self.write_out(&format!("{n} {body}\n"));
            }
        } else {
            self.print_list(None, None);
        }
        loop {
            self.write_out("EDIT> ");
            let Some(line) = self.read_line() else {
                return;
            };
            let t = line.trim();
            if t.is_empty()
                || t.eq_ignore_ascii_case("Q")
                || t.eq_ignore_ascii_case("QUIT")
                || t.eq_ignore_ascii_case("EXIT")
            {
                return;
            }
            let tu = t.to_ascii_uppercase();
            if tu.starts_with("F ") {
                let needle = t[2..].trim().to_ascii_uppercase();
                let mut nums: Vec<u32> = self.lines.keys().copied().collect();
                nums.sort_unstable();
                for n in nums {
                    let body = self.lines[&n].body.clone();
                    if body.to_ascii_uppercase().contains(&needle) {
                        self.write_out(&format!("{n} {body}\n"));
                    }
                }
            } else if tu.starts_with("R ") && t.contains(">>") {
                let (old, new) = t[2..].split_once(">>").unwrap_or(("", ""));
                let mut count = 0usize;
                let mut changed: Vec<(u32, String)> = Vec::new();
                let mut nums: Vec<u32> = self.lines.keys().copied().collect();
                nums.sort_unstable();
                for n in nums {
                    let body = self.lines[&n].body.clone();
                    let c = if old.is_empty() {
                        0
                    } else {
                        body.matches(old).count()
                    };
                    if c > 0 {
                        count += c;
                        changed.push((n, body.replace(old, new)));
                    }
                }
                for (n, new_body) in changed {
                    self.enter_numbered(n, &new_body);
                }
                self.write_out(&format!("{count} replacement(s)\n"));
            } else if tu == "L" || tu == "LIST" {
                self.print_list(None, None);
            } else if tu.starts_with("D ") && t[2..].trim().parse::<u32>().is_ok() {
                let n: u32 = t[2..].trim().parse().unwrap();
                self.lines.remove(&n);
                self.rebuild_program();
            } else if t.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                self.enter_line(t);
            } else if let Some(cur_line) = cur {
                self.enter_line(&format!("{cur_line} {t}"));
            } else {
                self.write_out("Mistake\n");
            }
        }
    }

    fn lvar_command(&mut self) {
        let entries: Vec<(String, String)> = self
            .rt
            .vars
            .iter()
            .map(|(name, value)| {
                let text = match value {
                    Value::Str(s) => s.clone(),
                    Value::Obj(data) => {
                        let class = data.borrow().class.clone();
                        if class.is_empty() {
                            "<NOTHING>".to_string()
                        } else {
                            format!("<{class}>")
                        }
                    }
                    Value::Num(n) => format_number_at(*n, self.rt.at_pct as i64),
                };
                (name.clone(), text)
            })
            .collect();
        let mut out = String::new();
        for (name, text) in entries {
            out.push_str(&format!("{name}={text}\n"));
        }
        self.write_out(&out);
    }

    #[cfg(feature = "std")]
    fn file_command(&mut self, text: &str) {
        let verb_end = text.find(char::is_whitespace).unwrap_or(text.len());
        let verb = text[..verb_end].to_ascii_uppercase();
        let fname = text[verb_end..].trim().trim_matches('"');
        if fname.is_empty() {
            self.write_out("Mistake\n");
            return;
        }
        match verb.as_str() {
            "LOAD" => {
                self.load_path(fname, true);
            }
            "APPEND" => {
                self.load_path(fname, false);
            }
            "SAVE" | "SAVEO" if self.save_path(fname).is_err() => {
                self.write_out("No such file\n");
            }
            "SAVE" | "SAVEO" => {}
            _ => {}
        }
    }

    #[cfg(not(feature = "std"))]
    fn file_command(&mut self, _text: &str) {
        self.write_out("Mistake\n");
    }

    #[cfg(feature = "std")]
    fn save_path(&self, path: &str) -> std::io::Result<()> {
        let mut text = String::new();
        for (number, stored) in &self.lines {
            text.push_str(&format!("{number} {}\n", stored.body));
        }
        std::fs::write(path, text)
    }

    #[cfg(feature = "std")]
    fn load_path(&mut self, path: &str, reset: bool) -> bool {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(_) => {
                self.write_out("No such file\n");
                return false;
            }
        };
        if reset {
            self.lines.clear();
            self.rt.reset_state();
        }
        for raw_line in text.lines() {
            if !self.enter_file_line(raw_line) {
                break;
            }
        }
        self.rebuild_program();
        true
    }

    /// Stores one numbered line from a loaded file. Returns false
    /// (stopping the load) after reporting an error.
    #[cfg(feature = "std")]
    fn enter_file_line(&mut self, raw_line: &str) -> bool {
        let s = raw_line.trim();
        if s.is_empty() {
            return true;
        }
        let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            self.print_error("Bad program");
            return false;
        }
        let Ok(ln) = digits.parse::<u32>() else {
            self.print_error("Bad program");
            return false;
        };
        let body = s[digits.len()..].trim();
        if body.is_empty() {
            self.lines.remove(&ln);
            return true;
        }
        match crate::parser::parse_program(&format!("{ln} {body}")) {
            Ok(parsed) if parsed.lines.len() == 1 => {
                self.lines.insert(
                    ln,
                    StoredLine {
                        body: body.to_string(),
                        statements: parsed.lines[0].statements.clone(),
                    },
                );
                true
            }
            _ => {
                self.print_error("Mistake");
                false
            }
        }
    }

    fn star_command(&mut self, text: &str) {
        #[cfg(feature = "std")]
        {
            let body = text[1..].trim();
            let mut parts = body.splitn(2, char::is_whitespace);
            let cmd = parts.next().unwrap_or("").to_ascii_uppercase();
            let arg = parts.next().unwrap_or("").trim().trim_matches('"');
            match cmd.as_str() {
                "CAT" => {
                    let dir = if arg.is_empty() { "." } else { arg };
                    match std::fs::read_dir(dir) {
                        Ok(entries) => {
                            let mut names: Vec<String> = entries
                                .flatten()
                                .filter_map(|e| e.file_name().into_string().ok())
                                .filter(|name| name.ends_with(".bas"))
                                .collect();
                            names.sort();
                            let mut out = String::new();
                            for name in names {
                                out.push_str(&name);
                                out.push(' ');
                            }
                            out.push('\n');
                            self.write_out(&out);
                        }
                        Err(_) => self.write_out("No such directory\n"),
                    }
                }
                "DIR" => {
                    if let Ok(dir) = std::env::current_dir() {
                        self.write_out(&format!("{}\n", dir.display()));
                    }
                }
                "KEY" => match arg.split_once(',') {
                    Some((n, text))
                        if !n.trim().is_empty() && n.trim().bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        if let Ok(k) = n.trim().parse::<i64>() {
                            self.keys.insert(k, text.trim().to_string());
                        }
                    }
                    _ => {
                        let list: Vec<String> = self.keys.keys().map(|k| k.to_string()).collect();
                        self.write_out(&format!("Keys: {}\n", list.join(" ")));
                    }
                },
                "TYPE" => match std::fs::read_to_string(arg) {
                    Ok(content) => self.write_out(&content),
                    Err(_) => self.write_out("No such file\n"),
                },
                "SAVE" => {
                    if arg.is_empty() {
                        self.write_out("Mistake\n");
                    } else if self.save_path(arg).is_ok() {
                        self.write_out(&format!("Saved {arg}\n"));
                    } else {
                        self.write_out("No such file\n");
                    }
                }
                "LOAD" => {
                    if self.load_path(arg, true) {
                        self.write_out("\n");
                    }
                }
                "CHAIN" => {
                    if self.load_path(arg, true) {
                        self.write_out("\n");
                        self.run_stored();
                    }
                }
                "CHDIR" => match std::env::set_current_dir(arg) {
                    Ok(()) => {
                        if let Ok(dir) = std::env::current_dir() {
                            self.write_out(&format!("Dir. {}\n", dir.display()));
                        }
                    }
                    Err(_) => self.write_out("No such directory\n"),
                },
                "EXEC" => match std::fs::read_to_string(arg) {
                    Ok(content) => {
                        for line in content.lines() {
                            self.enter_line(line);
                        }
                    }
                    Err(_) => self.write_out("No such file\n"),
                },
                "RENUMBER" => {
                    let a: String = arg.chars().filter(|c| !c.is_whitespace()).collect();
                    let parsed = if a.is_empty() {
                        Some((10u32, 10u32))
                    } else {
                        let parts: Vec<&str> = a.split(',').collect();
                        let st = if parts.len() > 1 {
                            parts[1].parse::<u32>().ok()
                        } else {
                            Some(10)
                        };
                        match (parts.first().and_then(|x| x.parse::<u32>().ok()), st) {
                            (Some(st0), Some(st1)) if parts.len() <= 2 && st1 > 0 => {
                                Some((st0, st1))
                            }
                            _ => None,
                        }
                    };
                    match parsed {
                        Some((start, step)) => {
                            self.renumber(start, step);
                            self.write_out("Renumbered\n");
                        }
                        None => self.write_out("Mistake\n"),
                    }
                }
                "LVAR" => {
                    let mut out = String::new();
                    for name in self.rt.vars.keys() {
                        out.push_str(name);
                        out.push('\n');
                    }
                    self.write_out(&out);
                }
                "DELETE" => match std::fs::remove_file(arg) {
                    Ok(()) => self.write_out("Deleted\n"),
                    Err(_) => self.write_out("No such file\n"),
                },
                // No-ops in the Rust screen model: *FX takes no
                // action in the reference either, and pointer
                // visibility has no rendering counterpart here.
                "FX" | "POINTER" => {}
                "HELP" => {
                    self.write_out("SOPHIE BASIC v0.5: *SAVE *LOAD *CHAIN *CAT *DIR *CHDIR *TYPE *EXEC *DELETE *RENUMBER *LVAR *FX *POINTER *HELP *EDIT\n");
                }
                _ => self.write_out("Bad command\n"),
            }
        }
        #[cfg(not(feature = "std"))]
        {
            let _ = text;
            self.write_out("Bad command\n");
        }
    }

    fn run_stored(&mut self) {
        if self.lines.is_empty() {
            return;
        }
        if let Err(message) = self.run_current() {
            self.print_error(&message);
        }
    }

    /// Loads a program file the way `sophie FILE.bas` does (numbered or
    /// unnumbered lines, `USE`/`LIBRARY` merged) and runs it in this
    /// session. A fully numbered program also stays in memory for
    /// `LIST`, `RUN` and `SAVE`. Errors are reported on screen with
    /// their line number.
    #[cfg(feature = "std")]
    pub fn run_file(&mut self, path: &str) {
        let file = std::path::Path::new(path);
        let source = match std::fs::read_to_string(file) {
            Ok(source) => source,
            Err(error) => {
                self.print_error(&format!("Cannot load {path}: {error}"));
                return;
            }
        };
        let _ = file;
        let program = match load_program_file(path) {
            Ok(program) => program,
            Err(error) => {
                self.print_error(&error.to_string());
                return;
            }
        };
        self.rt.reset_state();
        self.install_program(&source, program);
        let error = self.run_current_detailed();
        if let Some(message) = error {
            self.print_error(&message);
        }
    }

    /// Makes `program` (loaded from `source`) the current program. A
    /// fully numbered program also goes into the line store, so `LIST`,
    /// `RUN` and `SAVE` work on it afterwards.
    #[cfg(feature = "std")]
    fn install_program(&mut self, source: &str, program: Program) {
        let numbered = source.lines().all(|line| {
            let line = line.trim();
            line.is_empty() || line.starts_with(|c: char| c.is_ascii_digit())
        });
        self.lines.clear();
        if numbered {
            for raw_line in source.lines() {
                if !self.enter_file_line(raw_line) {
                    break;
                }
            }
        }
        self.rt.program = ProgramRef::Owned(Rc::new(program));
        self.rt.reset_program_state();
    }

    /// After a run: if the program ran `CHAIN`, loads the next program
    /// (variables reset except A%-Z%) and returns true to run it.
    fn take_chain(&mut self) -> core::result::Result<bool, String> {
        let Some(path) = self.rt.pending_chain.take() else {
            return Ok(false);
        };
        #[cfg(feature = "std")]
        {
            let source = std::fs::read_to_string(&path)
                .map_err(|error| format!("Cannot load {path:?}: {error}"))?;
            let program = load_program_file(&path).map_err(|error| error.to_string())?;
            let resident = self.rt.resident_integers();
            self.install_program(&source, program);
            self.rt.reset_state();
            self.rt.vars.extend(resident);
            Ok(true)
        }
        #[cfg(not(feature = "std"))]
        {
            let _ = path;
            Err("CHAIN needs a filing system".to_string())
        }
    }

    /// Runs the current program; errors carry their line number.
    #[cfg(feature = "std")]
    fn run_current_detailed(&mut self) -> Option<String> {
        self.run_current_with(true).err()
    }

    /// Runs any further programs the last one `CHAIN`ed to.
    fn run_current_chained(&mut self) -> core::result::Result<(), String> {
        while self.take_chain()? {
            self.run_current_once(false, true)?;
        }
        Ok(())
    }

    /// Runs the current program; errors are reported without a line
    /// number, as the REPL always has.
    fn run_current(&mut self) -> core::result::Result<(), String> {
        self.run_current_with(false)
    }

    fn run_current_with(&mut self, with_line: bool) -> core::result::Result<(), String> {
        let mut keep_resident = false;
        loop {
            self.run_current_once(with_line, keep_resident)?;
            if !self.take_chain()? {
                return Ok(());
            }
            keep_resident = true;
        }
    }

    /// Runs the current program from a fresh variable space (RUN clears
    /// every variable, as in the Python reference). A `CHAIN`ed program
    /// keeps the resident integers A%-Z%, as on the BBC Micro.
    fn run_current_once(
        &mut self,
        with_line: bool,
        keep_resident: bool,
    ) -> core::result::Result<(), String> {
        let resident = if keep_resident {
            self.rt.resident_integers()
        } else {
            Vec::new()
        };
        let rt = &mut self.rt;
        rt.vars.clear();
        rt.vars.extend(resident);
        rt.arrays.clear();
        rt.frames.clear();
        rt.private_store.clear();
        rt.private_calls.clear();
        rt.call_stack.clear();
        rt.local_shadow.clear();
        rt.me_stack.clear();
        rt.with_stack.clear();
        rt.error_active = false;
        rt.data_pos = 0;
        rt.return_value = None;
        rt.call_depth = 0;
        rt.asm_next = 0x8000;
        rt.p_percent = 0x8000;
        rt.classes.clear();
        rt.classes_scanned = false;
        let end = rt.program().lines.len();
        let result = rt.exec_lines(0, end, false);
        match result {
            Ok(Flow::End | Flow::Next | Flow::JumpTo(..)) => Ok(()),
            Ok(Flow::Goto(line)) => Err(format!("No such line {line}")),
            Ok(Flow::Exit(kind)) => Err(format!("EXIT {} outside loop", kind.as_str())),
            Ok(Flow::Return) => Err("Not in a PROC/FN".to_string()),
            Err(error) if with_line => Err(error.to_string()),
            Err(error) => Err(error.message),
        }
    }

    fn exec_immediate(&mut self, text: &str) {
        let parsed = match crate::parser::parse_program(text) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.print_error(&error.message);
                return;
            }
        };
        if parsed.lines.is_empty() {
            return;
        }
        // Block closers/continuations need program lines around them.
        if let Some(first) = parsed.lines[0].statements.first() {
            if let Some(keyword) = continuation_keyword(first) {
                self.print_error(&format!(
                    "Mistake: {keyword} needs a line number; number every line of a block"
                ));
                return;
            }
        }
        let mut lines: Vec<Line> = self
            .lines
            .iter()
            .map(|(number, stored)| Line {
                number: *number,
                statements: stored.statements.clone(),
            })
            .collect();
        let start = lines.len();
        for line in parsed.lines {
            lines.push(Line {
                number: 0,
                statements: line.statements,
            });
        }
        let end = lines.len();
        self.rt.program = ProgramRef::Owned(Rc::new(Program {
            lines,
            source: String::new(),
        }));
        self.rt.reset_program_state();
        let result = self.rt.exec_lines(start, end, false);
        self.rebuild_program();
        match result {
            Ok(Flow::End | Flow::Next | Flow::JumpTo(..)) => {}
            Ok(Flow::Goto(line)) => self.print_error(&format!("No such line {line}")),
            Ok(Flow::Exit(kind)) => {
                self.print_error(&format!("EXIT {} outside loop", kind.as_str()))
            }
            Ok(Flow::Return) => self.print_error("Not in a PROC/FN"),
            Err(error) => self.print_error(&error.message),
        }
        // `CHAIN "file"` typed at the prompt: load and run the program
        // (the Python reference's CHAIN command), keeping A%-Z%.
        match self.take_chain() {
            Ok(true) => {
                let result = self
                    .run_current_once(false, true)
                    .and_then(|()| self.run_current_chained());
                if let Err(message) = result {
                    self.print_error(&message);
                }
            }
            Ok(false) => {}
            Err(message) => self.print_error(&message),
        }
    }
}

impl Session<QueueConsole> {
    pub fn with_input(input: Vec<String>) -> Self {
        Self::new(QueueConsole::new(input))
    }
}

/// Keywords that are meaningless as immediate statements.
fn continuation_keyword(stmt: &Stmt) -> Option<&'static str> {
    Some(match stmt {
        Stmt::Else | Stmt::ElseWithIf(_) => "ELSE",
        Stmt::EndIf => "ENDIF",
        Stmt::Next(_) => "NEXT",
        Stmt::Until(_) => "UNTIL",
        Stmt::EndWhile => "ENDWHILE",
        Stmt::When { .. } => "WHEN",
        Stmt::Otherwise { .. } => "OTHERWISE",
        Stmt::EndCase => "ENDCASE",
        Stmt::EndDef => "ENDPROC",
        Stmt::MethodEnd => "ENDSUB",
        Stmt::EndProperty => "ENDPROPERTY",
        Stmt::EndWith => "ENDWITH",
        Stmt::PropSectionEnd => "ENDGET",
        _ => return None,
    })
}

/// Rewrites GOTO/GOSUB/RESTORE numeric targets found in `mapping`,
/// via the token stream (numbers following those keywords only).
fn rewrite_line_refs(body: &str, mapping: &HashMap<u32, u32>) -> String {
    let Ok(mut tokens) = crate::lexer::lex_line(body) else {
        return body.to_string();
    };
    let mut prev_keyword = false;
    for token in tokens.iter_mut() {
        let keyword =
            token.is_ident("GOTO") || token.is_ident("GOSUB") || token.is_ident("RESTORE");
        if prev_keyword {
            if let crate::lexer::Token::Number(n) = token {
                if *n >= 0.0 && *n == (*n as i64) as f64 {
                    if let Some(new) = mapping.get(&(*n as u32)) {
                        *n = *new as f64;
                    }
                }
            }
        }
        prev_keyword = keyword;
    }
    let mut out = String::new();
    for (i, token) in tokens.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        match token {
            crate::lexer::Token::Number(n) => out.push_str(&format_number(*n)),
            crate::lexer::Token::Str(s) => {
                out.push('"');
                out.push_str(&s.replace('"', "\"\""));
                out.push('"');
            }
            crate::lexer::Token::Ident(s) => out.push_str(s),
            crate::lexer::Token::Sym(c) => out.push(*c),
            crate::lexer::Token::Op(s) => out.push_str(s),
        }
    }
    out
}

pub fn run_program(program: &Program, input: Vec<String>) -> Result<String> {
    Runtime::new(program, input).run()
}

pub fn run_source(source: &str, input: Vec<String>) -> Result<String> {
    let program = crate::parser::parse_program(source)?;
    run_program(&program, input)
}

pub fn print_number(n: f64) -> String {
    format_number(n)
}

pub fn _line_count(program: &Program) -> usize {
    program.lines.len()
}

pub fn _first_line(program: &Program) -> Option<&Line> {
    program.lines.first()
}

#[cfg(feature = "std")]
pub fn run_file(path: &str) -> Result<String> {
    run_file_with_input(path, Vec::new())
}

#[cfg(feature = "std")]
pub fn run_file_with_input(path: &str, input: Vec<String>) -> Result<String> {
    let (output, error) = run_file_capturing(path, input);
    match error {
        Some(error) => Err(error),
        None => Ok(output),
    }
}

/// Like `run_file_with_input`, but returns any output produced
/// before an error alongside it (empty output on load/parse errors).
#[cfg(feature = "std")]
pub fn run_file_capturing(path: &str, input: Vec<String>) -> (String, Option<BasicError>) {
    run_file_with_console(path, QueueConsole::new(input))
}

/// Loads a program file as `sophie FILE.bas` does: numbered or
/// unnumbered lines, with `LIBRARY` and `USE` files merged from the
/// file's folder.
#[cfg(feature = "std")]
pub(crate) fn load_program_file(path: &str) -> Result<Program> {
    let path = std::path::Path::new(path);
    let source = std::fs::read_to_string(path)
        .map_err(|error| BasicError::new(format!("Cannot load {path:?}: {error}")))?;
    let base = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    crate::parser::parse_program(&source)
        .and_then(|program| crate::library::merge_library_program(program, base))
        .and_then(|program| crate::library::merge_use_program(program, base))
}

/// Runs a program file on any console (`CHAIN` included) and returns
/// (output the console captured, error). Consoles that write straight
/// to a device, such as a terminal, return their output as they go.
#[cfg(feature = "std")]
pub fn run_file_with_console<C: ConsoleIO>(path: &str, console: C) -> (String, Option<BasicError>) {
    run_file_with_console_depth(path, console, DEFAULT_CALL_DEPTH)
}

/// As [`run_file_with_console`], with a nested-call depth cap (`No room`
/// beyond it). Raise it only when running on a large stack.
#[cfg(feature = "std")]
pub fn run_file_with_console_depth<C: ConsoleIO>(
    path: &str,
    console: C,
    call_depth_limit: usize,
) -> (String, Option<BasicError>) {
    match load_program_file(path) {
        Ok(program) => {
            let (output, result) = Runtime::with_owned_program(Rc::new(program), console)
                .with_call_depth_limit(call_depth_limit)
                .run_capturing();
            (output, result.err())
        }
        Err(error) => (String::new(), Some(error)),
    }
}

#[cfg(test)]
mod approx_float_tests {
    use super::*;

    fn close(actual: f64, expected: f64, tol: f64) {
        assert!(
            (actual - expected).abs() <= tol * expected.abs().max(1.0),
            "{actual} vs {expected} (tol {tol})"
        );
    }

    #[test]
    fn approx_trig_matches_libm() {
        for x in [-100.0, -10.0, -1.0, -0.1, 0.0, 0.3, 1.0, 3.0, 42.0, 100.0] {
            close(approx_sin(x), x.sin(), 1e-12);
            close(approx_cos(x), x.cos(), 1e-12);
        }
        for x in [-1.0, -0.2, 0.0, 0.5, 1.2] {
            close(approx_tan(x), x.tan(), 1e-12);
        }
        assert!(approx_sin(f64::INFINITY).is_nan());
    }

    #[test]
    fn approx_atan_matches_libm() {
        for x in [-1000.0, -10.0, -1.0, -0.1, 0.0, 0.2, 1.0, 5.0, 1000.0] {
            close(approx_atan(x), x.atan(), 1e-12);
        }
        close(
            approx_atan(f64::INFINITY),
            core::f64::consts::FRAC_PI_2,
            1e-15,
        );
    }

    #[test]
    fn approx_exp_matches_libm() {
        for x in [-20.0, -5.0, -1.0, 0.0, 0.5, 1.0, 10.0, 20.0] {
            close(approx_exp(x), x.exp(), 1e-12);
        }
        assert_eq!(approx_exp(1000.0), f64::INFINITY);
        assert_eq!(approx_exp(-1000.0), 0.0);
    }

    #[test]
    fn approx_ln_log10_matches_libm() {
        for x in [1e-8, 0.01, 0.5, 1.0, 2.0, 42.0, 1e8] {
            close(approx_ln(x), x.ln(), 1e-12);
            close(approx_log10(x), x.log10(), 1e-12);
        }
        assert_eq!(approx_ln(0.0), f64::NEG_INFINITY);
        assert!(approx_ln(-1.0).is_nan());
    }
}
