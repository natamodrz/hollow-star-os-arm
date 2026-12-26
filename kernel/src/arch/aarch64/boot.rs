//! Start of the first core and of the others, at physical addresses and without page tables.
//!
//! The first tables map the low 2 GiB in blocks of 2 MiB: at their own addresses (`TTBR0`), and
//! where the kernel sees physical memory and its own image (`TTBR1`). Those at their own addresses
//! stay for the other cores, which begin like this one.

use core::arch::global_asm;

global_asm!(
    r#"
.section .boot.start, "ax"
.global _start
_start:
    mov     x20, x0                     /* device tree or 0 */
    mrs     x0, mpidr_el1
    and     x0, x0, #0xFF
    cbnz    x0, .Lpark

    /* Some firmware loads the image further up than where it runs. The caches are off. The first page
       has this code. It moves the rest from its new place, because it would overwrite the old one. */
    adr     x0, _start
    ldr     x1, =_start
    cmp     x0, x1
    b.ls    2f
    add     x2, x1, #0x1000
.Lmove:
    ldp     x3, x4, [x0], #16
    stp     x3, x4, [x1], #16
    cmp     x1, x2
    b.lo    .Lmove
    dsb     sy
    ic      iallu
    dsb     nsh
    isb
    ldr     x2, =bss_start_phys
    cmp     x1, x2
    b.hs    2f
    ldr     x3, =.Lmove
    br      x3
2:
    bl      to_el1

    ldr     x0, =bss_start_phys
    ldr     x1, =bss_end_phys
1:  cmp     x0, x1
    b.hs    2f
    stp     xzr, xzr, [x0], #16
    b       1b
2:
    ldr     x0, =boot_tables_phys       /* level 0, for both halves */
    add     x1, x0, #0x1000             /* level 1: physical memory */
    add     x2, x0, #0x2000             /* level 1: image of the kernel */
    add     x3, x0, #0x3000             /* level 2: first GiB */
    orr     x4, x1, #3
    str     x4, [x0]
    str     x4, [x0, #(256 * 8)]        /* HIGHER_HALF_OFFSET */
    orr     x4, x2, #3
    str     x4, [x0, #(511 * 8)]        /* KERNEL_BASE */
    orr     x4, x3, #3
    str     x4, [x1]
    str     x4, [x2, #(510 * 8)]
    ldr     x6, =0x0060000000000405     /* block: registers, never executed */
    mov     x4, #0x40000000
    orr     x4, x4, x6
    str     x4, [x1, #8]
    mov     x5, #0x701                  /* block: memory that all cores share */
    ldr     x7, =boot_devices_start
    mov     x4, #0
3:  cmp     x4, x7
    csel    x8, x5, x6, lo
    orr     x8, x8, x4
    str     x8, [x3], #8
    add     x4, x4, #0x200000
    tbz     x4, #30, 3b                 /* until 1 GiB */

    mov     x1, x0
    bl      use_tables
    ldr     x0, =__stack_top
    mov     sp, x0
    msr     tpidr_el1, xzr              /* number of this CPU */
    mov     x29, xzr
    mov     x30, xzr
    mov     x0, xzr
    mov     x1, x20
    ldr     x2, =kernel_main
    br      x2

.Lpark:
    wfe
    b       .Lpark

/* Goes down to EL1 with interrupts off, and returns there. */
to_el1:
    mrs     x0, CurrentEL
    cmp     x0, #(3 << 2)
    b.ne    1f
    mov     x0, #0x5B1                  /* 64-bit EL2 without security, `hvc` allowed */
    msr     scr_el3, x0
    mov     x0, #0x3C9                  /* EL2 with its own stack pointer */
    msr     spsr_el3, x0
    adr     x0, 1f
    msr     elr_el3, x0
    eret
1:  mrs     x0, CurrentEL
    cmp     x0, #(2 << 2)
    b.ne    2f
    mov     x0, #(1 << 31)              /* 64-bit EL1 */
    msr     hcr_el2, x0
    mov     x0, #3                      /* EL1 may use the physical timer */
    msr     cnthctl_el2, x0
    msr     cntvoff_el2, xzr
    mov     x0, #0x33FF                 /* nothing goes to EL2 */
    msr     cptr_el2, x0
    msr     hstr_el2, xzr
    mrs     x0, midr_el1                /* what EL1 reads there */
    msr     vpidr_el2, x0
    mrs     x0, mpidr_el1
    msr     vmpidr_el2, x0
    ldr     x0, =0x30D00800             /* everything off */
    msr     sctlr_el1, x0
    mov     x0, #0x3C5                  /* EL1 with its own stack pointer */
    msr     spsr_el2, x0
    msr     elr_el2, x30
    eret
2:  ret

/* Turns page tables and caches on: x0 for the lower half, x1 for the upper one. */
use_tables:
    ldr     x2, =0x4400FF               /* 0 memory, 1 registers, 2 memory without cache */
    msr     mair_el1, x2
    mrs     x2, id_aa64mmfr0_el1
    and     x2, x2, #7                  /* size of physical addresses */
    cmp     x2, #5
    mov     x3, #5                      /* 48 bits, the most for tables like these */
    csel    x2, x2, x3, lo
    ldr     x3, =0xB5103510             /* 48 bits and pages of 4 KiB in both halves, cached */
    orr     x3, x3, x2, lsl #32
    msr     tcr_el1, x3
    msr     ttbr0_el1, x0
    msr     ttbr1_el1, x1
    mov     x2, #(3 << 20)              /* programs may use floating point */
    msr     cpacr_el1, x2
    dsb     sy
    isb
    tlbi    vmalle1
    ic      iallu
    dsb     nsh
    isb
    ldr     x2, =0x34D5D81D             /* tables, caches, and for programs: checks of the stack */
    msr     sctlr_el1, x2               /* pointer, `wfe`, and cache maintenance for new code */
    isb
    ret

/* Where the firmware lets the other cores start. */
.global ap_entry
ap_entry:
    bl      to_el1
    ldr     x0, =boot_tables_phys
    ldr     x1, =ap_kernel_root_phys
    ldr     x1, [x1]
    bl      use_tables
    ldr     x0, =.Lap_high
    br      x0

/* Goes over to other tables for the upper half: x0. The old ones are gone before the new ones come,
   because the TLB may not have both. So it runs at its physical address, without using the stack. */
.global replace_kernel_tables
replace_kernel_tables:
    ldr     x1, =(boot_tables_phys + 0x4000)
    msr     ttbr1_el1, x1               /* empty */
    isb
    tlbi    vmalle1
    dsb     nsh
    isb
    msr     ttbr1_el1, x0
    isb
    ret
.ltorg

.section .text
.Lap_high:
    ldr     x0, =AP_SPACE
    ldr     x0, [x0]
    msr     ttbr0_el1, x0
    isb
    tlbi    vmalle1
    dsb     nsh
    isb
    ldr     x0, =AP_STACK
    ldr     x0, [x0]
    mov     sp, x0
    ldr     x0, =AP_CPU
    ldr     x0, [x0]
    msr     tpidr_el1, x0
    mov     x29, xzr
    mov     x30, xzr
    b       {ap_main}
.ltorg

.section .bss.boot, "aw", %nobits
.balign 4096
.global boot_tables
boot_tables:
    .space  5 * 4096
"#,
    ap_main = sym crate::smp::ap_main,
);
