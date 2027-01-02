//! Save states: one list of fields per device, used both to write its state
//! and to read it back.
//!
//! [`state!`] takes a struct apart by name, so a field that is neither saved
//! nor listed under `skip` does not compile. Each struct also writes a
//! checksum of its list: a state from a version with other fields is refused
//! instead of being read into the wrong places.

use std::collections::VecDeque;

/// The bytes of a state, on their way in or out.
pub struct Io {
    buf: Vec<u8>,
    pos: usize,
    load: bool,
    error: Option<String>,
}

impl Io {
    /// To write a state.
    pub fn save() -> Self {
        Io {
            buf: Vec::new(),
            pos: 0,
            load: false,
            error: None,
        }
    }

    /// To read one.
    pub fn load(data: Vec<u8>) -> Self {
        Io {
            buf: data,
            pos: 0,
            load: true,
            error: None,
        }
    }

    pub fn loading(&self) -> bool {
        self.load
    }

    /// Give up: nothing is read after this.
    pub fn fail(&mut self, why: impl Into<String>) {
        self.error.get_or_insert(why.into());
    }

    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// The bytes written, or whether everything was read.
    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        if self.load && self.pos != self.buf.len() {
            self.fail("the state has bytes left over");
        }
        match self.error {
            Some(e) => Err(e),
            None => Ok(self.buf),
        }
    }

    pub fn bytes(&mut self, b: &mut [u8]) {
        if !self.load {
            self.buf.extend_from_slice(b);
        } else if self.error.is_none() {
            match self.buf.get(self.pos..self.pos + b.len()) {
                Some(s) => {
                    b.copy_from_slice(s);
                    self.pos += b.len();
                }
                None => self.fail("the state is cut short"),
            }
        }
    }

    /// Marks the start of a struct with this list of fields.
    pub fn tag(&mut self, fields: &str) {
        let want = hash(fields.as_bytes()) as u16;
        let mut got = want;
        got.state(self);
        if got != want {
            self.fail("the state was saved by another version of the emulator");
        }
    }

    /// The length of a list. Every entry takes a byte or more.
    fn len(&mut self, n: usize) -> usize {
        let mut n = n as u64;
        n.state(self);
        if self.load && n > (self.buf.len() - self.pos) as u64 {
            self.fail("the state is damaged");
        }
        if self.error.is_some() {
            0
        } else {
            n as usize
        }
    }
}

/// 64-bit FNV-1a.
pub fn hash(b: &[u8]) -> u64 {
    b.iter().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ *b as u64).wrapping_mul(0x100_0000_01B3)
    })
}

pub trait State {
    fn state(&mut self, io: &mut Io);

    /// A run of them (bytes go in one piece).
    fn slice(v: &mut [Self], io: &mut Io)
    where
        Self: Sized,
    {
        for x in v {
            x.state(io);
        }
    }
}

impl State for u8 {
    fn state(&mut self, io: &mut Io) {
        io.bytes(std::slice::from_mut(self));
    }
    fn slice(v: &mut [u8], io: &mut Io) {
        io.bytes(v);
    }
}

macro_rules! ints {
    ($($t:ty),*) => {$(
        impl State for $t {
            fn state(&mut self, io: &mut Io) {
                let mut b = self.to_le_bytes();
                io.bytes(&mut b);
                *self = <$t>::from_le_bytes(b);
            }
        }
    )*};
}
ints!(u16, u32, u64, i32, i64);

impl State for usize {
    fn state(&mut self, io: &mut Io) {
        let mut n = *self as u64;
        n.state(io);
        *self = n as usize;
    }
}

impl State for bool {
    fn state(&mut self, io: &mut Io) {
        let mut n = *self as u8;
        n.state(io);
        *self = n != 0;
    }
}

impl<T: State, const N: usize> State for [T; N] {
    fn state(&mut self, io: &mut Io) {
        T::slice(self, io);
    }
}

impl<T: State + Default + Clone> State for Vec<T> {
    fn state(&mut self, io: &mut Io) {
        let n = io.len(self.len());
        if io.loading() && !io.failed() {
            self.resize(n, T::default());
        }
        T::slice(self, io);
    }
}

