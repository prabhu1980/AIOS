// Position-independent EL0 images. The normal return ABI is SVC at +12.
// Reserve exactly 16 bytes per declared entry.
.section .rdata,"dr"
.balign 16
.macro user_image delta
    str x0, [sp, #-16]!
    ldr x0, [sp], #16
    add x0, x0, #\delta
.Lreturn\@:
    svc #0
.if {diagnostics}
    brk #1
    .balign 16, 0
    b .
    .balign 16, 0
    ldr x0, [x0]
    mov x0, xzr
    b .Lreturn\@
    .balign 16, 0
.endif
.endm
.global aios_user_images
aios_user_images:
    user_image 1
    user_image 2
.text

.if {diagnostics}
// Private, page-sized test image. The first five 16-byte blocks are
// individually dispatchable. The kernel only interprets explicit SVCs.
.section .rdata,"dr"
.balign 16
.global aios_resume_image
aios_resume_image:
    b .Lresume_setup
    .balign 16, 0
    add x0, x0, #1
    svc #2
    .balign 16, 0
    brk #1
    .balign 16, 0
    b .
    .balign 16, 0
    fmov d0, x0                  // Must trap at EL0. Success would exit.
    svc #2
    .balign 16, 0

.macro seed_ints
    .irp n,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,30
        add x\n, x0, #\n
    .endr
.endm
.macro check_ints
    .irp n,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,30
        sub x\n, x\n, x0
        cmp x\n, #\n
        b.ne .Lstate_lost
    .endr
.endm

.Lresume_setup:
    sub sp, sp, #32
    mvn x1, x0
    stp x0, x1, [sp]
    msr tpidr_el0, x0
    seed_ints
    sub x28, sp, #4064           // User stack base is the ABI notification.
    str x28, [sp, #16]
    cmp x0, x0                   // N=0 Z=1 C=1 V=0
    str xzr, [x28]               // Require preemption after seeding.
.Lresume_wait:
    ldr x29, [x28]
    cbz x29, .Lresume_wait
    b.mi .Lstate_lost
    b.ne .Lstate_lost
    b.cc .Lstate_lost
    b.vs .Lstate_lost
    cmp x29, #1
    b.ne .Lstate_lost
    ldr x29, [sp, #16]
    cmp x29, x28
    b.ne .Lstate_lost
    ldr x29, [sp]
    cmp x29, x0
    b.ne .Lstate_lost
    mrs x29, tpidr_el0
    cmp x29, x0
    b.ne .Lstate_lost
    check_ints

    add x0, x0, #1
    seed_ints
    add x28, x0, #28
    add x29, x0, #29
    mov x17, #0x90000000         // N=1 Z=0 C=0 V=1 across blocking.
    msr nzcv, x17
    add x17, x0, #17
    svc #1
    b.pl .Lstate_lost
    b.eq .Lstate_lost
    b.cs .Lstate_lost
    b.vc .Lstate_lost
    sub x28, x28, x0
    cmp x28, #28
    b.ne .Lstate_lost
    sub x29, x29, x0
    cmp x29, #29
    b.ne .Lstate_lost
    check_ints
    ldp x1, x2, [sp]
    mvn x3, x1
    cmp x2, x3
    b.ne .Lstate_lost
    mrs x2, tpidr_el0
    cmp x2, x1
    b.ne .Lstate_lost
    add x1, x1, #1
    cmp x0, x1
    b.ne .Lstate_lost
    add sp, sp, #32
    add x0, x0, #1
    svc #2
.Lstate_lost:
    brk #0x38
    .space 4096 - (. - aios_resume_image), 0
.text
.endif
