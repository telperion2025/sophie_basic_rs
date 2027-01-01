#![cfg_attr(target_os = "none", no_std)]
// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
#![cfg_attr(target_os = "none", no_main)]

//! Runs a small SOPHIE BASIC program whose console is the virtio-GPU
//! framebuffer (see `sophie_basic::framebuffer`): output renders to
//! the scanout, `INPUT` reads lines from the PL011 UART (echoed to
//! the screen). Prints `FB-OK` on the UART when the program ends.
//!
//! Build with:
//! `RUSTFLAGS="-C link-arg=-Texamples/baremetal-aarch64.ld" cargo build
//! --example framebuffer --no-default-features --target aarch64-unknown-none`
//! and run e.g.:
//! `qemu-system-aarch64 -M virt -cpu cortex-a57 -device virtio-gpu-device
//! -kernel target/aarch64-unknown-none/debug/examples/framebuffer
//! -display none -serial stdio -monitor none -semihosting`

#[cfg(target_os = "none")]
extern crate alloc;

#[cfg(not(target_os = "none"))]
fn main() {
    println!("framebuffer example runs on baremetal aarch64 (QEMU virt)");
}

#[cfg(target_os = "none")]
mod baremetal {
    use core::alloc::GlobalAlloc;
    #[cfg(target_arch = "aarch64")]
    use core::arch::global_asm;
    use core::sync::atomic::{AtomicUsize, Ordering};

    use sophie_basic::framebuffer::{FrameBufferConsole, VirtioGpu};
    use sophie_basic::parse_program;
    use sophie_basic::runtime::Runtime;

    const SOURCE: &str = "10 INPUT A\n20 PRINT A*2\n30 PRINT \"OK\"\n";
    const FB_W: usize = 640;
    const FB_H: usize = 400;

    #[panic_handler]
    fn panic(_info: &core::panic::PanicInfo) -> ! {
        loop {
            core::hint::spin_loop();
        }
    }

    struct BumpAllocator {
        offset: AtomicUsize,
    }

    static mut ARENA: [u8; 256 * 1024] = [0; 256 * 1024];

    unsafe impl GlobalAlloc for BumpAllocator {
        unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
            let size = layout.size().max(1);
            let align = layout.align();
            let mut current = self.offset.load(Ordering::Relaxed);
            loop {
                let aligned = (current + align - 1) & !(align - 1);
                let next = aligned + size;
                if next > 256 * 1024 {
                    return core::ptr::null_mut();
                }
                match self.offset.compare_exchange_weak(
                    current,
                    next,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return core::ptr::addr_of_mut!(ARENA).cast::<u8>().add(aligned),
                    Err(actual) => current = actual,
                }
            }
        }

        unsafe fn dealloc(&self, _ptr: *mut u8, _layout: core::alloc::Layout) {}
    }

    #[global_allocator]
    static GLOBAL: BumpAllocator = BumpAllocator {
        offset: AtomicUsize::new(0),
    };

    #[cfg(target_arch = "aarch64")]
    global_asm!(
        ".global _start",
        "_start:",
        // Enable FP/SIMD at the current EL (matches examples/baremetal.rs):
        // core float parsing (used by the lexer for number tokens)
        // executes FP instructions, which trap while CPACR.FPEN is clear.
        "mrs x0, CurrentEL",
        "cmp x0, #8",
        "b.eq 2f",
        "cmp x0, #12",
        "b.eq 3f",
        ".inst 0xD5381040",
        "orr x0, x0, #(3 << 20)",
        ".inst 0xD5181040",
        "b 1f",
        "2:",
        ".inst 0xD53C1040",
        "orr x0, x0, #(3 << 20)",
        ".inst 0xD51C1040",
        "b 1f",
        "3:",
        ".inst 0xD53E1040",
        "orr x0, x0, #(3 << 20)",
        ".inst 0xD51E1040",
        "1:",
        "isb",
        "movz x0, #0x4800, lsl #16",
        "mov sp, x0",
        "b rust_start"
    );

    #[cfg(not(target_arch = "aarch64"))]
    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        rust_start()
    }

    const UART_DR: *mut u32 = 0x0900_0000 as *mut u32;
    const UART_FR: *const u32 = 0x0900_0018 as *const u32;

    fn uart_write(bytes: &[u8]) {
        for &byte in bytes {
            while unsafe { core::ptr::read_volatile(UART_FR) } & 0x20 != 0 {}
            unsafe { core::ptr::write_volatile(UART_DR, byte as u32) };
        }
    }

    static mut FRAMEBUFFER: [u8; FB_W * FB_H * 4] = [0; FB_W * FB_H * 4];

    #[no_mangle]
    extern "C" fn rust_start() -> ! {
        let buffer: &mut [u8] = unsafe {
            core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!(FRAMEBUFFER).cast::<u8>(),
                FB_W * FB_H * 4,
            )
        };
        let gpu = match unsafe { VirtioGpu::init(buffer, FB_W as u32, FB_H as u32) } {
            Some(gpu) => gpu,
            None => {
                uart_write(b"FB-NOGPU\n");
                loop {
                    core::hint::spin_loop();
                }
            }
        };
        let console = FrameBufferConsole::new(gpu);
        let program = match parse_program(SOURCE) {
            Ok(program) => program,
            Err(_) => {
                uart_write(b"FB-PARSE\n");
                loop {
                    core::hint::spin_loop();
                }
            }
        };
        let _ = Runtime::with_console_io(&program, console).run();
        uart_write(b"FB-OK\n");
        loop {
            core::hint::spin_loop();
        }
    }
}
