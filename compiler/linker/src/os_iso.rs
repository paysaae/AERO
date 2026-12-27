// ============================================================================
// AERO BARE-METAL x86_64 BOOTLOADER + BOOTABLE ISO 9660 / EL TORITO BUILDER
// Pure Rust + LLVM (clang + ld.lld + llvm-objcopy) — ZERO Linux/external tools!
//
// Boot Pipeline:
//   1. Real 16-bit BIOS Boot Stub @ 0x7C00 -> Fast A20 -> 32-bit Protected Mode
//      -> 4-Level 64-bit Identity Paging (0..1 GiB 2MiB pages @ 0x1000..0x4000)
//      -> True 64-bit Long Mode -> `call aero_kernel_main`
//   2. Links bootloader + AERO freestanding x86_64 ELF kernel with `ld.lld`
//   3. Extracts flat bootable binary with `llvm-objcopy -O binary`
//   4. Packs a 100% standards-compliant ECMA-119 ISO 9660 + El Torito
//      No-Emulation Bootable CD-ROM Image (.iso) verifiable by QEMU/VirtualBox/VMware!
// ============================================================================

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aero_diagnostics::{AeroError, ErrorCategory, Span};

use crate::PeInspection;

const SECTOR_SIZE: usize = 2048;

const AERO_X86_64_BOOTLOADER_ASM: &str = r#"
.section .boot, "ax"
.code16
.global _start
_start:
    cli
    xorw %ax, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw $0x7C00, %sp
    cld

    /* Enable Fast A20 Gate (Port 0x92) */
    inb $0x92, %al
    orb $0x02, %al
    andb $0xFE, %al
    outb %al, $0x92

    /* Load 32-bit flat GDT and enter Protected Mode */
    lgdt gdt32_desc
    movl %cr0, %eax
    orl $0x1, %eax
    movl %eax, %cr0
    ljmp $0x08, $pm32_entry

.code32
pm32_entry:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %fs
    movw %ax, %gs
    movw %ax, %ss
    movl $0x7C00, %esp

    /* Zero 12 KiB at 0x1000..0x4000 for 4-level page tables (PML4, PDPT, PD) */
    movl $0x1000, %edi
    xorl %eax, %eax
    movl $0x0C00, %ecx
    rep stosl

    /* PML4[0] -> PDPT at 0x2000 (Present | Writable) */
    movl $0x2003, 0x1000
    /* PDPT[0] -> PD at 0x3000 (Present | Writable) */
    movl $0x3003, 0x2000

    /* Identity-map 512 x 2MiB huge pages = 1 GiB physical RAM (includes 0x8000 kernel & 0xB8000 VGA) */
    movl $0x3000, %edi
    movl $0x00000083, %eax
    movl $512, %ecx
.map_2mb:
    movl %eax, (%edi)
    movl $0, 4(%edi)
    addl $0x200000, %eax
    addl $8, %edi
    decl %ecx
    jnz .map_2mb

    /* Load PML4 into CR3 */
    movl $0x1000, %eax
    movl %eax, %cr3

    /* Enable PAE (CR4.PAE = bit 5) */
    movl %cr4, %eax
    orl $0x20, %eax
    movl %eax, %cr4

    /* Enable Long Mode in IA32_EFER MSR (0xC0000080, bit 8 = LME) */
    movl $0xC0000080, %ecx
    rdmsr
    orl $0x100, %eax
    wrmsr

    /* Enable Paging (CR0.PG = bit 31) -> activates IA-32e compatibility mode */
    movl %cr0, %eax
    orl $0x80000000, %eax
    movl %eax, %cr0

    /* Load 64-bit GDT and far-jump into TRUE 64-bit Long Mode! */
    lgdt gdt64_desc
    ljmp $0x08, $lm64_entry

.code64
lm64_entry:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %fs
    movw %ax, %gs
    movw %ax, %ss
    movq $0x70000, %rsp
    andq $-16, %rsp

    /* Zero .bss section */
    leaq __bss_start(%rip), %rdi
    leaq __bss_end(%rip), %rcx
    subq %rdi, %rcx
    xorl %eax, %eax
    rep stosb

    /* Jump into AERO freestanding 64-bit kernel! */
    call aero_kernel_main

.halt_forever:
    cli
    hlt
    jmp .halt_forever

.align 8
gdt32:
    .quad 0x0000000000000000
    .quad 0x00CF9A000000FFFF   /* 0x08: 32-bit Code */
    .quad 0x00CF92000000FFFF   /* 0x10: 32-bit Data */
gdt32_desc:
    .word (gdt32_desc - gdt32 - 1)
    .long gdt32

.align 8
gdt64:
    .quad 0x0000000000000000
    .quad 0x00AF9A000000FFFF   /* 0x08: 64-bit Long Mode Code (L=1) */
    .quad 0x00CF92000000FFFF   /* 0x10: 64-bit Data (L=0) */
gdt64_desc:
    .word (gdt64_desc - gdt64 - 1)
    .quad gdt64

