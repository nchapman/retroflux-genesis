use super::*;

fn rom(program: &[u16]) -> Vec<u8> {
    let mut rom = vec![0; 0x20000];
    rom[0x1c8..0x1ca].copy_from_slice(b"SV");
    for (i, word) in program.iter().enumerate() {
        rom[0x800 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
    }
    rom
}

/// Run each word of straight-line code as one instruction or immediate.
fn execute(program: &[u16]) -> Svp {
    let rom = rom(program);
    let mut svp = Svp::new(&rom);
    while usize::from(svp.pc) < IRAM + program.len() {
        svp.step(&rom);
    }
    svp
}

// Point PM4 at DRAM: `ldi PMC, address; ldi PMC, mode`, then a dummy access.
const PM4_READ: u16 = 0x000c;
const PM4_WRITE: u16 = 0x00c0;
fn pm4(address: u16, mode: u16, dummy: u16) -> [u16; 5] {
    [0x08e0, address, 0x08e0, mode, dummy]
}

#[test]
fn multiply_accumulate_adds_the_previous_product() {
    let svp = execute(&[
        0x0830, 0x1801, // ldi A, $1801
        0x0810, 0xfffe, // ldi X, -2
        0x0820, 0x0003, // ldi Y, 3
        0x9700, // mpya (r4), (r0)
    ]);
    assert_eq!(svp.a, 0x1801_0000 - 12);
    assert_eq!((svp.x, svp.y), (0, 0));
}

#[test]
fn arithmetic_sets_zero_and_negative_from_the_whole_accumulator() {
    // ldi A, 1; sub A, 1; then sub A, 1 again.
    assert_eq!(execute(&[0x0830, 1, 0x2800, 1]).st & (Z | N), Z);
    let svp = execute(&[0x0830, 1, 0x2800, 1, 0x2800, 1]);
    assert_eq!((svp.a, svp.st & (Z | N)), (0xffff_0000, N));
    // cmp leaves the accumulator alone.
    let svp = execute(&[0x0830, 5, 0x6800, 5]);
    assert_eq!((svp.a, svp.st & (Z | N)), (0x0005_0000, Z));
}

#[test]
fn pointer_modifiers_wrap_only_when_the_status_asks() {
    // r0 = 7 with a modulo of 8: `ld X, (r0+)` wraps, `(r0+!)` does not.
    assert_eq!(execute(&[0x0840, 3, 0x1807, 0x021c]).pointers[0], 0);
    assert_eq!(execute(&[0x0840, 3, 0x1807, 0x0214]).pointers[0], 8);
    assert_eq!(execute(&[0x0840, 3, 0x1808, 0x0218]).pointers[0], 15);
    assert_eq!(execute(&[0x1807, 0x021c]).pointers[0], 8);
}

#[test]
fn conditional_calls_return_through_the_stack() {
    let code = rom(&[
        0x4800, 0x0404, // call always, $404
        0x0810, 0x1234, // ldi X, $1234
        0x0065, // $404: ret
    ]);
    let mut svp = Svp::new(&code);
    svp.step(&code);
    assert_eq!((svp.pc, svp.stack[0], svp.depth), (0x404, 0x402, 1));
    svp.step(&code);
    svp.step(&code);
    assert_eq!((svp.x, svp.depth), (0x1234, 0));
    // bra z=1 falls through while Z is clear.
    assert_eq!(execute(&[0x4d50, 0x0500, 0x0810, 7]).x, 7);
}

#[test]
fn memory_ports_step_by_their_programmed_increment() {
    // DRAM, +2 words per access.
    let mut code = pm4(0x10, 0x1018, PM4_WRITE).to_vec();
    code.extend([0x08c0, 0xaaaa, 0x08c0, 0xbbbb]);
    code.extend(pm4(0x10, 0x1018, PM4_READ));
    code.extend([0x001c, 0x002c]); // ld X, PM4; ld Y, PM4
    let svp = execute(&code);
    assert_eq!((svp.dram[0x10], svp.dram[0x12]), (0xaaaa, 0xbbbb));
    assert_eq!((svp.x, svp.y), (0xaaaa, 0xbbbb));
    assert_eq!(svp.pmc, 0x1018_0014);
}

#[test]
fn cell_steps_and_overwrite_draw_tile_columns() {
    let mut code = pm4(0, 0x4418, PM4_WRITE).to_vec();
    code.extend([0x08c0, 0x1111, 0x08c0, 0x2222, 0x08c0, 0x3333]);
    code.extend(pm4(0, 0x4418, PM4_WRITE));
    code.extend([0x08c0, 0x0f0f]); // zero pixels are transparent
    let svp = execute(&code);
    assert_eq!(
        (svp.dram[0], svp.dram[1], svp.dram[32]),
        (0x1f1f, 0x2222, 0x3333)
    );
}

#[test]
fn port_writes_can_replace_instruction_ram() {
    let mut code = pm4(0x8003, 0x081c, PM4_WRITE).to_vec();
    code.extend([0x08c0, 0x4321]);
    assert_eq!(execute(&code).program[3], 0x4321);
}

#[test]
fn polling_loop_idles_until_the_68000_writes_a_job() {
    let mut code = vec![0; 0x2a]; // up to byte $854
    code[..5].copy_from_slice(&pm4(0x7f04, 0x0018, PM4_READ));
    code.extend([0x001c, 0x4c00, 0x042a]); // ld X, PM4; bra $42a
    let rom = rom(&code);
    let mut svp = Svp::new(&rom);
    svp.run_line(&rom);
    assert_eq!((svp.status, svp.pc), (WAIT_FE08, 0x42b));
    svp.write_word(0x30fe08, 0);
    svp.run_line(&rom);
    assert_eq!(svp.pc, 0x42a); // one instruction, still waiting
    svp.write_word(0x30fe08, 3);
    svp.run_line(&rom);
    assert_eq!((svp.status, svp.x), (0, 3));
}

#[test]
fn status_registers_hand_words_between_the_processors() {
    let mut svp = execute(&[0x08b0, 0xbeef]); // ldi XST
    assert_eq!(svp.read_register(0xa15004), Some(1));
    assert_eq!(svp.read_register(0xa15004), Some(0));
    assert_eq!(svp.read_register(0xa15002), Some(0xbeef));
    svp.write_register(0xa15000, 0x1234);
    assert_eq!((svp.ports[XST], svp.ports[PM0]), (0x1234, 2));
    assert_eq!(svp.read_register(0xa15006), None);
}

#[test]
fn cell_views_reorder_dram_into_tiles() {
    let mut svp = Svp::new(&rom(&[]));
    // Rows of the linear bitmap are 256 bytes apart, and tiles 4 bytes wide.
    svp.write_word(0x300100, 0x5678);
    svp.write_word(0x300004, 0x9abc);
    for (row, column) in [(0x390004, 0x390080), (0x3a0004, 0x3a0040)] {
        assert_eq!(
            [row, row + 1].map(|a| svp.read(a)),
            [Some(0x56), Some(0x78)]
        );
        assert_eq!(
            [column, column + 1].map(|a| svp.read(a)),
            [Some(0x9a), Some(0xbc)]
        );
    }
    assert!(!svp.write(0x390004, 1));
    assert!(svp.write(0x300005, 1));
    assert_eq!(svp.dram[2], 0x9a01);
}

#[test]
fn accumulator_moves_to_and_from_direct_addresses() {
    // ldi A, 5; ld $1c0, A; ldi A, 0; ld A, $1c0. Loads leave the flags alone.
    let svp = execute(&[0x0830, 5, 0x0fc0, 0x0830, 0, 0x07c0]);
    assert_eq!((svp.ram[0x1c0], svp.a, svp.st), (5, 5 << 16, 0));
}

#[test]
fn reading_pmc_returns_the_address_then_its_shifted_form() {
    // ldi PMC, $1234; ld X, PMC; then again from the start of the sequence.
    let svp = execute(&[0x08e0, 0x1234, 0x001e]);
    assert_eq!((svp.x, svp.status), (0x2343, PROGRAMMED));
    let svp = execute(&[0x08e0, 0x1234, 0x08e0, 0, 0x000c, 0x001e]);
    assert_eq!((svp.x, svp.status), (0x1234, HAVE_ADDRESS));
}

#[test]
fn accumulator_modifiers_are_arithmetic() {
    let modify = |value, op| execute(&[0x0830, value, op]);
    assert_eq!(modify(0x8002, 0x9002).a, 0xc001_0000); // shr
    assert_eq!(modify(0x4001, 0x9003).a, 0x8002_0000); // shl
    assert_eq!(modify(1, 0x9006).a, 0xffff_0000); // neg
    assert_eq!(modify(0xffff, 0x9007).a, 0x0001_0000); // abs
    assert_eq!(modify(0, 0x9006).st, Z);
}

#[test]
fn multiply_forms_load_factors_and_subtract() {
    let mut code = vec![
        0x0c03, 3, 0x0d03, 0xfffe, // ldi (r3|00), 3; ldi (r7|00), -2
        0x0830, 9, 0xb733, // ldi A, 9; mld (r7|00), (r3|00)
    ];
    let svp = execute(&code);
    assert_eq!((svp.a, svp.x, svp.y), (0, 3, 0xfffe));
    code.push(0x3733); // mpys
    assert_eq!(execute(&code).a, 12);
}

#[test]
fn double_indirect_reads_walk_program_memory() {
    // RAM0[1] points at the $1111 below: ld X, ((r3|01)) then ld Y.
    let svp = execute(&[
        0x0c07, 0x407, 0x0a17, 0x0a27, 0x4c00, 0x409, 0, 0x1111, 0x2222,
    ]);
    assert_eq!((svp.x, svp.y, svp.ram[1]), (0x1111, 0x2222, 0x409));
}

#[test]
fn rom_reads_carry_into_the_bank_bits() {
    let mut rom = vec![0; 0x40000];
    rom[..0x20000].copy_from_slice(&self::rom(&[
        0x08e0, 0xffff, 0x08e0, 0x0800, PM4_READ, 0x001c, 0x002c,
    ]));
    rom[0x1fffe..0x20002].copy_from_slice(&[1, 2, 3, 4]);
    let mut svp = Svp::new(&rom);
    for _ in 0..5 {
        svp.step(&rom);
    }
    assert_eq!((svp.x, svp.y, svp.pmc), (0x0102, 0x0304, 0x0801_0001));
}

#[test]
fn raw_status_poll_waits_for_the_68000_to_write() {
    let rom = rom(&[0x0018, 0x4c00, 0x0400]); // ld X, PM0; bra $400
    let mut svp = Svp::new(&rom);
    svp.run_line(&rom);
    assert_eq!(svp.status, WAIT_PM0);
    svp.write_register(0xa15002, 0);
    svp.step(&rom);
    svp.step(&rom);
    assert_eq!((svp.x, svp.ports[PM0]), (2, 0));
}
