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
// Operator state lives in this domain's private stack. The entire input
// boundary is one byte. Its output is one verb plus a 32-bit epoch.
.section .rdata,"dr"
.balign 16
.global aios_control_images
aios_control_images:
    sub x1, sp, #16
    cmp w0, #33
    b.eq .Lreserved_command
    cmp w0, #63
    b.eq .Lreserved_command
    ldrb w2, [x1]
    cbnz w2, .Lreserved_digit
    cmp w0, #82
    b.eq .Lreserved_verb
    cmp w0, #75
    b.eq .Lreserved_verb
    cmp w0, #43
    b.ne .Lreserved_bad
.Lreserved_verb:
    strb w0, [x1]
    mov w2, #8
    strb w2, [x1,#1]
    str wzr, [x1,#4]
    b .Lreserved_wait_digit
.Lreserved_digit:
    sub w0, w0, #48
    cmp w0, #9
    b.ls .Lreserved_accumulate
    sub w0, w0, #17
    cmp w0, #5
    b.hi .Lreserved_bad
    add w0, w0, #10
.Lreserved_accumulate:
    ldr w3, [x1,#4]
    orr w0, w0, w3, lsl #4
    str w0, [x1,#4]
    ldrb w3, [x1,#1]
    subs w3, w3, #1
    strb w3, [x1,#1]
    b.ne .Lreserved_wait_digit
    orr x0, x2, x0, lsl #8
    b .Lreserved_command
.Lreserved_bad:
    mov w0, #88
.Lreserved_command:
    str xzr, [x1]
    svc #2
.Lreserved_wait_digit:
    mov w0, wzr
    svc #2
    .space 256 - (. - aios_control_images), 0

.Lreserved_fixed_recovery:
    and w1, w0, #255
    cmp w1, #82
    b.eq .Lreserved_recover
    cmp w1, #75
    b.eq .Lreserved_settle
    cmp w0, #299
    b.eq .Lreserved_allow
    b .Lreserved_deny
.Lreserved_recover:
    tbz w0, #8, .Lreserved_allow
    b .Lreserved_deny
.Lreserved_settle:
    tbnz w0, #9, .Lreserved_allow
.Lreserved_deny:
    mov w1,wzr
.Lreserved_allow:
    mov w0, w1
    svc #2
    .space 256 - (. - .Lreserved_fixed_recovery), 0
.text