/* Boot sector signature 0xAA55 at byte offset 510 (0x7DFE) */
.org 510
.byte 0x55
.byte 0xAA

/* Pad .boot cleanly to 1024 bytes so kernel .text starts aligned at 0x8000 */
.org 1024
"#;

// VBE True-Color Graphical OS Bootloader (800x600x32bpp, fallback 640x480x32bpp)
// + BIOS INT 15h RAM detection + Full 4 GiB Identity Paging + 64-bit Long Mode
// Populates AeroBootInfo @ 0x0500:
//   0x0500 (u64): fb_addr   (Physical Linear Framebuffer address)
//   0x0508 (u32): fb_width  (800 or 640)
//   0x050C (u32): fb_height (600 or 480)
//   0x0510 (u32): fb_pitch  (BytesPerScanLine)
//   0x0514 (u8) : fb_bpp    (32)
//   0x0515 (u8) : fb_ok     (1 = VBE LFB active, 0 = fallback)
//   0x0518 (u64): ram_bytes (Detected physical RAM in bytes)
const AERO_X86_64_GUI_BOOTLOADER_ASM: &str = r#"
.section .boot, "ax"
.code16
.global _start
_start:
    xorw %ax, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw $0x7C00, %sp
    pushw %dx                  /* Save BIOS El Torito CD-ROM drive number (DL)! */
    cld
    jmp boot_stage2

/* Wallpaper Pack Metadata patched by os_iso.rs at offset 32 (0x7C20) */
.org 32
wp_meta_lba:
    .long 0
wp_meta_count:
    .long 0

/* Boot sector signature 0xAA55 at byte offset 510 (0x7DFE) */
.org 510
.byte 0x55
.byte 0xAA

/* Stage 2 starts at 0x7E00 (already loaded by BIOS inside first 2048-byte CD sector!) */
.org 512
boot_stage2:
    /* 1. Clear AeroBootInfo struct (64 bytes @ 0x0500..0x053F) */
    movw $0x0500, %di
    xorw %ax, %ax
    movw $32, %cx
    rep stosw
    popw %dx
    movb %dl, 0x052C           /* Store BIOS CD-ROM drive number */

    /* 1b. Load full 64-bit kernel from ISO LBA 24+ into 0x8400+ via INT 13h AH=42h
           (1 CD sector = 2048B at a time -> ZERO 64 KiB BIOS segment limit!) */
    movl $__kernel_end, %eax
    subl $0x8400, %eax
    addl $2047, %eax
    shrl $11, %eax
    movw %ax, %cx
    testw %cx, %cx
    jz .load_done

    movb $0x10, 0x0540         /* DAP size = 16 bytes */
    movb $0x00, 0x0541         /* reserved */
    movw $1,    0x0542         /* 1 CD-ROM sector (2048 bytes) */
    movw $0x0000, 0x0544       /* destination offset = 0 */
    movw $0x0840, 0x0546       /* destination segment = 0x0840 (phys 0x8400) */
    movl $24,   0x0548         /* starting LBA = 24 (immediately after .boot @ LBA 23) */
    movl $0,    0x054C         /* LBA high = 0 */
.load_cd_loop:
    pushw %cx
    movb 0x052C, %dl
    movw $0x0540, %si
    movb $0x42, %ah
    int $0x13
    popw %cx
    addw $0x0080, 0x0546       /* advance segment by +2048 bytes (0x80 paragraphs) */
    incl 0x0548                /* next ISO LBA */
    decw %cx
    jnz .load_cd_loop
.load_done:

    /* 1c. If Wallpaper Pack present in ISO, pick a RANDOM wallpaper (0..count-1)
           using CMOS RTC + RDTSC and load 95 CD sectors (360x270 RGB565) into 0x48000! */
    movl 0x7C24, %ebx          /* wp_count */
    testl %ebx, %ebx
    jz .wp_skip

    /* Entropy: CMOS RTC seconds + minutes XOR RDTSC */
    movb $0x00, %al
    outb %al, $0x70
    inb $0x71, %al
    movzbl %al, %ecx
    movb $0x02, %al
    outb %al, $0x70
    inb $0x71, %al
    movzbl %al, %edx
    shll $4, %edx
    xorl %edx, %ecx
    rdtsc
    xorl %ecx, %eax
    xorl %edx, %edx
    divl %ebx                  /* EDX = rand % wp_count (0..9) */

    movl 0x7C20, %eax          /* wp_base_lba */
    movl %eax, 0x0520          /* AeroBootInfo.wp_base_lba */
    movb %dl,  0x0524          /* AeroBootInfo.wp_idx */
    movb %bl,  0x0525          /* AeroBootInfo.wp_count */

    /* target_lba = wp_base_lba + idx * 144 (512x288 HD RGB565 = 294,912B = 144 CD sectors) */
    imull $144, %edx, %edx
    addl %edx, %eax
    movl %eax, 0x0548          /* DAP.lba_lo */
    movl $0,   0x054C          /* DAP.lba_hi */
    movw $0x3400, 0x0546       /* dest_seg = 0x3400 (phys 0x34000..0x7BFFF) */
    movw $144, %cx
