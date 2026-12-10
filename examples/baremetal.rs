#![cfg_attr(target_os = "none", no_std)]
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
    #[cfg(target_arch = "aarch64")]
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

    #[cfg(not(target_arch = "aarch64"))]
    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        rust_start()
    }

    #[no_mangle]
    extern "C" fn rust_start() -> ! {
        let out = super::run_output();
        uart_write(out.as_bytes());
        exit_semihosting()
    }

    fn uart_write(bytes: &[u8]) {
        const DR: *mut u32 = 0x0900_0000 as *mut u32;
        const FR: *const u32 = 0x0900_0018 as *const u32;
        for &byte in bytes {
            while unsafe { core::ptr::read_volatile(FR) } & 0x20 != 0 {}
            unsafe { core::ptr::write_volatile(DR, byte as u32) };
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
        #[cfg(not(target_arch = "aarch64"))]
        loop {
            core::hint::spin_loop();
        }
    }
}
