// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
//! The display path (desktop window, future framebuffer) without a
//! window: a test console that is a display, records frames and text,
//! and feeds scripted keys.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sophie_basic::platform::ConsoleIO;
use sophie_basic::run_source;
use sophie_basic::runtime::Session;

#[derive(Default)]
struct Shared {
    text: String,
    frame: (usize, usize, Vec<u32>),
    keys: VecDeque<char>,
    mouse: (i64, i64, i64),
}

#[derive(Clone, Default)]
struct TestDisplay(Rc<RefCell<Shared>>);

impl ConsoleIO for TestDisplay {
    fn write(&mut self, bytes: &[u8]) {
        self.0
            .borrow_mut()
            .text
            .push_str(&String::from_utf8_lossy(bytes));
    }
    fn read_line(&mut self) -> Option<String> {
        None
    }
    fn read_char(&mut self) -> Option<char> {
        self.0.borrow_mut().keys.pop_front()
    }
    fn poll_char(&mut self) -> Option<char> {
        self.0.borrow_mut().keys.pop_front()
    }
    fn wait_char(&mut self, _centiseconds: u32) -> Option<char> {
        self.0.borrow_mut().keys.pop_front()
    }
    fn is_display(&self) -> bool {
        true
    }
    fn present(&mut self, width: usize, height: usize, pixels: &[u32]) {
        self.0.borrow_mut().frame = (width, height, pixels.to_vec());
    }
    fn mouse(&mut self) -> (i64, i64, i64) {
        self.0.borrow().mouse
    }
}

fn run(program: &str, keys: &str) -> TestDisplay {
    let display = TestDisplay::default();
    display.0.borrow_mut().keys.extend(keys.chars());
    let mut session = Session::new(display.clone());
    for line in program.lines() {
        session.enter_line(line);
    }
    session.enter_line("RUN");
    session.refresh();
    display
}

fn text(display: &TestDisplay) -> String {
    display.0.borrow().text.clone()
}

fn pixel(display: &TestDisplay, x: usize, y: usize) -> u32 {
    let shared = display.0.borrow();
    let (w, _, pixels) = &shared.frame;
    pixels[y * w + x]
}

#[test]
fn cursor_moves_with_tab_and_pos_sees_it() {
    let d = run("10 MODE 1\n20 PRINT TAB(5,3);\"HI\";POS;\",\";VPOS", "");
    // POS is read after "HI" has printed at column 5: 7. (Numbers after
    // `;` are not padded.)
    assert!(text(&d).contains("HI7,3"), "{:?}", text(&d));
}

#[test]
fn line_editor_echoes_and_deletes() {
    let d = run("10 INPUT A$\n20 PRINT \"[\";A$;\"]\"", "ab\u{8}c\r");
    assert!(text(&d).contains("[ac]"), "{:?}", text(&d));
}

#[test]
fn escape_is_a_catchable_error() {
    let d = run(
        "10 ON ERROR PRINT \"caught \";REPORT$:END\n20 INPUT A$",
        "\u{1b}",
    );
    assert!(text(&d).contains("caught Escape"), "{:?}", text(&d));
}

#[test]
fn get_inkey_and_cursor_keys() {
    let d = run(
        "10 PRINT GET;\",\";GET$;\",\";INKEY(10);\",\";INKEY(10)",
        "a\u{8b}",
    );
    // 'a' = 97, Up = CHR$(139), then nothing left: -1.
    assert!(text(&d).contains("97,\u{8b},-1"), "{:?}", text(&d));
}

#[test]
fn mouse_reports_machine_pixels() {
    let display = TestDisplay::default();
    // MODE 1 frame pixel (200, 111) is machine pixel (100, 511-111=400 -> /2 = 200).
    display.0.borrow_mut().mouse = (200, 111, 1);
    let mut session = Session::new(display.clone());
    session.enter_line("10 MODE 1");
    session.enter_line("20 PRINT MOUSEX;\",\";MOUSEY;\",\";MOUSE;\",\";BUTTON");
    session.enter_line("RUN");
    assert!(
        text(&display).contains("100,200,1,1"),
        "{:?}",
        text(&display)
    );
}