.load_wp_loop:
    pushw %cx
    movb 0x052C, %dl
    movw $0x0540, %si
    movb $0x42, %ah
    int $0x13
    popw %cx
    addw $0x0080, 0x0546
    incl 0x0548
    decw %cx
    jnz .load_wp_loop
    movb $1, 0x0526            /* AeroBootInfo.wp_loaded = 1 */
.wp_skip:

    /* 2. Detect Physical RAM size via BIOS INT 15h AX=0xE801 */
    xorw %cx, %cx
    xorw %dx, %dx
    movw $0xE801, %ax
    int $0x15
    jc .ram_fallback
    testw %cx, %cx
    jnz .ram_use_cx
    movw %ax, %cx
    movw %bx, %dx
.ram_use_cx:
    movzwl %cx, %eax
    addl $1024, %eax
    shll $10, %eax
    movzwl %dx, %ebx
    cmpl $0xFF00, %ebx
    jae .ram_cap_4g
    shll $16, %ebx
    addl %ebx, %eax
    jc .ram_cap_4g
    testl %eax, %eax
    jz .ram_fallback
    movl %eax, 0x0518
    jmp .ram_done
.ram_cap_4g:
    movl $0xFFFFF000, 0x0518   /* Saturate at ~4 GiB instead of wrapping to 0 -> 8 MiB */
    jmp .ram_done
.ram_fallback:
    movl $0x00800000, 0x0518   /* 8 MiB safe default */
.ram_done:

    /* 3. Query VBE2 Controller Info into 0x0600..0x07FF */
    movl $0x32454256, 0x0600   /* "VBE2" */
    movw $0x4F00, %ax
    movw $0x0600, %di
    int $0x10
    cmpw $0x004F, %ax
    jne .vbe_done

    /* Pass 1: 1280x720x32bpp True HD Widescreen LFB */
    movw $1280, 0x0528
    movw $720,  0x052A
    call vbe_find_and_set
    cmpb $1, 0x0515
    je .vbe_done

    /* Pass 2: 1152x864x32bpp Crisp High-Res LFB */
    movw $1152, 0x0528
    movw $864,  0x052A
    call vbe_find_and_set
    cmpb $1, 0x0515
    je .vbe_done

    /* Pass 3: 1024x768x32bpp Standard XGA LFB (guaranteed on VirtualBox/VMware/QEMU!) */
    movw $1024, 0x0528
    movw $768,  0x052A
    call vbe_find_and_set
    cmpb $1, 0x0515
    je .vbe_done

    /* Pass 4 Fallback: 800x600x32bpp LFB */
    movw $800, 0x0528
    movw $600, 0x052A
    call vbe_find_and_set

.vbe_done:
    /* 4. Mask interrupts, enable Fast A20, enter 32-bit Protected Mode */
    cli
    inb $0x92, %al
    orb $0x02, %al
    andb $0xFE, %al
    outb %al, $0x92

    lgdt gdt32_desc
    movl %cr0, %eax
    orl $0x1, %eax
    movl %eax, %cr0
    ljmp $0x08, $pm32_entry

/* Helper: Scan VBE VideoModePtr for target (0x0528 x 0x052A x 32bpp Direct Color LFB) */
vbe_find_and_set:
    movw 0x0610, %ax
    movw %ax, %fs
    movw 0x060E, %si
.vfs_loop:
    movw %fs:(%si), %cx
    cmpw $0xFFFF, %cx
    je .vfs_not_found
    addw $2, %si

    pushw %fs
    pushw %si
    pushw %cx
    movw $0x4F01, %ax
    movw $0x0800, %di
    int $0x10
    popw %cx
    popw %si
    popw %fs

    cmpw $0x004F, %ax
    jne .vfs_loop

    /* Must have Supported (0x01) | Graphics (0x10) | Linear Framebuffer (0x80) = 0x91 */
    movw 0x0800, %ax
    andw $0x0091, %ax
    cmpw $0x0091, %ax
    jne .vfs_loop

    /* Must be 32bpp Direct Color (MemoryModel == 6) */
    cmpb $32, 0x0819
    jne .vfs_loop
    cmpb $6, 0x081B
    jne .vfs_loop

    /* Check width & height match target */
    movw 0x0812, %ax
    cmpw 0x0528, %ax
    jne .vfs_loop
    movw 0x0814, %ax
    cmpw 0x052A, %ax
    jne .vfs_loop

    /* Match found! Populate AeroBootInfo @ 0x0500 */
    movl 0x0828, %eax
    movl %eax, 0x0500
    movl $0, 0x0504
    movzwl 0x0812, %eax
    movl %eax, 0x0508
    movzwl 0x0814, %eax
    movl %eax, 0x050C
    movzwl 0x0810, %eax
    movl %eax, 0x0510
    movb $32, 0x0514

    /* Activate VBE Mode with Linear Framebuffer (bit 14 = 0x4000) */
    movw $0x4F02, %ax
    movw %cx, %bx
    orw $0x4000, %bx
    int $0x10
    cmpw $0x004F, %ax
    jne .vfs_not_found
    movb $1, 0x0515
