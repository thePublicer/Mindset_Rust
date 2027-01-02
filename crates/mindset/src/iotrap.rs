//! IBM PC hardware I/O trap (ported from `rtl/mindset_iotrap.sv`).
//!
//! CPU accesses to ports 0x0000-0x7FFF are captured as (address, data)
//! word pairs into an 8-word FIFO and raise DRQ1; the BIOS drains them by
//! DMA from 0x8040, after which INT0 fires so it can emulate the PC
//! peripheral in software.
//!
//! Reads also raise NMI, which the FPGA core does not have: the BIOS's INT 02h
//! handler returns the emulated value in AX, while its INT0 handler drops it
//! (see "PC port reads and NMI" in `docs/ACCURACY.md`).

#[derive(Default)]
pub struct IoTrap {
    enabled: bool,
    data: [u16; 8],
    pos: usize,
    len: usize,
    pub drq: bool,
    pub int: bool,
    /// The FIFO holds a read.
    read: bool,
    /// NMI edge, taken by the CPU (read-and-clear).
    pub nmi: bool,
}

impl IoTrap {
    pub fn new() -> Self {
        IoTrap {
            enabled: true,
            ..Default::default()
        }
    }

    pub fn reset(&mut self) {
        *self = IoTrap::new();
    }

    /// A trapped access. `addr15` = {port[14:1], odd-byte}.
    pub fn access(&mut self, write: bool, addr15: u16, wdata: u16) {
        if self.enabled && self.len <= 6 {
            self.data[self.len] = ((!write as u16) << 15) | (addr15 & 0x7FFF);
            self.data[self.len + 1] = if write { wdata } else { 0 };
            self.len += 2;
            self.read |= !write;
            self.drq = true;
        }
    }

    /// DMA read of the FIFO at 0x8040.
    pub fn dma_read(&mut self) -> u16 {
        let v = if self.pos < self.len {
            self.data[self.pos & 7]
        } else {
            0
        };
        if self.pos + 1 >= self.len {
            self.drq = false;
            self.int = true;
            self.nmi |= std::mem::take(&mut self.read);
            self.pos = 0;
            self.len = 0;
        } else {
            self.pos += 1;
        }
        v
    }

    pub fn enable(&mut self) {
        self.enabled = true;
    }

    pub fn irq_clear(&mut self) {
        self.int = false;
    }

    pub fn disable(&mut self) {
        self.enabled = false;
        self.pos = 0;
        self.len = 0;
        self.drq = false;
        self.int = false;
        self.read = false;
        self.nmi = false;
    }
}

state::state!(IoTrap {
    enabled, data, pos, len, drq, int, read, nmi,
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads_raise_nmi_once_the_fifo_is_drained() {
        let mut t = IoTrap::new();
        t.access(true, 0x61, 0x03);
        t.dma_read();
        t.dma_read();
        assert!(t.int && !t.nmi);
        t.irq_clear();
        // A write waiting ahead of the read is drained first, in order.
        t.access(true, 0x61, 0x83);
        t.access(false, 0x60, 0);
        assert_eq!([t.dma_read(), t.dma_read()], [0x0061, 0x0083]);
        assert_eq!(t.dma_read(), 0x8060);
        assert!(!t.nmi && !t.int);
        t.dma_read();
        assert!(t.nmi && t.int && !t.drq);
    }

    #[test]
    fn disabling_forgets_a_read() {
        let mut t = IoTrap::new();
        t.access(false, 0x60, 0);
        t.disable();
        t.enable();
        t.access(true, 0x61, 0);
        t.dma_read();
        t.dma_read();
        assert!(!t.nmi);
    }
}
