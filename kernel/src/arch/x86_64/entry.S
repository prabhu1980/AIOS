// Windows x64 ABI, one CPU. Interrupt gates mask IRQs. Each user entry
// ends in IRETQ with saved IF set. See Call's offset checks in tasks.rs.
.bss
.balign 8
aios_task_saved_rsp:
    .quad 0

// Low to high: RAX, RBX, RCX, RDX, RSI, RDI, RBP, R8..R15, followed
// immediately by the CPU frame RIP, CS, RFLAGS, user RSP, SS.
.macro push_regs
    push r15
    push r14
    push r13
    push r12
    push r11
    push r10
    push r9
    push r8
    push rbp
    push rdi
    push rsi
    push rdx
    push rcx
    push rbx
    push rax
.endm

.text
.global aios_task_enter
aios_task_enter:
    push rbp
    push rbx
    push rdi
    push rsi
    push r12
    push r13
    push r14
    push r15
    mov rax, cr3
    push rax
    push rcx
    sub rsp, 520
    fxsave64 [rsp]
    mov [rip + aios_task_saved_rsp], rsp
    fxrstor64 [rcx + 192]
    mov rax, [rcx]
    mov cr3, rax
    mov ax, 0x23
    mov ds, ax
    mov es, ax
    lea rsp, [rcx + 32]
.Lrestore:
    pop rax
    pop rbx
    pop rcx
    pop rdx
    pop rsi
    pop rdi
    pop rbp
    pop r8
    pop r9
    pop r10
    pop r11
    pop r12
    pop r13
    pop r14
    pop r15
    iretq

// Foreground-only serial wake. Disable IRQ3/4 before issuing the
// master EOI. The FIFO stays untouched for its authorised reader.
// Interrupt gate preserves flags, no calls, no FP or stack switch.
.global aios_x86_64_uart_stub
aios_x86_64_uart_stub:
    push rax
    mov al, 0xfe
    out 0x21, al
    mov al, 0x20
    out 0x20, al
    pop rax
    iretq

.global aios_x86_64_timer_stub
aios_x86_64_timer_stub:
    push_regs
    mov rbp, rsp
    and rsp, -16
    sub rsp, 544
    fxsave64 [rsp + 32]
    fxrstor64 [rip + aios_task_clean_fp]
    cld
    call aios_x86_64_timer_handler
    fxrstor64 [rsp + 32]
    mov rsp, rbp
    test eax, eax
    jz .Lrestore
    // Fifteen saved registers and the interrupted RIP precede CS.
    cmp word ptr [rsp + 128], 0x1b
    jne .Lrestore
    xor edx, edx
    mov eax, 2
    jmp .Lsuspend

.global aios_x86_64_spurious_stub
aios_x86_64_spurious_stub:
    iretq

.global aios_task_block
aios_task_block:
    cmp word ptr [rsp + 8], 0x1b
    jne aios_kernel_exception
    push_regs
    mov rdx, rax
    mov eax, 3

.Lsuspend:
    // Save all twenty words, including the unmodified user flags and PC.
    // The live kernel frame points at the sole active supervisor context.
    cld
    mov r8, [rip + aios_task_saved_rsp]
    mov r8, [r8 + 520]
    fxsave64 [r8 + 192]
    mov rsi, rsp
    lea rdi, [r8 + 32]
    mov ecx, 20
    rep movsq
    jmp aios_task_finish

.global aios_task_return
aios_task_return:
    cmp word ptr [rsp + 8], 0x1b
    jne aios_kernel_exception
    mov rdx, rax
    mov eax, 1
    jmp aios_task_finish

.global aios_task_undefined
aios_task_undefined:
    cmp word ptr [rsp + 8], 0x1b
    jne aios_kernel_exception
    mov rdx, [rsp]
    mov eax, 6
    jmp aios_task_finish

.global aios_task_gp
aios_task_gp:
    cmp word ptr [rsp + 16], 0x1b
    jne aios_kernel_exception
    mov rdx, [rsp + 8]
    mov eax, 13
    jmp aios_task_finish

.global aios_task_page_fault
aios_task_page_fault:
    cmp word ptr [rsp + 16], 0x1b
    jne aios_kernel_exception
    mov rdx, cr2
    mov eax, 14
    jmp aios_task_finish

aios_kernel_exception:
    cld
    and rsp, -16
    sub rsp, 32
    call aios_x86_64_exception_handler
    ud2

aios_task_finish:
    cld
    mov rsp, [rip + aios_task_saved_rsp]
    mov qword ptr [rip + aios_task_saved_rsp], 0
    fxrstor64 [rsp]
    add rsp, 520
    pop rcx
    pop r10
    mov cr3, r10
    mov [rcx + 8], rax
    mov [rcx + 16], rdx
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    pop r15
    pop r14
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbx
    pop rbp
    ret

.section .rdata,"dr"
.balign 16
aios_task_clean_fp:
    .short 0x037f
    .zero 22
    .long 0x1f80
    .zero 484

.text