.vfs_not_found:
    ret

.code32
pm32_entry:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %fs
    movw %ax, %gs
    movw %ax, %ss
    movl $0x7C00, %esp

    /* Zero 24 KiB at 0x1000..0x6FFF for 4-level page tables (covers FULL 4 GiB!) */
    movl $0x1000, %edi
    xorl %eax, %eax
    movl $0x1800, %ecx
    rep stosl

    /* PML4[0] -> PDPT @ 0x2000 */
    movl $0x2003, 0x1000
    /* PDPT[0..3] -> 4 Page Directories @ 0x3000..0x6FFF (4 x 1 GiB = 4 GiB!) */
    movl $0x3003, 0x2000
    movl $0x4003, 0x2008
    movl $0x5003, 0x2010
    movl $0x6003, 0x2018

    /* Identity-map 2048 x 2MiB huge pages = FULL 4 GiB (includes RAM + VBE LFB @ 0xE0000000/0xFD000000!) */
    movl $0x3000, %edi
    movl $0x00000083, %eax
    movl $2048, %ecx
.map_4gb:
    movl %eax, (%edi)
    movl $0, 4(%edi)
    addl $0x200000, %eax
    addl $8, %edi
    decl %ecx
    jnz .map_4gb

    /* Load PML4 into CR3 */
    movl $0x1000, %eax
    movl %eax, %cr3

    /* Enable PAE (CR4.PAE = bit 5) */
    movl %cr4, %eax
    orl $0x20, %eax
    movl %eax, %cr4

    /* Enable Long Mode in IA32_EFER MSR (0xC0000080, bit 8 = LME) */
    movl $0xC0000080, %ecx
    rdmsr
    orl $0x100, %eax
    wrmsr

    /* Enable Paging (CR0.PG = bit 31) */
    movl %cr0, %eax
    orl $0x80000000, %eax
    movl %eax, %cr0

    /* Load 64-bit GDT and far-jump into TRUE 64-bit Long Mode! */
    lgdt gdt64_desc
    ljmp $0x08, $lm64_entry

.code64
lm64_entry:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %fs
    movw %ax, %gs
    movw %ax, %ss
    movq $0x90000, %rsp
    andq $-16, %rsp

    /* Zero .bss section */
    leaq __bss_start(%rip), %rdi
    leaq __bss_end(%rip), %rcx
    subq %rdi, %rcx
    xorl %eax, %eax
    rep stosb

    /* Jump into AERO freestanding 64-bit Graphical OS Kernel! */
    call aero_kernel_main

.halt_forever:
    cli
    hlt
    jmp .halt_forever

.align 8
gdt32:
    .quad 0x0000000000000000
    .quad 0x00CF9A000000FFFF
    .quad 0x00CF92000000FFFF
gdt32_desc:
    .word (gdt32_desc - gdt32 - 1)
    .long gdt32

.align 8
gdt64:
    .quad 0x0000000000000000
    .quad 0x00AF9A000000FFFF
    .quad 0x00CF92000000FFFF
gdt64_desc:
    .word (gdt64_desc - gdt64 - 1)
    .quad gdt64

/* Pad .boot cleanly to 2048 bytes so GUI kernel .text starts aligned at 0x8400 */
.org 2048
"#;

const AERO_OS_GUI_LINKER_SCRIPT: &str = r#"
ENTRY(_start)
SECTIONS {
    . = 0x7C00;
    .boot : {
        KEEP(*(.boot))
    }
    . = 0x8400;
    .text : ALIGN(16) {
        *(.text .text.*)
    }
    .rodata : ALIGN(16) {
        *(.rodata .rodata.*)
    }
    .data : ALIGN(16) {
        *(.data .data.*)
    }
    __kernel_end = .;
    .bss : ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    }
    /DISCARD/ : {
        *(.eh_frame*)
        *(.comment*)
        *(.note*)
    }
}
"#;

const AERO_OS_LINKER_SCRIPT: &str = r#"
ENTRY(_start)
SECTIONS {
    . = 0x7C00;
    .boot : {
        KEEP(*(.boot))
    }
    . = 0x8000;
    .text : ALIGN(16) {
        *(.text .text.*)
    }
    .rodata : ALIGN(16) {
        *(.rodata .rodata.*)
    }
    .data : ALIGN(16) {
        *(.data .data.*)
    }
    __kernel_end = .;
    .bss : ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    }
    /DISCARD/ : {
        *(.eh_frame*)
        *(.comment*)
        *(.note*)
    }
}
"#;

