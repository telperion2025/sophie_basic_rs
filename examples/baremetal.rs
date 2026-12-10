#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(target_os = "none")]
extern crate alloc;

use sophie_basic::parse_program;

const SOURCE: &str = "10 PRINT \"HELLO\"\n20 PRINT 42\n";

fn run() -> (usize, u32) {
    match parse_program(SOURCE) {
        Ok(program) => (
            program.lines.len(),
            program.lines.first().map_or(0, |line| line.number),
        ),
        Err(_) => (0, 0),
    }
}

#[cfg(not(target_os = "none"))]
fn main() {
    let (lines, first) = run();
    println!("BARE-OK {lines} first={first}");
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
        let (lines, first) = super::run();
        let mut out = [0u8; 32];
        let mut len = 0usize;
        for byte in b"BARE-OK " {
            out[len] = *byte;
            len += 1;
        }
        let digits = b"0123456789";
        let mut divisor = 1usize;
        while divisor * 10 <= lines.max(1) {
            divisor *= 10;
        }
        let mut rest = lines;
        while divisor > 0 {
            out[len] = digits[rest / divisor];
            len += 1;
            rest %= divisor;
            divisor /= 10;
        }
        for byte in b" first=" {
            out[len] = *byte;
            len += 1;
        }
        let mut divisor = 1u32;
        while divisor * 10 <= first.max(1) {
            divisor *= 10;
        }
        let mut rest = first;
        while divisor > 0 {
            out[len] = digits[(rest / divisor) as usize];
            len += 1;
            rest %= divisor;
            divisor /= 10;
        }
        out[len] = b'\n';
        uart_write(&out[..len + 1]);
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
