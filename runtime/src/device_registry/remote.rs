//! Bounds, register access and observed receipts remain in the adapter.
//! The private page sequences each poll and selects the only transmit point.
use super::{
    Console, DeviceError, DeviceKind, DeviceOp, DevicePortV1, EndpointRef, SerialRegisters, Uart,
};
use aios_contracts::{
    device::{DeviceReceipt, DeviceRequest},
    EntityId,
};
use aios_kernel::{
    arch::{Domain, Reserved, TaskExit},
    Kernel,
};
use aios_pranamaya::domain as msg;

pub(super) struct Remote {
    slot: Domain,
    endpoint: EndpointRef,
    client: EntityId,
    generation: u64,
    // Recovery floor for requests already committed by the grant owner.
    // The private page owns live duplicate detection and transaction state.
    floor: u64,
    // One opportunity for the entire issued read and its optional write.
    pause: bool,
}

impl Remote {
    pub(super) fn attach(
        endpoint: EndpointRef,
        client: EntityId,
        generation: u64,
        slot: Domain,
    ) -> Result<Self, DeviceError> {
        if endpoint.kind != DeviceKind::Serial || endpoint.generation == 0 || generation == 0 {
            return Err(DeviceError::Invalid);
        }
        let mut port = Self {
            slot,
            endpoint,
            client,
            generation,
            floor: 0,
            pause: false,
        };
        port.init()?;
        Ok(port)
    }

    fn init(&mut self) -> Result<(), DeviceError> {
        self.pause = false;
        self.expect(msg::init(self.slot.generation()), msg::FLOOR)?;
        self.expect(self.floor, msg::READY)
    }

    fn fail(&mut self) -> DeviceError {
        self.slot.suspend();
        DeviceError::Unavailable
    }

    fn ask(&mut self, word: u64) -> Result<u64, DeviceError> {
        // Keep the exact word here, including an already consumed byte or
        // transmit result. Never repeat register I/O or a submitted call.
        match self.slot.call_with_pause(word, &mut self.pause) {
            TaskExit::Returned(v) if v != 0 => Ok(v),
            _ => Err(self.fail()),
        }
    }

    fn expect(&mut self, word: u64, expected: u64) -> Result<(), DeviceError> {
        if self.ask(word)? == expected {
            Ok(())
        } else {
            Err(self.fail())
        }
    }

    fn receive(&mut self, data: &mut [u8]) -> Result<usize, DeviceError> {
        let mut count = 0;
        for cell in data {
            let byte = Uart.receive();
            if let Some(b) = byte {
                *cell = b;
                count += 1;
            }
            let action = self.ask(byte.map_or(0, |b| u64::from(b) + 1))?;
            if action == msg::DONE | count as u64 {
                return Ok(count);
            }
            if action != msg::POLL || byte.is_none() {
                break;
            }
        }
        Err(self.fail())
    }

    fn transmit(&mut self, bytes: &[u8]) -> Result<usize, DeviceError> {
        let mut chunks = bytes.chunks(64).peekable();
        while let Some(chunk) = chunks.next() {
            let next = self.ask(msg::plane(chunk))?;
            if next == msg::FAULT {
                core::str::from_utf8(bytes).map_err(|_| DeviceError::Invalid)?;
                return Err(DeviceError::Fault);
            }
            if next == msg::SEND && chunks.peek().is_none() {
                // Transmit the immutable, approved bytes exactly once. A missing
                // result after this call is never permission to resubmit them.
                let text = core::str::from_utf8(bytes).map_err(|_| self.fail())?;
                let ok = Uart.transmit(text);
                let done = self.ask(u64::from(ok))?;
                if ok && done == msg::DONE | bytes.len() as u64 {
                    return Ok(bytes.len());
                }
                if !ok && done == msg::FAULT {
                    return Err(DeviceError::Fault);
                }
                break;
            }
            if next != msg::PLANE {
                break;
            }
        }
        Err(self.fail())
    }
}

impl DevicePortV1 for Remote {
    fn endpoint(&self) -> EndpointRef {
        self.endpoint
    }

    fn submit(
        &mut self,
        req: &DeviceRequest,
        data: &mut [u8],
        now: u64,
    ) -> Result<DeviceReceipt, DeviceError> {
        req.validate(self.endpoint, data.len(), now)?;
        if data.len() != req.len
            || req.subject != self.client
            || req.subject_generation != self.generation
            || req.attempt != 1
            || req.cost as usize != req.len
            || req.intent_id != now
            || req.deadline != now.checked_add(1).ok_or(DeviceError::Expired)?
        {
            return Err(DeviceError::Denied);
        }
        let tx = req.operation == DeviceOp::Write;
        if !tx {
            self.pause = true;
        }
        self.expect(msg::open(self.slot.generation(), tx, req.len), msg::ID)?;
        self.floor = self.floor.max(req.request_id);
        let action = self.ask(req.request_id)?;
        let count = match (req.operation, action) {
            (_, msg::STALE) => return Err(DeviceError::Denied),
            (DeviceOp::Read, msg::POLL) => self.receive(data)?,
            (DeviceOp::Write, msg::PLANE) => self.transmit(data)?,
            _ => return Err(self.fail()),
        };
        req.receipt(count, now)
    }
}

impl Console {
    /// Only inspect immediately after a successful read. A consumed
    /// opportunity means the periodic clock advanced during that transfer.
    pub(crate) fn read_paused(&self) -> bool {
        !self.0.port.pause
    }

    pub(crate) fn ready_for_turn(&mut self) -> bool {
        self.0.port.slot.ready_for_turn()
    }

    pub fn offline(&self) -> bool {
        !self.0.port.slot.online()
    }

    pub fn generation(&self) -> u32 {
        self.0.port.slot.generation()
    }

    pub fn replace_offline(&mut self, port: &Reserved, k: &Kernel, epoch: u32) -> bool {
        if !self.offline() {
            return true;
        }
        let driver = &mut self.0.port;
        let old = driver.slot.generation();
        if !port.replace(k, epoch, &mut driver.slot) {
            return false;
        }
        if driver.init().is_err()
            || driver.slot.call(msg::open(old, false, 1)) != TaskExit::Returned(0)
        {
            driver.slot.suspend();
            return false;
        }
        true
    }

    #[cfg(feature = "diagnostics")]
    pub fn interrupt(&mut self, code: u8) -> bool {
        let slot = &mut self.0.port.slot;
        let hit = match code {
            b'j' => matches!(slot.interrupt(false), TaskExit::Fault { .. }),
            b'k' => {
                slot.suspend();
                true
            }
            b'l' => slot.interrupt(true) == TaskExit::Preempted,
            _ => false,
        };
        hit && slot.call(msg::open(slot.generation(), false, 1)) == TaskExit::Unavailable
    }
}