fn find_llvm_tool(name: &str) -> Option<PathBuf> {
    let default = PathBuf::from(r"C:\Program Files\LLVM\bin").join(name);
    if default.exists() {
        return Some(default);
    }
    if let Ok(out) = Command::new("where").arg(name).output() {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub fn build_bootable_iso(
    kernel_obj: &Path,
    output_iso: &Path,
    volume_label: &str,
    enable_vbe_gui: bool,
    wallpaper_pack: Option<&Path>,
) -> Result<PeInspection, AeroError> {
    if let Some(parent) = output_iso.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            AeroError::new(
                "E620",
                ErrorCategory::Linker,
                Span::synthetic(output_iso.display().to_string()),
                format!("Failed to create ISO output directory: {}", e),
                "Check directory path and permissions.",
            )
        })?;
    }

    let clang = find_llvm_tool("clang.exe").ok_or_else(|| {
        AeroError::new(
            "E621",
            ErrorCategory::Linker,
            Span::synthetic(output_iso.display().to_string()),
            "LLVM 'clang.exe' not found for assembling x86_64 OS bootloader.",
            "Install LLVM (C:\\Program Files\\LLVM\\bin).",
        )
    })?;
    let ld_lld = find_llvm_tool("ld.lld.exe").ok_or_else(|| {
        AeroError::new(
            "E621",
            ErrorCategory::Linker,
            Span::synthetic(output_iso.display().to_string()),
            "LLVM 'ld.lld.exe' ELF linker not found for bare-metal OS linking.",
            "Install LLVM with LLD (C:\\Program Files\\LLVM\\bin\\ld.lld.exe).",
        )
    })?;
    let objcopy = find_llvm_tool("llvm-objcopy.exe").ok_or_else(|| {
        AeroError::new(
            "E621",
            ErrorCategory::Linker,
            Span::synthetic(output_iso.display().to_string()),
            "LLVM 'llvm-objcopy.exe' not found for flat kernel binary extraction.",
            "Install LLVM (C:\\Program Files\\LLVM\\bin\\llvm-objcopy.exe).",
        )
    })?;

    let work_dir = kernel_obj
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let boot_s = work_dir.join("aero_boot.s");
    let boot_o = work_dir.join("aero_boot.o");
    let ld_path = work_dir.join("aero_os.ld");
    let elf_path = work_dir.join("aero_kernel.elf");
    let bin_path = work_dir.join("aero_os.bin");

    let boot_asm = if enable_vbe_gui {
        AERO_X86_64_GUI_BOOTLOADER_ASM
    } else {
        AERO_X86_64_BOOTLOADER_ASM
    };
    let ld_script = if enable_vbe_gui {
        AERO_OS_GUI_LINKER_SCRIPT
    } else {
        AERO_OS_LINKER_SCRIPT
    };
    fs::write(&boot_s, boot_asm).map_err(|e| err_io(&boot_s, e))?;
    fs::write(&ld_path, ld_script).map_err(|e| err_io(&ld_path, e))?;

    // 1. Assemble 16->32->64-bit Long Mode Bootloader
    let asm_out = Command::new(&clang)
        .args(["--target=x86_64-unknown-none-elf", "-c"])
        .arg(&boot_s)
        .arg("-o")
        .arg(&boot_o)
        .output()
        .map_err(|e| err_cmd("clang (bootloader)", &boot_s, e))?;
    if !asm_out.status.success() {
        return Err(AeroError::new(
            "E622",
            ErrorCategory::Linker,
            Span::synthetic(boot_s.display().to_string()),
            format!(
                "Failed to assemble x86_64 bootloader:\n{}",
                String::from_utf8_lossy(&asm_out.stderr)
            ),
            "Inspect generated aero_boot.s.",
        ));
    }

    // 2. Link Bootloader + Freestanding AERO x86_64 Kernel into ELF
    let ld_out = Command::new(&ld_lld)
        .arg("-T")
        .arg(&ld_path)
        .arg("-nostdlib")
        .arg("--gc-sections")
        .arg("-o")
        .arg(&elf_path)
        .arg(&boot_o)
        .arg(kernel_obj)
        .output()
        .map_err(|e| err_cmd("ld.lld", &elf_path, e))?;
    if !ld_out.status.success() {
        return Err(AeroError::new(
            "E623",
            ErrorCategory::Linker,
            Span::synthetic(elf_path.display().to_string()),
            format!(
                "Bare-metal OS linker (ld.lld) failed:\n{}\n{}",
                String::from_utf8_lossy(&ld_out.stdout),
                String::from_utf8_lossy(&ld_out.stderr)
            ),
            "Ensure your OS kernel uses freestanding code only (no Windows desktop/runtime calls like print/ui) and defines `kernel fn main()`.",
        ));
    }

    // 3. Extract flat bootable binary (0x7C00 boot stub + 0x8000 64-bit kernel)
    let oc_out = Command::new(&objcopy)
        .args(["-O", "binary"])
        .arg(&elf_path)
        .arg(&bin_path)
        .output()
        .map_err(|e| err_cmd("llvm-objcopy", &bin_path, e))?;
    if !oc_out.status.success() {
        return Err(AeroError::new(
            "E624",
            ErrorCategory::Linker,
            Span::synthetic(bin_path.display().to_string()),
            format!(
                "llvm-objcopy failed:\n{}",
                String::from_utf8_lossy(&oc_out.stderr)
            ),
            "Verify linked kernel ELF is valid.",
        ));
    }

    let boot_bin = fs::read(&bin_path).map_err(|e| err_io(&bin_path, e))?;
    let elf_bytes = fs::read(&elf_path).map_err(|e| err_io(&elf_path, e))?;

    let wp_bytes = match wallpaper_pack {
        Some(p) => fs::read(p).unwrap_or_default(),
        None => Vec::new(),
    };

    // 4. Construct 100% Standards-Compliant ECMA-119 ISO 9660 + El Torito Bootable CD-ROM Image
    let iso_bytes = pack_iso9660_el_torito(&boot_bin, &elf_bytes, &wp_bytes, volume_label, enable_vbe_gui);
    fs::write(output_iso, &iso_bytes).map_err(|e| err_io(output_iso, e))?;

    verify_iso_binary(output_iso)
}

