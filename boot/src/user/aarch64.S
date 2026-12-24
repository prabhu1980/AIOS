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
