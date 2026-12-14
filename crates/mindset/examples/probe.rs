//! Debug probe: boot and print MCU state per frame.
//! cargo run --release -p mindset --example probe -- <boot.rom> [frames]
use mindset::{Config, Machine, RomSet};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let roms = RomSet::from_boot_rom(a[1].as_ref()).unwrap();
    let frames: u64 = a.get(2).map(|s| s.parse().unwrap()).unwrap_or(60);
    let mut m = Machine::new(&roms, &Config::default());
    for f in 0..frames {
        m.run_frame();
        let s = &m.board.sys;
        let k = &m.board.kbd;
        println!(
            "f{f:4} cpu={:05X} | sys pc={:03X} a={:02X} p2={:02X} ibf={} obf={} f1={} cyc={} | kbd pc={:03X} p1={:02X} p2={:02X} | snd pc={:03X} | fdc.int={} trap.int={} trap.drq={} int0con={:02X} req={:02X} isr={:02X}",
            m.cpu.cpu.pc(), s.pc, s.a, s.p2, s.ibf as u8, s.obf as u8, s.f1 as u8, s.cycles, k.pc, k.p1, k.p2, m.board.snd.pc,
            m.board.fdc.int as u8, m.board.iotrap.int as u8, m.board.iotrap.drq as u8,
            m.cpu.pcb.ext_con[0], m.cpu.pcb.request, m.cpu.pcb.in_service
        );
    }
}