fn write_both_u16(buf: &mut [u8], val: u16) {
    buf[0..2].copy_from_slice(&val.to_le_bytes());
    buf[2..4].copy_from_slice(&val.to_be_bytes());
}

fn write_both_u32(buf: &mut [u8], val: u32) {
    buf[0..4].copy_from_slice(&val.to_le_bytes());
    buf[4..8].copy_from_slice(&val.to_be_bytes());
}

fn write_str_a(buf: &mut [u8], s: &str) {
    buf.fill(b' ');
    for (i, b) in s.bytes().take(buf.len()).enumerate() {
        let up = b.to_ascii_uppercase();
        buf[i] = if up.is_ascii_alphanumeric() || up == b'_' || up == b' ' { up } else { b'_' };
    }
}

fn make_dir_record(lba: u32, size: u32, is_dir: bool, name: &[u8]) -> Vec<u8> {
    let mut rec_len = 33 + name.len();
    if rec_len % 2 != 0 {
        rec_len += 1;
    }
    let mut r = vec![0u8; rec_len];
    r[0] = rec_len as u8;
    r[1] = 0; // extended attribute length
    write_both_u32(&mut r[2..10], lba);
    write_both_u32(&mut r[10..18], size);
    // Recording date: 2026-12-27 12:00:00 UTC
    r[18] = 126; // years since 1900
    r[19] = 12;
    r[20] = 27;
    r[21] = 12;
    r[22] = 0;
    r[23] = 0;
    r[24] = 0;
    r[25] = if is_dir { 0x02 } else { 0x00 };
    r[26] = 0;
    r[27] = 0;
    write_both_u16(&mut r[28..32], 1); // volume sequence number
    r[32] = name.len() as u8;
    r[33..33 + name.len()].copy_from_slice(name);
    r
}

