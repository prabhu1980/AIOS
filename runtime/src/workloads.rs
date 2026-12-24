//! Workload selection stays outside L1. Normal images expose only Run.
//! The host implementation is a functional fixture. It does not execute
//! protected code and cannot supply hardware evidence.
use aios_kernel::arch::TaskExit;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[repr(usize)]
pub enum TaskOp {
    Run = 0,
    #[cfg(any(test, feature = "diagnostics"))]
    Fault = 1,
    #[cfg(any(test, feature = "diagnostics"))]
    Overrun = 2,
    #[cfg(any(test, feature = "diagnostics"))]
    Probe = 3,
}

#[derive(Default)]
pub struct Workers {
    #[cfg(target_os = "uefi")]
    bank: Option<aios_kernel::arch::DispatchBank>,
}

impl Workers {
    #[cfg(target_os = "uefi")]
    pub fn installed(bank: aios_kernel::arch::DispatchBank) -> Self {
        Self { bank: Some(bank) }
    }

    #[cfg(target_os = "uefi")]
    pub fn call(&mut self, slot: usize, op: TaskOp, input: u64) -> TaskExit {
        let Some(bank) = &mut self.bank else {
            return TaskExit::Unavailable;
        };
        #[cfg(any(test, feature = "diagnostics"))]
        let input = if op == TaskOp::Probe {
            let Some(top) = bank.user_stack_top(slot ^ 1) else {
                return TaskExit::Unavailable;
            };
            top - if cfg!(target_arch = "x86_64") { 8 } else { 16 }
        } else {
            input
        };
        bank.call(slot, op as usize, input)
    }

    #[cfg(not(target_os = "uefi"))]
    pub fn call(&mut self, slot: usize, op: TaskOp, input: u64) -> TaskExit {
        if slot >= 2 {
            return TaskExit::Unavailable;
        }
        match op {
            TaskOp::Run => TaskExit::Returned(input.wrapping_add(slot as u64 + 1)),
            #[cfg(any(test, feature = "diagnostics"))]
            TaskOp::Fault => TaskExit::Fault {
                code: 6,
                address: 1,
            },
            #[cfg(any(test, feature = "diagnostics"))]
            TaskOp::Probe => TaskExit::Fault {
                code: 14,
                address: 2,
            },
            #[cfg(any(test, feature = "diagnostics"))]
            TaskOp::Overrun => TaskExit::Preempted,
        }
    }

    pub fn reset(&mut self, slot: usize) -> bool {
        #[cfg(target_os = "uefi")]
        {
            self.bank.as_mut().is_some_and(|bank| bank.reset(slot))
        }
        #[cfg(not(target_os = "uefi"))]
        {
            slot < 2
        }
    }
}

#[cfg(all(test, not(target_os = "uefi")))]
mod tests {
    use super::*;

    #[test]
    fn unavailable_slots_cannot_dispatch_or_reset() {
        let mut workers = Workers::default();
        for slot in [2, usize::MAX] {
            assert!(!workers.reset(slot));
            for op in [TaskOp::Run, TaskOp::Probe, TaskOp::Overrun, TaskOp::Fault] {
                assert_eq!(workers.call(slot, op, 0), TaskExit::Unavailable);
            }
        }
    }
}
