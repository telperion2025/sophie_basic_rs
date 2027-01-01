#![cfg_attr(target_os = "none", no_std)]
// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
#![cfg_attr(target_os = "none", no_main)]

#[cfg(target_os = "none")]
extern crate alloc;

#[cfg(target_os = "none")]
use alloc::string::{String, ToString};
#[cfg(target_os = "none")]
use alloc::vec;

use sophie_basic::parse_program;
use sophie_basic::runtime::{QueueConsole, Runtime};

const SOURCE: &str = "10 INPUT A\n20 PRINT A*2\n30 PRINT \"OK\"\n";

fn run_output() -> String {
    let Ok(program) = parse_program(SOURCE) else {
        return String::new();
    };
    let input = vec!["21".to_string()];
    let runtime = Runtime::with_console(&program, QueueConsole::new(input));
    runtime.run().unwrap_or_default()
}

#[cfg(not(target_os = "none"))]
fn main() {
    print!("{}", run_output());
}

#[cfg(target_os = "none")]
mod baremetal {
    use core::alloc::GlobalAlloc;
    #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
    use core::arch::global_asm;
    use core::sync::atomic::{AtomicUsize, Ordering};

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

        unsafe fn dealloc(&self, _ptr: *mut u8, _layout: core::alloc::Layout) {
            // Bump allocator: memory is reclaimed by resetting at exit only.
        }
    }

    #[global_allocator]
    static GLOBAL: BumpAllocator = BumpAllocator {
        offset: AtomicUsize::new(0),
    };

    #[cfg(target_arch = "aarch64")]
    global_asm!(
        ".global _start",
        "_start:",
        // Enable FP/SIMD at the current EL: core float parsing (used by the
        // lexer for number tokens) executes FP instructions, which trap
        // while CPACR.FPEN is clear.
        "mrs x0, CurrentEL",
        "cmp x0, #8",
        "b.eq 2f",
        "cmp x0, #12",
        "b.eq 3f",
        // CPACR_EL1 (S3_0_C1_C0_2); EL2/EL3 encodings are S3_4/S3_6_C1_C0_2.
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

    #[cfg(all(not(target_arch = "aarch64"), not(target_arch = "arm")))]
    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        rust_start()
    }

    #[cfg(target_arch = "arm")]
    global_asm!(
        ".pushsection .vector_table, \"a\"",
        ".global VECTOR_TABLE",
        "VECTOR_TABLE:",
        ".word _stack_top",
        ".word Reset",
        ".popsection",
        ".global Reset",
        ".type Reset, %function",
        "Reset:",
        "ldr r0, =_sidata",
        "ldr r1, =_sdata",
        "ldr r2, =_edata",
        "b 2f",
        "1:",
        "ldr r3, [r0], #4",
        "str r3, [r1], #4",
        "2:",
        "cmp r1, r2",
        "blo 1b",
        "ldr r1, =_sbss",
        "ldr r2, =_ebss",
        "movs r3, #0",
        "b 3f",
        "4:",
        "str r3, [r1], #4",
        "3:",
        "cmp r1, r2",
        "blo 4b",
        // Enable the FPU (SCB CPACR CP10/CP11): soft-float helpers for f64
        // conversion emit VFP instructions, which fault while disabled.
        "ldr r0, =0xE000ED88",
        "ldr r1, [r0]",
        "ldr r2, =0x00F00000",
        "orr r1, r1, r2",
        "str r1, [r0]",
        "dsb",
        "isb",
        "b rust_start"
    );

    #[no_mangle]
    extern "C" fn rust_start() -> ! {
        let out = super::run_output();
        uart_write(out.as_bytes());
        exit_semihosting()
    }

    #[cfg(not(target_arch = "arm"))]
    fn uart_write(bytes: &[u8]) {
        const DR: *mut u32 = 0x0900_0000 as *mut u32;
        const FR: *const u32 = 0x0900_0018 as *const u32;
        for &byte in bytes {
            while unsafe { core::ptr::read_volatile(FR) } & 0x20 != 0 {}
            unsafe { core::ptr::write_volatile(DR, byte as u32) };
        }
    }

    #[cfg(target_arch = "arm")]
    fn uart_write(bytes: &[u8]) {
        // CMSDK APB UART (mps2 UART0): DATA at +0x00, STATE at +0x04
        // with TXBF (bit 1) set while the transmit buffer is full. The
        // transmitter is disabled at reset, so set CTRL.TXE (bit 0) first.
        const DATA: *mut u32 = 0x4000_4000 as *mut u32;
        const STATE: *const u32 = 0x4000_4004 as *const u32;
        unsafe { core::ptr::write_volatile(DATA.add(2), 1) };
        for &byte in bytes {
            while unsafe { core::ptr::read_volatile(STATE) } & 0x2 != 0 {}
            unsafe { core::ptr::write_volatile(DATA, byte as u32) };
        }
    }

    fn exit_semihosting() -> ! {
        #[cfg(target_arch = "aarch64")]
        unsafe {
            static EXIT_STRUCT: [u64; 2] = [0x20026, 0];
            core::arch::asm!(
                "hlt #0xf000",
                in("x0") 0x20u64,
                in("x1") EXIT_STRUCT.as_ptr(),
                options(noreturn)
            );
        }
        #[cfg(target_arch = "arm")]
        unsafe {
            core::arch::asm!(
                "bkpt 0xab",
                in("r0") 0x18u32,
                in("r1") 0u32,
                options(noreturn)
            );
        }
        #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
        loop {
            core::hint::spin_loop();
        }
    }
}
