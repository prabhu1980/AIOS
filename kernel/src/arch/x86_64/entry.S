// Windows x64 ABI. This trampoline runs on one processor with IRQs
// masked; only the IRETQ into CPL3 enables IRQs. Every exit restores
// the saved kernel RSP and address space before returning to Rust.
.bss
.balign 8
aios_task_saved_rsp:
    .quad 0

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
    fxrstor64 [rip + aios_task_clean_fp]
    mov rax, [rcx]
    mov cr3, rax
    mov ax, 0x23
    mov ds, ax
    mov es, ax
    push 0x23
    push qword ptr [rcx + 16]
    push 0x202
    push 0x1b
    push qword ptr [rcx + 8]
    mov rax, [rcx + 24]
    xor ebx, ebx
    xor ecx, ecx
    xor edx, edx
    xor edi, edi
    xor esi, esi
    xor ebp, ebp
    xor r8d, r8d
    xor r9d, r9d
    xor r10d, r10d
    xor r11d, r11d
    xor r12d, r12d
    xor r13d, r13d
    xor r14d, r14d
    xor r15d, r15d
    iretq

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

.global aios_task_preempt
aios_task_preempt:
    xor edx, edx
    mov eax, 2

aios_task_finish:
    cld
    mov rsp, [rip + aios_task_saved_rsp]
    mov qword ptr [rip + aios_task_saved_rsp], 0
    fxrstor64 [rsp]
    add rsp, 520
    pop rcx
    pop r10
    mov cr3, r10
    mov [rcx + 32], rax
    mov [rcx + 40], rdx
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

// Position-independent snippets copied into the private RX page.
// Each task uses its private stack and returns via the DPL3 syscall gate.
.balign 16
.global aios_user_start
.global aios_user_plus_two
.global aios_user_exception
.global aios_user_spin
.global aios_user_probe
aios_user_start:
    push rax
    pop rax
    add rax, 1
    int 0x80
    ud2
aios_user_plus_two:
    push rax
    pop rax
    add rax, 2
    int 0x80
    ud2
aios_user_exception:
    ud2
aios_user_spin:
    pause
    jmp aios_user_spin
aios_user_probe:
    mov rax, [rax]
    int 0x80
    ud2
    .zero 4096 - (. - aios_user_start)
.text
