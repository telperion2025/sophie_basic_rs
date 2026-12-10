#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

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

    #[panic_handler]
    fn panic(_info: &core::panic::PanicInfo) -> ! {
        loop {
            core::hint::spin_loop();
        }
    }

    struct BumpAllocator {
        offset: AtomicUsize,
    }

    static mut ARENA: [u8; 64 * 1024] = [0; 64 * 1024];

    unsafe impl GlobalAlloc for BumpAllocator {
        unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
            let size = layout.size().max(1);
            let align = layout.align();
            let mut current = self.offset.load(Ordering::Relaxed);
            loop {
                let aligned = (current + align - 1) & !(align - 1);
                let next = aligned + size;
                if next > core::mem::size_of::<[u8; 64 * 1024]>() {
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
        // Enable FP/SIMD at the current EL (matches examples/baremetal.rs).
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

    fn uart_hex(mut value: u32) {
        let mut buf = [0u8; 10];
        let mut pos = buf.len();
        if value == 0 {
            buf[pos - 1] = b'0';
            pos -= 1;
        }
        while value > 0 {
            pos -= 1;
            buf[pos] = b"0123456789abcdef"[(value & 0xF) as usize];
            value >>= 4;
        }
        uart_write(&buf[pos..]);
    }

    // ---- virtio-mmio GPU ----

    const MMIO_BASE: u32 = 0x0A00_0000;
    const MMIO_STRIDE: u32 = 0x200;

    fn reg(base: u32, offset: u32) -> *mut u32 {
        (base.wrapping_add(offset)) as *mut u32
    }

    fn read_reg(base: u32, offset: u32) -> u32 {
        unsafe { core::ptr::read_volatile(reg(base, offset)) }
    }

    fn write_reg(base: u32, offset: u32, value: u32) {
        unsafe { core::ptr::write_volatile(reg(base, offset), value) }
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

    // NOTE: no align(64) here - the descriptor stride must stay 16 bytes;
    // alignment belongs on the table wrapper below.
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

    #[repr(C)]
    struct Rect {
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
        rect: Rect,
        scanout: u32,
        resource_id: u32,
    }

    #[repr(C)]
    struct Transfer {
        hdr: CtrlHdr,
        rect: Rect,
        offset: u64,
        resource_id: u32,
        padding: u32,
    }

    #[repr(C)]
    struct Flush {
        hdr: CtrlHdr,
        rect: Rect,
        resource_id: u32,
        padding: u32,
    }

    #[repr(C)]
    struct Resp {
        ty: u32,
        flags: u32,
    }

    struct Gpu {
        base: u32,
        queue_size: u16,
        avail_idx: u16,
    }

    impl Gpu {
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
    }

    const FB_W: usize = 640;
    const FB_H: usize = 400;
    static mut FRAMEBUFFER: [u8; FB_W * FB_H * 4] = [0; FB_W * FB_H * 4];

    fn glyph(ch: u8) -> [u8; 8] {
        match ch {
            b'4' => [0x08, 0x0C, 0x0A, 0x12, 0x7E, 0x08, 0x08, 0x08],
            b'2' => [0x7C, 0x42, 0x02, 0x0C, 0x10, 0x20, 0x40, 0x7E],
            b'O' => [0x3C, 0x42, 0x42, 0x42, 0x42, 0x42, 0x3C, 0x00],
            b'K' => [0x84, 0x88, 0x90, 0xA0, 0x90, 0x88, 0x84, 0x00],
            _ => [0; 8],
        }
    }

    fn draw_text(text: &[u8]) {
        let fb = core::ptr::addr_of_mut!(FRAMEBUFFER);
        let scale = 3usize;
        for (index, &ch) in text.iter().enumerate() {
            let glyph = glyph(ch);
            let origin_x = 16 + index * 8 * scale;
            let origin_y = 16;
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..8usize {
                    if bits & (0x80 >> col) == 0 {
                        continue;
                    }
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let x = origin_x + col * scale + dx;
                            let y = origin_y + row * scale + dy;
                            let offset = (y * FB_W + x) * 4;
                            unsafe {
                                (*fb)[offset] = 0xFF;
                                (*fb)[offset + 1] = 0xFF;
                                (*fb)[offset + 2] = 0xFF;
                                (*fb)[offset + 3] = 0xFF;
                            }
                        }
                    }
                }
            }
        }
    }

    #[no_mangle]
    extern "C" fn rust_start() -> ! {
        let Some(base) = find_gpu() else {
            uart_write(b"FB-NOGPU\n");
            loop {
                core::hint::spin_loop();
            }
        };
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
            uart_write(b"FB-NOFEAT\n");
            loop {
                core::hint::spin_loop();
            }
        }
        // Queue 0 setup with a 16-entry ring.
        write_reg(base, 0x30, 0); // QUEUE_SEL
        let queue_max = read_reg(base, 0x34);
        let queue_size = core::cmp::min(queue_max, 16) as u16;
        write_reg(base, 0x38, queue_size as u32); // QUEUE_NUM
        let qbase = queue_base() as u64;
        let desc_addr = qbase;
        let avail_addr = qbase + AVAIL_OFF as u64;
        let used_addr = qbase + USED_OFF as u64;
        if read_reg(base, 0x04) == 1 {
            // Legacy (version 1) transport: the device derives the ring
            // addresses from the descriptor table page frame.
            write_reg(base, 0x28, 4096); // GUEST_PAGE_SIZE
            write_reg(base, 0x3C, 4096); // QUEUE_ALIGN
            write_reg(base, 0x40, (desc_addr >> 12) as u32); // QUEUE_PFN
        } else {
            // Modern (version 2) transport: explicit ring addresses.
            write_reg(base, 0x80, desc_addr as u32);
            write_reg(base, 0x84, (desc_addr >> 32) as u32);
            write_reg(base, 0x90, avail_addr as u32);
            write_reg(base, 0x94, (avail_addr >> 32) as u32);
            write_reg(base, 0xA0, used_addr as u32);
            write_reg(base, 0xA4, (used_addr >> 32) as u32);
            write_reg(base, 0x44, 1); // QUEUE_READY
        }
        write_reg(base, 0x70, 1 | 2 | 8 | 4); // DRIVER_OK

        let mut gpu = Gpu {
            base,
            queue_size,
            avail_idx: 0,
        };
        let mut resp = Resp { ty: 0, flags: 0 };
        let mut err: u32 = 0;

        let create = Create2d {
            hdr: CtrlHdr {
                ty: 0x0101,
                flags: 0,
                fence_id: 0,
                ctx_id: 0,
                padding: 0,
            },
            resource_id: 1,
            format: 1, // B8G8R8A8_UNORM
            width: FB_W as u32,
            height: FB_H as u32,
        };
        let r = gpu.submit(
            &create as *const Create2d as *const u8,
            core::mem::size_of::<Create2d>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        );
        if r != 0x1100 && err == 0 {
            err = r;
        }

        let fb_ptr = core::ptr::addr_of_mut!(FRAMEBUFFER) as u64;
        let attach = Attach {
            hdr: CtrlHdr {
                ty: 0x0106, // RESOURCE_ATTACH_BACKING
                flags: 0,
                fence_id: 0,
                ctx_id: 0,
                padding: 0,
            },
            resource_id: 1,
            nr_entries: 1,
            entries: [MemEntry {
                addr: fb_ptr,
                len: (FB_W * FB_H * 4) as u32,
                padding: 0,
            }],
        };
        let r = gpu.submit(
            &attach as *const Attach as *const u8,
            core::mem::size_of::<Attach>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        );
        if r != 0x1100 && err == 0 {
            err = r;
        }

        let scanout = SetScanout {
            hdr: CtrlHdr {
                ty: 0x0103, // SET_SCANOUT
                flags: 0,
                fence_id: 0,
                ctx_id: 0,
                padding: 0,
            },
            rect: Rect {
                x: 0,
                y: 0,
                w: FB_W as u32,
                h: FB_H as u32,
            },
            scanout: 0,
            resource_id: 1,
        };
        let r = gpu.submit(
            &scanout as *const SetScanout as *const u8,
            core::mem::size_of::<SetScanout>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        );
        if r != 0x1100 && err == 0 {
            err = r;
        }

        draw_text(b"42 OK");
        let transfer = Transfer {
            hdr: CtrlHdr {
                ty: 0x0105, // TRANSFER_TO_HOST_2D
                flags: 0,
                fence_id: 0,
                ctx_id: 0,
                padding: 0,
            },
            rect: Rect {
                x: 0,
                y: 0,
                w: FB_W as u32,
                h: FB_H as u32,
            },
            offset: 0,
            resource_id: 1,
            padding: 0,
        };
        let r = gpu.submit(
            &transfer as *const Transfer as *const u8,
            core::mem::size_of::<Transfer>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        );
        if r != 0x1100 && err == 0 {
            err = r;
        }

        let flush = Flush {
            hdr: CtrlHdr {
                ty: 0x0104, // RESOURCE_FLUSH
                flags: 0,
                fence_id: 0,
                ctx_id: 0,
                padding: 0,
            },
            rect: Rect {
                x: 0,
                y: 0,
                w: FB_W as u32,
                h: FB_H as u32,
            },
            resource_id: 1,
            padding: 0,
        };
        let r = gpu.submit(
            &flush as *const Flush as *const u8,
            core::mem::size_of::<Flush>() as u32,
            &mut resp as *mut Resp as *mut u8,
            core::mem::size_of::<Resp>() as u32,
        );
        if r != 0x1100 && err == 0 {
            err = r;
        }

        if err == 0 {
            uart_write(b"FB-OK\n");
        } else {
            uart_write(b"FB-ERR ");
            uart_hex(err);
            uart_write(b"\n");
        }
        loop {
            core::hint::spin_loop();
        }
    }
}
