// Position-independent CPL3 images. The boot package provides the bytes.
// One 16-byte entry in ordinary builds, four in diagnostic builds.
.section .rdata,"dr"
.balign 16
.macro user_image delta
    push rax
    pop rax
    add rax, \delta
    int 0x80
    ud2
    .balign 16, 0xcc
.if {diagnostics}
    // Retain the 3.7h fault PC at user offset 20 for transcript replay.
    .rept 4
    nop
    .endr
    ud2
    .balign 16, 0xcc
.Lspin\@:
    pause
    jmp .Lspin\@
    .balign 16, 0xcc
    mov rax, [rax]
    int 0x80
    ud2
    .balign 16, 0xcc
.endif
.endm
.global aios_user_images
aios_user_images:
    user_image 1
    user_image 2
.text
