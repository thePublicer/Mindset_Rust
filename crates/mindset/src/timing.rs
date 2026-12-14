//! Master timebase.
//!
//! Every clock in the Mindset derives from crystals whose frequencies are
//! all integer divisors of 2520 MHz, so one time unit (TU) = 1/2520 MHz
//! represents every device clock exactly (no drift, no accumulators):
//!
//! | Clock                         | Frequency      | TU per clock |
//! |-------------------------------|----------------|--------------|
//! | Master / VDP dot (315/11 MHz) | 28.636363 MHz  | 88           |
//! | NTSC pixel                    | 14.318181 MHz  | 176          |
//! | System i8042                  | 7.159091 MHz   | 352          |
//! | Sound i8042                   | 12.000000 MHz  | 210          |
//! | FDC i8272A                    | 8.000000 MHz   | 315          |
//! | 80186 CLKOUT / kbd i8749      | 6.000000 MHz   | 420          |

pub const TU_PER_SEC: u64 = 2_520_000_000;

pub const TU_DOT: u64 = 88;
pub const TU_SYSMCU: u64 = 352;
pub const TU_SNDMCU: u64 = 210;
pub const TU_FDC: u64 = 315;
pub const TU_CPU: u64 = 420;
pub const TU_KBDMCU: u64 = 420;

/// VDP raster: 910 dots x 525 lines (59.94 Hz progressive).
pub const H_TOTAL: u64 = 910;
pub const V_TOTAL: u64 = 525;
pub const TU_LINE: u64 = H_TOTAL * TU_DOT;
pub const TU_FRAME: u64 = TU_LINE * V_TOTAL;
