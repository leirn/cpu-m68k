# cpu-m68k

Bus-agnostic Motorola 68000 CPU core in Rust (`no_std`), built on
[cpu-bus](https://github.com/leirn/cpu-bus), meant for the
TI-89 / TI-92 family, the Mega Drive, the Neo Geo, the Amiga and the
Atari ST.

## Usage

The machine implements `cpu_bus::Bus16` (24-bit addresses, 16-bit
big-endian data) and `cpu_m68k::Bus` (interrupt acknowledge). Each bus cycle
lasts 4 clocks; the CPU calls `tick` before each access and for internal
cycles, so peripherals can be advanced there. Interrupts use autovectors by
default (`interrupt_ack` returns 24 + level), which is what the Mega Drive and
the TI-89 use.

```rust
use cpu_m68k::cpu_bus::Bus16;
use cpu_m68k::{Bus, Cpu};

struct Machine { ram: Vec<u8> }

impl Bus16 for Machine {
    fn read_byte(&mut self, addr: u32) -> u8 { self.ram[addr as usize] }
    fn read_word(&mut self, addr: u32) -> u16 {
        u16::from_be_bytes([self.ram[addr as usize], self.ram[addr as usize + 1]])
    }
    fn write_byte(&mut self, addr: u32, value: u8) { self.ram[addr as usize] = value; }
    fn write_word(&mut self, addr: u32, value: u16) {
        self.ram[addr as usize..addr as usize + 2].copy_from_slice(&value.to_be_bytes());
    }
}

impl Bus for Machine {}

let mut machine = Machine { ram: vec![0; 0x100_0000] };
let mut cpu = Cpu::new();
cpu.reset(&mut machine);
cpu.set_ipl(6); // e.g. Mega Drive VBlank
let clocks = cpu.step(&mut machine);
```

## Tests

Per-instruction tests come from
[SingleStepTests/680x0](https://github.com/SingleStepTests/680x0). The
`.json.gz` files are read directly:

```sh
SST_DIR=path/to/680x0/68000/v1 cargo test -- --ignored --nocapture
```

## Status

Skeleton: registers with USP/SSP switching, prefetch queue, reset,
interrupts and exception processing, and the `NOP`, `STOP`, `MOVEQ`
opcodes. Still to do: effective-address decoding, the rest of the
instruction set, address errors, trace, and exact exception timing.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.