impl<T: State + Default + Clone> State for VecDeque<T> {
    fn state(&mut self, io: &mut Io) {
        let n = io.len(self.len());
        if io.loading() && !io.failed() {
            self.resize(n, T::default());
        }
        T::slice(self.make_contiguous(), io);
    }
}

impl<T: State + Default> State for Option<T> {
    fn state(&mut self, io: &mut Io) {
        let mut some = self.is_some();
        some.state(io);
        if io.failed() {
            return;
        }
        if !some {
            *self = None;
        } else {
            self.get_or_insert_with(T::default).state(io);
        }
    }
}

macro_rules! tuples {
    ($(($($t:ident $n:tt),*)),*) => {$(
        impl<$($t: State),*> State for ($($t,)*) {
            fn state(&mut self, io: &mut Io) {
                $(self.$n.state(io);)*
            }
        }
    )*};
}
tuples!((A 0, B 1), (A 0, B 1, C 2), (A 0, B 1, C 2, D 3), (A 0, B 1, C 2, D 3, E 4));

/// `state!(Timer { count, mode } skip { log });`
#[macro_export]
macro_rules! state {
    ($t:ident { $($f:ident),* $(,)? } $(skip { $($s:ident),* $(,)? })?) => {
        impl $crate::State for $t {
            fn state(&mut self, io: &mut $crate::Io) {
                let $t { $($f,)* $($($s: _,)*)? } = self;
                io.tag(concat!(stringify!($t) $(, " ", stringify!($f))*));
                $($crate::State::state($f, io);)*
            }
        }
    };
}

/// The same for an enum without data: `state_enum!(Phase { Idle, Busy });`
#[macro_export]
macro_rules! state_enum {
    ($t:ident { $($v:ident),* $(,)? }) => {
        impl $crate::State for $t {
            fn state(&mut self, io: &mut $crate::Io) {
                const ALL: &[$t] = &[$($t::$v),*];
                // Every variant is in the list, or this does not compile.
                match self { $($t::$v => {})* }
                let mut n = ALL.iter().position(|v| v == self).unwrap_or(0) as u8;
                n.state(io);
                match ALL.get(n as usize) {
                    Some(v) => *self = *v,
                    None => io.fail("the state is damaged"),
                }
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Debug, Default)]
    enum Mode {
        #[default]
        Idle,
        Busy,
    }
    state_enum!(Mode { Idle, Busy });

    #[derive(Default, PartialEq, Debug)]
    struct Chip {
        regs: [u16; 3],
        list: Vec<u8>,
        queue: VecDeque<(u8, bool)>,
        at: Option<(u64, u8, u8, u8)>,
        none: Option<u32>,
        mode: Mode,
        n: usize,
        level: i64,
        log: bool,
    }
    state!(Chip { regs, list, queue, at, none, mode, n, level } skip { log });

    fn chip() -> Chip {
        Chip {
            regs: [1, 0xFFFF, 3],
            list: vec![9; 5],
            queue: [(1, true), (2, false)].into(),
            at: Some((u64::MAX, 1, 2, 3)),
            none: None,
            mode: Mode::Busy,
            n: 77,
            level: -5,
            log: false,
        }
    }

    fn saved() -> Vec<u8> {
        let mut io = Io::save();
        chip().state(&mut io);
        io.finish().unwrap()
    }

    #[test]
    fn round_trip() {
        let mut c = Chip {
            list: vec![1; 50],
            none: Some(3),
            log: true,
            ..Chip::default()
        };
        let mut io = Io::load(saved());
        c.state(&mut io);
        io.finish().unwrap();
        // What is skipped stays as it was.
        assert_eq!(c, Chip { log: true, ..chip() });
    }

    #[test]
    fn bad_states_are_refused() {
        let load = |b: Vec<u8>| {
            let mut io = Io::load(b);
            Chip::default().state(&mut io);
            io.finish().map(|_| ())
        };
        let good = saved();
        for n in 0..good.len() {
            assert!(load(good[..n].to_vec()).is_err(), "cut at {n}");
        }
        let mut long = good.clone();
        long.push(0);
        assert!(load(long).is_err());
        let mut other = good.clone();
        other[0] ^= 1;
        assert!(load(other).unwrap_err().contains("another version"));
        // A huge list is refused, not allocated.
        let mut huge = good;
        huge[8..16].fill(0xFF);
        assert!(load(huge).is_err());
    }
}
