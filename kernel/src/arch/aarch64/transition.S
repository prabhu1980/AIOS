// Single privileged identity page shared by both private TTBR0 roots.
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

// x0 frame, x1 private root, x2 entry, x3 stack, x4 input, x5 peer stack
// address (Probe only), x6 timer budget. The caller provides exclusive ownership.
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
    stp x1, x6, [sp, #224]

    // EL0 has no TLS or SIMD state. Trap FP/SIMD at EL0, allow it at EL1.
    bic x7, x7, #0x200000
    orr x7, x7, #0x100000
    msr cpacr_el1, x7
    msr tpidr_el0, xzr
    msr tpidrro_el0, xzr
    msr sp_el0, x3
    msr elr_el1, x2
    mov x7, #0x340             // EL0t, IRQ enabled, D/A/F masked
    msr spsr_el1, x7
    adr x7, aios_aa64_task_vectors
    msr vbar_el1, x7
    isb
    switch_root x1

    mov x0, x4
    mov x1, x5
    mov x2, xzr
    mov x3, xzr
    mov x4, xzr
    mov x5, xzr
    mov x6, xzr
    mov x7, xzr
    mov x8, xzr
    mov x9, xzr
    mov x10, xzr
    mov x11, xzr
    mov x12, xzr
    mov x13, xzr
    mov x14, xzr
    mov x15, xzr
    mov x16, xzr
    mov x17, xzr
    mov x18, xzr
    mov x19, xzr
    mov x20, xzr
    mov x21, xzr
    mov x22, xzr
    mov x23, xzr
    mov x24, xzr
    mov x25, xzr
    mov x26, xzr
    mov x27, xzr
    mov x28, xzr
    mov x29, xzr
    mov x30, xzr
    eret

.Lsync:
    mrs x1, esr_el1
    mrs x2, far_el1
    mrs x3, elr_el1
    mrs x4, sp_el0
    stp x0, x1, [sp]
    stp x2, x3, [sp, #16]
    mov x5, #1
    stp x5, x4, [sp, #32]
    ldr x8, [sp, #216]
    switch_root x8
    b .Lleave

.Lirq:
    // An IRQ may hit any user instruction. Save all general registers and
    // the architectural exception return state before acknowledging it.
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

    adr x7, aios_aa64_task_vectors
    msr vbar_el1, x7
    isb
    ldr x8, [sp, #224]
    switch_root x8
    ldr x1, [sp, #504]
    ldr x2, [sp, #512]
    msr elr_el1, x1
    msr spsr_el1, x2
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

// Position-independent 64-byte EL0 images. Each entry occupies 16 bytes.
// Blank user page tail is undefined instruction, never kernel text.
.macro user_image delta
    str x0, [sp, #-16]!
    ldr x0, [sp], #16
    add x0, x0, #\delta
.Lreturn\@:
    svc #0
    brk #1
    .balign 16
    b .
    .balign 16
    ldr x0, [x1]
    // If the access erroneously succeeded, report a *return* without data.
    mov x0, xzr
    b .Lreturn\@
    .balign 16
.endm
.balign 16
.global aios_aa64_worker_images
aios_aa64_worker_images:
    user_image 1
    user_image 2
