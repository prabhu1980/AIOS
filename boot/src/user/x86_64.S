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

.if {diagnostics}
// Independent process image. The first four 16-byte selectors are ABI
// entries. Validation stays in CPL3. Any mismatch ends in #UD.
.section .rdata,"dr"
.balign 16
.global aios_resume_image
aios_resume_image:
    jmp .Lworkload
    .balign 16, 0xcc
    add rax, 1
    int 0x80
    ud2
    .balign 16, 0xcc
    ud2
    .balign 16, 0xcc
.Lendless:
    pause
    jmp .Lendless
    .balign 16, 0xcc

.Lworkload:
    // 64 bytes of private state and 512 aligned bytes for FXSAVE64.
    sub rsp, 576
    mov [rsp + 16], rsp
    mov qword ptr [rsp + 24], 0
.Lseed:
    mov [rsp + 8], rax
    mov rdx, rax
    not rdx
    mov [rsp], rdx
    mov dword ptr [rsp + 32], 0x3f80
    ldmxcsr [rsp + 32]
    fild qword ptr [rsp + 8]
    .irp idx,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
        lea rdx, [rax + 32 + \idx]
        movq xmm\idx, rdx
        punpcklqdq xmm\idx, xmm\idx
    .endr
    lea rbx, [rax + 1]
    lea rcx, [rax + 2]
    lea rdx, [rax + 3]
    lea rsi, [rax + 4]
    lea rdi, [rax + 5]
    lea rbp, [rax + 6]
    lea r8,  [rax + 7]
    lea r9,  [rax + 8]
    lea r10, [rax + 9]
    lea r11, [rax + 10]
    lea r12, [rax + 11]
    lea r13, [rax + 12]
    lea r14, [rax + 13]
    lea r15, [rax + 14]
    std
    cmp qword ptr [rsp + 24], 0
    jne .Lblock
.Lwait:
    // The bottom eight bytes belong to the IRQ-resume notification.
    pause
    cmp qword ptr [rsp - 3520], 0
    je .Lwait
    jmp .Lcheck
.Lblock:
    stc
    int 0x81
.Lcheck:
    pushfq
    cld
    bt qword ptr [rsp], 9
    jnc .Lbad
    bt qword ptr [rsp], 10
    jnc .Lbad
    cmp qword ptr [rsp + 32], 0
    je .Lfirst
    bt qword ptr [rsp], 0
    jnc .Lbad
.Lfirst:
    add rsp, 8
    cmp rsp, [rsp + 16]
    jne .Lbad
    cmp rax, [rsp + 8]
    jne .Lbad
    not rax
    cmp rax, [rsp]
    jne .Lbad
    not rax
    .macro verify_int reg, delta
        sub \reg, rax
        cmp \reg, \delta
        jne .Lbad
    .endm
    verify_int rbx, 1
    verify_int rcx, 2
    verify_int rdx, 3
    verify_int rsi, 4
    verify_int rdi, 5
    verify_int rbp, 6
    verify_int r8,  7
    verify_int r9,  8
    verify_int r10, 9
    verify_int r11, 10
    verify_int r12, 11
    verify_int r13, 12
    verify_int r14, 13
    verify_int r15, 14
    fxsave64 [rsp + 64]
    fistp qword ptr [rsp + 40]
    cmp [rsp + 40], rax
    jne .Lbad
    cmp dword ptr [rsp + 64 + 24], 0x3f80
    jne .Lbad
    // Check both halves of every XMM register in the saved user image.
    lea rdx, [rax + 32]
    lea rcx, [rsp + 64 + 160]
    lea rsi, [rcx + 256]
.Lvectors:
    cmp [rcx], rdx
    jne .Lbad
    cmp [rcx + 8], rdx
    jne .Lbad
    add rdx, 1
    add rcx, 16
    cmp rcx, rsi
    jne .Lvectors
    add rax, 1
    cmp qword ptr [rsp + 24], 0
    jne .Lexit
    mov qword ptr [rsp + 24], 1
    jmp .Lseed
.Lexit:
    add rsp, 576
    int 0x80
.Lbad:
    ud2
    .org aios_resume_image + 4096, 0xcc
.text
.endif