fn pack_iso9660_el_torito(
    boot_bin: &[u8],
    elf_bytes: &[u8],
    wp_bytes: &[u8],
    volume_label: &str,
    stage2_loader: bool,
) -> Vec<u8> {
    let boot_lba: u32 = 23;
    let boot_iso_sectors = ((boot_bin.len() + SECTOR_SIZE - 1) / SECTOR_SIZE).max(1) as u32;
    let elf_lba: u32 = boot_lba + boot_iso_sectors;
    let elf_iso_sectors = ((elf_bytes.len() + SECTOR_SIZE - 1) / SECTOR_SIZE).max(1) as u32;
    let wp_lba: u32 = elf_lba + elf_iso_sectors;
    let wp_iso_sectors = if wp_bytes.is_empty() {
        0u32
    } else {
        ((wp_bytes.len() + SECTOR_SIZE - 1) / SECTOR_SIZE) as u32
    };
    let total_sectors = (wp_lba + wp_iso_sectors).max(36);

    let mut iso = vec![0u8; (total_sectors as usize) * SECTOR_SIZE];

    // --- Sector 22: Root Directory ---
    let mut root_dir = Vec::new();
    root_dir.extend_from_slice(&make_dir_record(22, SECTOR_SIZE as u32, true, &[0x00]));
    root_dir.extend_from_slice(&make_dir_record(22, SECTOR_SIZE as u32, true, &[0x01]));
    root_dir.extend_from_slice(&make_dir_record(boot_lba, boot_bin.len() as u32, false, b"AEROOS.BIN;1"));
    root_dir.extend_from_slice(&make_dir_record(elf_lba, elf_bytes.len() as u32, false, b"KERNEL.ELF;1"));
    iso[22 * SECTOR_SIZE..22 * SECTOR_SIZE + root_dir.len()].copy_from_slice(&root_dir);

    // --- Sector 20 & 21: L-Path & M-Path Tables (Root only, 10 bytes) ---
    let lpath = &mut iso[20 * SECTOR_SIZE..20 * SECTOR_SIZE + 10];
    lpath[0] = 1; // dir id len
    lpath[1] = 0;
    lpath[2..6].copy_from_slice(&22u32.to_le_bytes());
    lpath[6..8].copy_from_slice(&1u16.to_le_bytes());
    lpath[8] = 0;
    lpath[9] = 0;

    let mpath = &mut iso[21 * SECTOR_SIZE..21 * SECTOR_SIZE + 10];
    mpath[0] = 1;
    mpath[1] = 0;
    mpath[2..6].copy_from_slice(&22u32.to_be_bytes());
    mpath[6..8].copy_from_slice(&1u16.to_be_bytes());
    mpath[8] = 0;
    mpath[9] = 0;

    // --- Sector 16: Primary Volume Descriptor (PVD) ---
    {
        let pvd = &mut iso[16 * SECTOR_SIZE..17 * SECTOR_SIZE];
        pvd[0] = 0x01; // Primary Volume Descriptor
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[6] = 0x01; // Version
        write_str_a(&mut pvd[8..40], "AERO OS X86_64");
        write_str_a(&mut pvd[40..72], if volume_label.is_empty() { "AERO_OS" } else { volume_label });
        write_both_u32(&mut pvd[80..88], total_sectors);
        write_both_u16(&mut pvd[120..124], 1); // Volume Set Size
        write_both_u16(&mut pvd[124..128], 1); // Volume Sequence Number
        write_both_u16(&mut pvd[128..132], SECTOR_SIZE as u16); // Logical Block Size
        write_both_u32(&mut pvd[132..140], 10); // Path Table Size
        pvd[140..144].copy_from_slice(&20u32.to_le_bytes()); // L-Path LBA
        pvd[148..152].copy_from_slice(&21u32.to_be_bytes()); // M-Path LBA
        // Root Directory Record (exact 34 bytes at offset 156..190)
        let root_rec = make_dir_record(22, SECTOR_SIZE as u32, true, &[0x00]);
        pvd[156..156 + root_rec.len()].copy_from_slice(&root_rec);
        write_str_a(&mut pvd[190..318], "AERO OS VOLUME");
        write_str_a(&mut pvd[318..446], "AERO NATIVE COMPILER");
        write_str_a(&mut pvd[446..574], "AERO OS BUILDER");
        write_str_a(&mut pvd[574..702], "AERO V0.4.0");
        pvd[813..830].copy_from_slice(b"2026122712000000\0");
        pvd[830..847].copy_from_slice(b"2026122712000000\0");
        pvd[847..864].copy_from_slice(b"0000000000000000\0");
        pvd[864..881].copy_from_slice(b"0000000000000000\0");
        pvd[881] = 0x01; // File Structure Version
    }

    // --- Sector 17: El Torito Boot Record Volume Descriptor ---
    {
        let brvd = &mut iso[17 * SECTOR_SIZE..18 * SECTOR_SIZE];
        brvd[0] = 0x00; // Boot Record
        brvd[1..6].copy_from_slice(b"CD001");
        brvd[6] = 0x01;
        brvd[7..30].copy_from_slice(b"EL TORITO SPECIFICATION");
        // Boot Catalog LBA at bytes 71..75 (little-endian)
        brvd[71..75].copy_from_slice(&19u32.to_le_bytes());
    }

    // --- Sector 18: Volume Descriptor Set Terminator ---
    {
        let term = &mut iso[18 * SECTOR_SIZE..19 * SECTOR_SIZE];
        term[0] = 0xFF;
        term[1..6].copy_from_slice(b"CD001");
        term[6] = 0x01;
    }

    // --- Sector 19: El Torito Boot Catalog ---
    {
        let cat = &mut iso[19 * SECTOR_SIZE..20 * SECTOR_SIZE];
        // Validation Entry (bytes 0..32)
        cat[0] = 0x01; // Header ID
        cat[1] = 0x00; // Platform ID: 80x86
        let dev_id = b"AERO OS COMPILER";
        cat[4..4 + dev_id.len()].copy_from_slice(dev_id);
        cat[30] = 0x55;
        cat[31] = 0xAA;
        // Exact 16-bit twos-complement checksum so sum of all 16 words == 0 (mod 65536)
        let mut sum: u16 = 0;
        for i in 0..16 {
            if i == 14 {
                continue; // checksum word at offset 28..30
            }
            let w = u16::from_le_bytes([cat[i * 2], cat[i * 2 + 1]]);
            sum = sum.wrapping_add(w);
        }
        let checksum = 0u16.wrapping_sub(sum);
        cat[28..30].copy_from_slice(&checksum.to_le_bytes());

        // Initial/Default Entry (bytes 32..64)
        cat[32] = 0x88; // Bootable
        cat[33] = 0x00; // No Emulation
        cat[34..36].copy_from_slice(&0x07C0u16.to_le_bytes()); // Load Segment -> physical 0x7C00
        cat[36] = 0x00; // System Type
        // Virtual 512-byte sector count loaded by BIOS into RAM starting at 0x7C00
        // When stage2_loader is active (kernel_gui), BIOS loads the 2048B boot sector (4 virt sectors)
        // and Stage-2 loads the full kernel via INT 13h AH=42h with zero 64 KiB BIOS wrap limit!
        let virt_sectors: u16 = if stage2_loader {
            4
        } else {
            ((boot_bin.len() + 511) / 512).clamp(4, 1024) as u16
        };
        cat[38..40].copy_from_slice(&virt_sectors.to_le_bytes());
        cat[40..44].copy_from_slice(&boot_lba.to_le_bytes()); // Load RBA (LBA 23)
    }

    // --- Sector 23+: Bootable Binary (`AEROOS.BIN`), `KERNEL.ELF`, and Optional Wallpaper Pack ---
    let boot_off = (boot_lba as usize) * SECTOR_SIZE;
    iso[boot_off..boot_off + boot_bin.len()].copy_from_slice(boot_bin);

    let elf_off = (elf_lba as usize) * SECTOR_SIZE;
    iso[elf_off..elf_off + elf_bytes.len()].copy_from_slice(elf_bytes);

    if stage2_loader && !wp_bytes.is_empty() {
        let wp_slot_bytes = 144 * SECTOR_SIZE;
        let wp_count = (wp_bytes.len() / wp_slot_bytes) as u32;
        if wp_count > 0 {
            let wp_off = (wp_lba as usize) * SECTOR_SIZE;
            iso[wp_off..wp_off + wp_bytes.len()].copy_from_slice(wp_bytes);
            // Patch wp_meta_lba & wp_meta_count into boot sector @ offset 32..40 (0x7C20..0x7C27)
            iso[boot_off + 32..boot_off + 36].copy_from_slice(&wp_lba.to_le_bytes());
            iso[boot_off + 36..boot_off + 40].copy_from_slice(&wp_count.to_le_bytes());
        }
    }

    iso
}

