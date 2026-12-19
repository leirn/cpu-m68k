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

`cargo test` runs the unit tests, among them a check that no opcode is
accepted by two patterns of the decoder.

The conformance data comes from
[SingleStepTests/680x0](https://github.com/SingleStepTests/680x0), downloaded
by `scripts/fetch-test-data.sh` into `test-data/`, pinned to a commit:

- The decoder is checked against the reference decoding of all 65,536
  opcodes (`map/68000.official.json`): validity, instruction, size,
  registers and addressing modes.

  ```sh
  cargo test --test decode_map -- --ignored
  ```

- SingleStepTests compare registers, prefetch queue, memory and clocks after
  each instruction (the `.json.gz` files are read directly). All 124 files
  pass: 1,000,060 tests, address errors included (2 tests whose expected
  state contradicts their own bus cycles are skipped). About 20 s in release
  mode; `SST_FILTER=MOVE,ADD` runs some files only.

  ```sh
  SST_DIR=test-data/sst cargo test --release --test single_step -- --ignored --nocapture
  ```

- `tests/interrupts.rs` covers what SingleStepTests leaves out: reset,
  interrupts (autovector, mask, edge-triggered level 7), STOP, trace,
  user-mode privilege violations, illegal opcodes, double fault.

CI runs all of them.

## Status

| Step | Status |
|---|---|
| 1. Decoder: declarative list of patterns, runtime decoding | done, matches the reference map on all 65,536 opcodes |
| 2. Execution of every instruction, checked with SingleStepTests | done, cycle-exact on the whole suite |
| 3. 65,536-entry table built from the same patterns | only if profiling asks for it |

Timing follows the bus: every read, write and internal cycle goes through
`Bus16::tick` in the order of the real CPU, prefetches included, so the
clocks of `step()` are those of the hardware (DIVU/DIVS included). Address
errors build the 14-byte group 0 frame with the values the 68000 really
pushes.

Layout: `src/cpu/bus_cycles.rs` (bus accesses, prefetch queue),
`src/cpu/operand.rs` (effective addresses), `src/cpu/execute.rs`
(instructions), `src/cpu/mod.rs` (registers, exceptions, interrupts).

The decoder (`src/decode.rs`) describes each instruction once, as a mask, a
value and the addressing modes it accepts (`src/instruction.rs`). A pattern
that refuses an opcode lets the next one try, which tells overlapping
encodings apart (ADDX where `ADD Dn,<ea>` would take a register, EXG and
ABCD inside AND, MOVEP inside the bit operations...).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.