#[test]
fn frame_has_graphics_and_text() {
    let d = run(
        "10 MODE 1\n20 GCOL 0,2:RECTANGLE 0,0,10,10,1\n30 COLOUR 1:PRINT \"A\"",
        "",
    );
    let (w, h) = {
        let shared = d.0.borrow();
        (shared.frame.0, shared.frame.1)
    };
    assert_eq!((w, h), (640, 512));
    // Machine (0,0) is the bottom-left frame corner; in MODE 1 colour 2
    // is yellow, as on the BBC Micro.
    assert_eq!(pixel(&d, 0, 511), 0xFFFF00);
    assert_eq!(pixel(&d, 19, 492), 0xFFFF00);
    assert_eq!(pixel(&d, 20, 491), 0x000000);
    // 'A' in colour 1 (red, as on the BBC Micro) at the top-left: glyph
    // row 1 is 0x1E, so machine pixel 1 of row 1 is set; each is 2x2
    // frame pixels in MODE 1.
    assert_eq!(pixel(&d, 2, 2), 0xFF0000);
    assert_eq!(pixel(&d, 0, 2), 0x000000);
}

#[test]
fn palette_and_mode_change_frame() {
    let d = run(
        "10 MODE 22\n20 VDU 22,2:VDU 19,1,4\n30 GCOL 0,1:MOVE 0,0:DRAW 0,0",
        "",
    );
    let shared = d.0.borrow();
    assert_eq!((shared.frame.0, shared.frame.1), (640, 512));
    // MODE 2 pixels are 4x2 frame pixels; logical 1 now shows physical
    // colour 4 (blue).
    assert_eq!(shared.frame.2[511 * 640], 0x0000FF);
}

#[test]
fn screen_statements_on_text_consoles() {
    let output = run_source(
        "10 CLS:COLOUR 1:COLOR 2:TINT 1,2,3,4:SOUND 1,-15,53,20:ENVELOPE 1,2\n\
         20 FRAMEBEGIN:FRAMEEND:VDU 31,4,2:PRINT POS;VPOS\n\
         30 COLOUR=3:PRINT COLOUR",
        Vec::new(),
    )
    .unwrap();
    assert_eq!(output, "         42\n         3\n");
}

#[test]
fn origin_adds_to_coordinates_like_the_user_manual() {
    // ORIGIN moves (0,0): drawing and POINT both use the shifted
    // coordinates, as in the user manual's examples and on the BBC Micro.
    let output = run_source(
        "10 MODE 1:ORIGIN 160,128\n\
         20 MOVE -10,0:DRAW 10,0\n\
         30 PLOT 69,0,0:PLOT 1,0,5\n\
         40 PRINT POINT(0,0);POINT(0,5);POINT(-10,0);POINT(-11,0)\n\
         50 ORIGIN 0,0:PRINT POINT(160,128);POINT(150,128);POINT(160,133)",
        Vec::new(),
    )
    .unwrap();
    // Pen 3 is drawn at absolute (150..170, 128) and up to (160, 133).
    assert_eq!(output, "         3330\n         333\n");
}

#[test]
fn bbc_micro_colours() {
    // MODE 1: default pen (logical 3) is white; 1 red, 2 yellow.
    // MODE 2: 0-7 are the BBC colours and the default pen is white.
    // VDU 19 with physical 16 sets an exact colour.
    let d = run(
        "10 MODE 1:MOVE 0,0:DRAW 0,0\n\
         20 GCOL 0,1:MOVE 1,0:DRAW 1,0:GCOL 0,2:MOVE 2,0:DRAW 2,0",
        "",
    );
    assert_eq!(pixel(&d, 0, 511), 0xFFFFFF);
    assert_eq!(pixel(&d, 2, 511), 0xFF0000);
    assert_eq!(pixel(&d, 4, 511), 0xFFFF00);
    let d = run(
        "10 MODE 2:FOR C=0 TO 7:GCOL 0,C:MOVE C,0:DRAW C,0:NEXT\n\
         20 GCOL 0,15:MOVE 8,0:DRAW 8,0\n\
         30 VDU 19,9,16,18,52,86:GCOL 0,9:MOVE 9,0:DRAW 9,0",
        "",
    );
    let expected = [
        0x000000, 0xFF0000, 0x00FF00, 0xFFFF00, 0x0000FF, 0xFF00FF, 0x00FFFF, 0xFFFFFF,
    ];
    for (c, rgb) in expected.iter().enumerate() {
        assert_eq!(pixel(&d, c * 4, 511), *rgb, "colour {c}");
    }
    assert_eq!(pixel(&d, 32, 511), 0xFFFFFF);
    assert_eq!(pixel(&d, 36, 511), 0x123456);
}
