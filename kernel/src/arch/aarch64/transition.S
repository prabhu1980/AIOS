// Single privileged identity page shared by all private TTBR0 roots.
// SP_EL1 points at the slot's private EL1-only frame while this VBAR is live.
// No calls to Rust, nor accesses outside these two pages, under a task TTBR.
.text
.balign 4096
.global aios_aa64_task_vectors
aios_aa64_task_vectors:
.rept 8
    b .Lbad_vector
    .balign 128
.endr
    b .Lsync
    .balign 128
    b .Lirq
    .balign 128
.rept 6
    b .Lbad_vector
    .balign 128
.endr

// The inherited kernel maps the trampoline and frame at the same addresses.
// Single CPU, shared ASID: invalidate *including* global firmware mappings.
.macro switch_root reg
    dsb ishst
    msr ttbr0_el1, \reg
    isb
    tlbi vmalle1
    dsb ish
    isb
.endm

// x0 private frame, x1 private root, x2 timer budget. The dispatcher supplied
// a checked initial context or a previously suspended EL0 register file.
.global aios_aa64_enter
aios_aa64_enter:
    mrs x7, daif
    msr daifset, #15
    orr x7, x7, #1
    orr x7, x7, #4              // restore EL1h with original masks
    mov x8, sp
    mov sp, x0
    stp x8, x7, [sp, #48]
    stp x18, x19, [sp, #64]
    stp x20, x21, [sp, #80]
    stp x22, x23, [sp, #96]
    stp x24, x25, [sp, #112]
    stp x26, x27, [sp, #128]
    stp x28, x29, [sp, #144]
    str x30, [sp, #160]
    mrs x7, sp_el0
    mrs x8, vbar_el1
    stp x7, x8, [sp, #176]
    mrs x7, tpidr_el0
    mrs x8, tpidrro_el0
    stp x7, x8, [sp, #192]
    mrs x7, cpacr_el1
    mrs x8, ttbr0_el1
    stp x7, x8, [sp, #208]
    stp x1, x2, [sp, #224]


    // FPEN=01 permits EL1 FP/SIMD and traps EL0. Do not grant EL0
    // scalable vector or matrix state on CPUs where those fields exist.
    bic x7, x7, #0x200000
    orr x7, x7, #0x100000
    bic x7, x7, #0x30000
    bic x7, x7, #0x3000000
    msr cpacr_el1, x7
    msr tpidrro_el0, xzr
    b .Lrestore_user

// SP_EL1 is the frame base. Neither saving nor restoring the context
// depends on a usable user stack. Store every GPR before using any.
.macro save_user
    stp x0, x1, [sp, #256]
    stp x2, x3, [sp, #272]
    stp x4, x5, [sp, #288]
    stp x6, x7, [sp, #304]
    stp x8, x9, [sp, #320]
    stp x10, x11, [sp, #336]
    stp x12, x13, [sp, #352]
    stp x14, x15, [sp, #368]
    stp x16, x17, [sp, #384]
    stp x18, x19, [sp, #400]
    stp x20, x21, [sp, #416]
    stp x22, x23, [sp, #432]
    stp x24, x25, [sp, #448]
    stp x26, x27, [sp, #464]
    stp x28, x29, [sp, #480]
    str x30, [sp, #496]
    mrs x1, elr_el1
    mrs x2, spsr_el1
    str x1, [sp, #504]
    str x2, [sp, #512]
    mrs x1, sp_el0
    mrs x2, tpidr_el0
    str x1, [sp, #520]
    str x2, [sp, #528]
.endm

.Lsync:
    save_user
    mrs x1, esr_el1
    mrs x2, far_el1
    str x1, [sp, #8]
    str x2, [sp, #16]
    mov x5, #1
    str x5, [sp, #32]
    ldr x8, [sp, #216]
    switch_root x8
    b .Lleave

.Lirq:
    save_user
    ldr x8, [sp, #216]
    switch_root x8
    mov x19, sp
    ldr x8, [sp, #184]
    msr vbar_el1, x8
    isb
    ldr x0, [sp, #232]
    ldr x18, [sp, #64]
    ldr x8, [sp, #48]
    mov sp, x8
    bl aios_aa64_task_tick
    mov sp, x19
    cbz x0, .Lpreempt
    str x0, [sp, #232]

.Lrestore_user:
    adr x7, aios_aa64_task_vectors
    msr vbar_el1, x7
    isb
    ldr x8, [sp, #224]
    switch_root x8
    ldr x3, [sp, #520]
    ldr x4, [sp, #528]
    msr sp_el0, x3
    msr tpidr_el0, x4
    ldr x1, [sp, #504]
    ldr x2, [sp, #512]
    msr elr_el1, x1
    msr spsr_el1, x2
    clrex
    ldp x0, x1, [sp, #256]
    ldp x2, x3, [sp, #272]
    ldp x4, x5, [sp, #288]
    ldp x6, x7, [sp, #304]
    ldp x8, x9, [sp, #320]
    ldp x10, x11, [sp, #336]
    ldp x12, x13, [sp, #352]
    ldp x14, x15, [sp, #368]
    ldp x16, x17, [sp, #384]
    ldp x18, x19, [sp, #400]
    ldp x20, x21, [sp, #416]
    ldp x22, x23, [sp, #432]
    ldp x24, x25, [sp, #448]
    ldp x26, x27, [sp, #464]
    ldp x28, x29, [sp, #480]
    ldr x30, [sp, #496]
    eret

.Lpreempt:
    mov x5, #2
    str x5, [sp, #32]
.Lleave:
    clrex
    ldp x7, x8, [sp, #176]
    msr sp_el0, x7
    msr vbar_el1, x8
    ldp x7, x8, [sp, #192]
    msr tpidr_el0, x7
    msr tpidrro_el0, x8
    ldr x7, [sp, #208]
    msr cpacr_el1, x7
    ldp x18, x19, [sp, #64]
    ldp x20, x21, [sp, #80]
    ldp x22, x23, [sp, #96]
    ldp x24, x25, [sp, #112]
    ldp x26, x27, [sp, #128]
    ldp x28, x29, [sp, #144]
    ldr x30, [sp, #160]
    ldp x8, x7, [sp, #48]
    mov sp, x8
    msr elr_el1, x30
    msr spsr_el1, x7
    isb
    eret

.Lbad_vector:
    // Unexpected EL1/SError/FIQ or AArch32 vector: contain as a kernel fault.
    ldr x8, [sp, #216]
    switch_root x8
    ldr x8, [sp, #184]
    msr vbar_el1, x8
    isb
    ldr x8, [sp, #48]
    mov sp, x8
    bl aios_aa64_exception_handler
.global aios_aa64_task_vectors_end
aios_aa64_task_vectors_end:
