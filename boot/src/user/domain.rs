//! Compiled separately from boot. The reviewed, safe policy is copied
//! beside this adapter under OUT_DIR. No firmware services or Rust entrypoint.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod policy;

// A single contiguous, nonescaping, aligned 512-byte state window lives in
// the current private stack at bytes 16..528. The caller supplies no pointer.
#[no_mangle]
#[link_section = ".policy"]
pub extern "C" fn policy_body(op: u64, state: &mut [u64; 64]) -> u64 {
    policy::invoke(op, state)
}

// The call target is a section-local label at byte 64. The generator
// verifies the branch before placing policy_body exactly at that offset.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    r#"
    .section .entry,"xr"
    .balign 16
    .global user_entry
user_entry:
    mov rcx, rax
    lea rdx, [rsp - 4080]
    sub rsp, 32
    call .Lpolicy
    add rsp, 32
    int 0x80
    ud2
    .org user_entry + 32, 0xcc
    ud2
    .org user_entry + 48, 0xcc
.Lloop:
    pause
    jmp .Lloop
    .org user_entry + 64, 0xcc
.Lpolicy:
    .text
"#
);

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    r#"
    .section .entry,"xr"
    .balign 16
    .global user_entry
user_entry:
    sub x1, sp, #4080
    bl .Lpolicy
    svc #2
    brk #1
    .org user_entry + 32, 0
    brk #1
    .org user_entry + 48, 0
    b .
    .org user_entry + 64, 0
.Lpolicy:
    .text
"#
);