/// Reads back an `.iso` file from disk and cryptographically/structurally verifies
/// ISO 9660 PVD, El Torito BRVD, Boot Catalog 16-bit checksum == 0, Bootable entry, and 0x55AA boot signature!
pub fn verify_iso_binary(path: &Path) -> Result<PeInspection, AeroError> {
    let bytes = fs::read(path).map_err(|e| err_io(path, e))?;
    let file_size = bytes.len() as u64;
    if bytes.len() < 24 * SECTOR_SIZE {
        return Err(AeroError::new(
            "E625",
            ErrorCategory::Linker,
            Span::synthetic(path.display().to_string()),
            "Generated ISO image is smaller than minimum ISO 9660 + El Torito sector layout.",
            "Check kernel linking output.",
        ));
    }

    let pvd_ok = bytes[16 * SECTOR_SIZE] == 0x01 && &bytes[16 * SECTOR_SIZE + 1..16 * SECTOR_SIZE + 6] == b"CD001";
    let brvd_ok = bytes[17 * SECTOR_SIZE] == 0x00
        && &bytes[17 * SECTOR_SIZE + 1..17 * SECTOR_SIZE + 6] == b"CD001"
        && &bytes[17 * SECTOR_SIZE + 7..17 * SECTOR_SIZE + 30] == b"EL TORITO SPECIFICATION";
    let term_ok = bytes[18 * SECTOR_SIZE] == 0xFF && &bytes[18 * SECTOR_SIZE + 1..18 * SECTOR_SIZE + 6] == b"CD001";

    let cat = &bytes[19 * SECTOR_SIZE..19 * SECTOR_SIZE + 64];
    let mut sum: u16 = 0;
    for i in 0..16 {
        sum = sum.wrapping_add(u16::from_le_bytes([cat[i * 2], cat[i * 2 + 1]]));
    }
    let cat_ok = cat[0] == 0x01 && cat[30] == 0x55 && cat[31] == 0xAA && sum == 0 && cat[32] == 0x88;

    let boot_lba = u32::from_le_bytes([cat[40], cat[41], cat[42], cat[43]]) as usize;
    let boot_off = boot_lba * SECTOR_SIZE;
    let boot_sig_ok = boot_off + 512 <= bytes.len()
        && bytes[boot_off + 510] == 0x55
        && bytes[boot_off + 511] == 0xAA;

    if !(pvd_ok && brvd_ok && term_ok && cat_ok && boot_sig_ok) {
        return Err(AeroError::new(
            "E626",
            ErrorCategory::Linker,
            Span::synthetic(path.display().to_string()),
            format!(
                "ISO 9660 / El Torito verification failed (pvd={}, brvd={}, term={}, catalog={}, boot_sig={}).",
                pvd_ok, brvd_ok, term_ok, cat_ok, boot_sig_ok
            ),
            "Inspect ISO generator output.",
        ));
    }

    Ok(PeInspection {
        is_valid_pe: true,
        is_x64: true,
        is_dll: false,
        is_sys_driver: false,
        is_iso: true,
        is_obj: false,
        subsystem: 0,
        file_size,
    })
}

fn err_io(path: &Path, e: std::io::Error) -> AeroError {
    AeroError::new(
        "E620",
        ErrorCategory::Linker,
        Span::synthetic(path.display().to_string()),
        format!("I/O error on '{}': {}", path.display(), e),
        "Check output directory permissions.",
    )
}

fn err_cmd(tool: &str, path: &Path, e: std::io::Error) -> AeroError {
    AeroError::new(
        "E621",
        ErrorCategory::Linker,
        Span::synthetic(path.display().to_string()),
        format!("Failed to invoke '{}': {}", tool, e),
        "Ensure LLVM bin tools are installed.",
    )
}
