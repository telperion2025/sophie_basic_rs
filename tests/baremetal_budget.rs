// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
//! The bare-metal examples run the interpreter in a 256 KB arena with a
//! bump allocator that never frees, so the TOTAL bytes allocated while
//! running their program must stay well under 256 KB. This test runs
//! the same program on the host and counts every allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use sophie_basic::parse_program;
use sophie_basic::runtime::{QueueConsole, Runtime};

struct Counting;

static COUNTING: AtomicBool = AtomicBool::new(false);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::SeqCst) {
            TOTAL.fetch_add(layout.size(), Ordering::SeqCst);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::SeqCst) {
            // A bump allocator reallocates by allocating anew.
            TOTAL.fetch_add(new_size, Ordering::SeqCst);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn baremetal_example_fits_its_arena() {
    // The program in examples/baremetal.rs (`SOURCE`).
    let source = "10 INPUT A\n20 PRINT A*2\n30 PRINT \"OK\"\n";
    COUNTING.store(true, Ordering::SeqCst);
    let program = parse_program(source).unwrap();
    let runtime = Runtime::with_console(&program, QueueConsole::new(vec!["21".to_string()]));
    let output = runtime.run().unwrap();
    COUNTING.store(false, Ordering::SeqCst);
    let total = TOTAL.load(Ordering::SeqCst);
    assert!(output.contains("OK"), "{output:?}");
    // Leave head-room below the examples' 256 KB arena.
    assert!(total < 192 * 1024, "allocated {total} bytes in total");
    eprintln!("bare-metal example allocates {total} bytes in total");
}
