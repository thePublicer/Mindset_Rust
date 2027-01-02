//! 1984 Mindset M1001 / 1986 Mindset II (M1500) system emulation.
//!
//! Hardware behaviour is ported from the `Mindset_MiSTer` FPGA core
//! (`rtl/*.sv`), which follows MAME `src/mame/misc/mindset.cpp`.

pub mod audio;
pub mod board;
pub mod card;
pub mod cart;
pub mod composite;
pub mod debug;
pub mod epson;
pub mod fdc;
pub mod gcp;
pub mod ide;
pub mod iotrap;
pub mod keyboard;
pub mod machine;
pub mod notes;
pub mod printer;
pub mod roms;
pub mod rs232;
pub mod sasi;
pub mod state;
pub mod timing;
pub mod vdp;
pub mod watch;

pub use board::{Board, Rtc};
pub use machine::{Config, Machine, Model};
pub use roms::RomSet;
