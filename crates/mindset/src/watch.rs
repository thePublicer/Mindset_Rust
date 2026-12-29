//! Watching a program, to tell afterwards why it stopped.
//!
//! [`Watch`] remembers for every address when the processor was last there. So
//! once a program goes round in a loop, the most recent places outside that
//! loop are its way into it, even if that was minutes ago. For each `INT` it
//! also keeps the registers of the last call, which say what was asked for,
//! and it notes the last step before the processor left all code. It changes
//! nothing in the machine.

use crate::board::Board;
use i186::Cpu;
use std::collections::HashMap;

/// The processor before an instruction: AX CX DX BX SP BP SI DI, ES CS SS DS,
/// IP, flags; then the eight bytes at CS:IP and whether HLT holds it.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Step {
    pub regs: [u16; 14],
    pub code: [u8; 8],
    pub halted: bool,
}

/// The size of a [`Step`] from [`Step::write`].
pub const STEP_BYTES: usize = 38;

impl Step {
    pub fn new(cpu: &Cpu, board: &Board) -> Self {
        let mut regs = [0; 14];
        regs[..8].copy_from_slice(&cpu.regs);
        regs[8..12].copy_from_slice(&cpu.sregs);
        regs[12] = cpu.ip;
        regs[13] = cpu.flags;
        Step {
            regs,
            code: bytes(board, cpu.sregs[1], cpu.ip),
            halted: cpu.halted,
        }
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.regs.iter().flat_map(|r| r.to_le_bytes()));
        out.extend(self.code);
        out.extend([self.halted as u8, 0]);
    }
}

fn bytes(board: &Board, cs: u16, ip: u16) -> [u8; 8] {
    std::array::from_fn(|i| board.peek(((cs as u32) << 4) + ip.wrapping_add(i as u16) as u32))
}

pub struct Watch {
    /// For each address: when (steps, upper 48 bits) and with which CS.
    last: Vec<u64>,
    now: u64,
    /// Registers at the last call of each `INT`, by address.
    calls: HashMap<u32, Step>,
    /// The last step in real code, and the first one after it.
    stray: Option<(Step, Step)>,
    lost: bool,
    before: Step,
    /// Steps to hand over, while somebody asks for them.
    pub steps: Option<Vec<Step>>,
}

impl Default for Watch {
    fn default() -> Self {
        Watch {
            last: vec![0; 1 << 20],
            now: 0,
            calls: HashMap::new(),
            stray: None,
            lost: false,
            before: Step::default(),
            steps: None,
        }
    }
}

impl Watch {
    #[inline]
    pub fn see(&mut self, cpu: &Cpu, board: &Board) {
        let cs = cpu.sregs[1];
        let at = ((cs as u32) << 4).wrapping_add(cpu.ip as u32) & 0xFFFFF;
        self.now += 1;
        if !cpu.halted {
            self.last[at as usize] = self.now << 16 | cs as u64;
        }
        // The BIOS is passed over: an INT without a driver goes through it, or
        // the invalid instructions out there do.
        if at < 0xF0000 {
            let lost = !board.has_code(at);
            if lost {
                if !self.lost && !(self.stray.is_some() && self.from_interrupt(board)) {
                    self.stray = Some((self.before, Step::new(cpu, board)));
                }
            } else {
                // cheap: only the registers. The code is read when it is needed
                self.before.regs[..8].copy_from_slice(&cpu.regs);
                self.before.regs[8..12].copy_from_slice(&cpu.sregs);
                self.before.regs[12] = cpu.ip;
                self.before.regs[13] = cpu.flags;
            }
            self.lost = lost;
        }
        if board.peek(at) == 0xCD {
            self.calls.insert(at, Step::new(cpu, board));
        }
        if let Some(steps) = &mut self.steps {
            steps.push(Step::new(cpu, board));
        }
    }

    /// Did the last real code only return to where an interrupt came from?
    fn from_interrupt(&self, board: &Board) -> bool {
        bytes(board, self.before.regs[9], self.before.regs[12])[0] == 0xCF
    }

    /// The `n` places where the processor was last, except those in `steps`
    /// and those that `skip` leaves out, oldest first. Registers are only
    /// known for `INT` instructions; for others, all but CS and IP are 0.
    pub fn way(
        &self,
        board: &Board,
        steps: &[Step],
        n: usize,
        skip: impl Fn(u32) -> bool,
    ) -> Vec<Step> {
        let lin = |s: &Step| ((s.regs[9] as u32) << 4).wrapping_add(s.regs[12] as u32) & 0xFFFFF;
        let seen: std::collections::HashSet<u32> = steps.iter().map(lin).collect();
        let mut found: Vec<(u64, u32)> = (0..)
            .zip(&self.last)
            .filter(|(at, &v)| v != 0 && !seen.contains(at) && !skip(*at))
            .map(|(at, &v)| (v, at))
            .collect();
        found.sort_unstable_by(|a, b| b.cmp(a));
        found.truncate(n);
        found.reverse();
        found
            .into_iter()
            .map(|(v, at)| {
                let cs = v as u16;
                let ip = at.wrapping_sub((cs as u32) << 4) as u16;
                let mut s = self.calls.get(&at).copied().unwrap_or_default();
                if s.regs[9] != cs || s.regs[12] != ip {
                    s = Step::default();
                    s.regs[9] = cs;
                    s.regs[12] = ip;
                }
                s.code = bytes(board, cs, ip);
                s
            })
            .collect()
    }

    /// The last step in real code and the first one outside, if the processor
    /// is still outside.
    pub fn stray(&self, board: &Board) -> Option<(Step, Step)> {
        let (mut from, to) = self.stray.filter(|_| self.lost)?;
        from.code = bytes(board, from.regs[9], from.regs[12]);
        Some((from, to))
    }
}
