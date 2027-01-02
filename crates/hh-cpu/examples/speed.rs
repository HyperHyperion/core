// SPDX-License-Identifier: QPL-1.0

//! Measures the speed of the interpreter with small loops.
//!
//! Run it with `cargo run --release -p hh-cpu --example speed`. Each loop
//! exercises one group of instructions. An argument selects the loops whose name contains it.
//! The loops do not represent a real workload. The second time of each loop is with address translation, and the third time is
//! also in a virtual machine.

use std::sync::Arc;
use std::time::{Duration, Instant};

use hh_cpu::format::Register;
use hh_cpu::{Cpu, Cr0, FeatureSet, InstructionSet, ZArch};
use hh_processor::Processor;
use hh_storage::MainStorage;

/// The time of one measurement. The result is the best of several measurements.
const TIME: Duration = Duration::from_millis(100);
/// The number of measurements for each loop.
const MEASUREMENTS: usize = 5;
/// The number of instructions between two reads of the host clock.
const BUDGET: u64 = 100_000;

/// The address of the loop.
const PROGRAM: u64 = 0x200;
/// The value of control register 0.
const CONTROL: u64 = Cr0::ALL_FLOAT_REGISTERS | Cr0::VECTOR | Cr0::TRANSACTIONS;

/// The bit in the first byte of the PSW that starts address translation.
const TRANSLATION: u8 = 0x04;
/// The segment table. The page table follows at 1000.
const TABLES: u64 = 0xC000;
/// The segment table of the host of a virtual machine.
const HOST_TABLES: u64 = 0x2_0000;
/// The state description of the virtual machine.
const DESCRIPTION: u64 = 0x3_0000;
/// The program that runs the virtual machine.
const HOST_PROGRAM: u64 = 0x3_1000;

/// One loop.
struct Loop {
    name: &'static str,
    /// The instructions, as hexadecimal digits. A branch to the start follows them.
    /// Register 4 contains 4000, and register 6 contains 6000.
    code: &'static str,
}

/// The text at address 8000. It contains characters of each length.
const TEXT: &str = "Großrechner, メインフレーム, 😀 and plain text. ";
/// The address of the text, and its maximum length in UTF-8.
const TEXT_AREA: (u64, usize) = (0x8000, 2000);

/// The loops. The storage at 4000 and 6000 contains zeros.
const LOOPS: [Loop; 56] = [
    // L 1,0x800; AHI 1,1; ST 1,0x800; LR 2,1; NR 2,3; LTR 2,2
    Loop { name: "basic", code: "58100800 A71A0001 50100800 1821 1423 1222" },
    Loop { name: "MVC, 8 bytes", code: "D20740006000" },
    Loop { name: "MVC, 256 bytes", code: "D2FF40006000" },
    Loop { name: "MVC, 256 bytes, fill", code: "D2FF40014000" },
    Loop { name: "XC, 256 bytes", code: "D7FF40006000" },
    Loop { name: "CLC, 256 bytes", code: "D5FF40006000" },
    Loop { name: "TR, 256 bytes", code: "DCFF40006000" },
    Loop { name: "STM and LM, 15 registers", code: "90E04000 98E04000" },
    // LR 8,4; LA 9,4095; LR 10,6; LR 11,9; MVCL 8,10
    Loop { name: "MVCL, 4095 bytes", code: "1884 41900FFF 18A6 18B9 0E8A" },
    // The same operands for CLCL.
    Loop { name: "CLCL, 4095 bytes", code: "1884 41900FFF 18A6 18B9 0F8A" },
    // LA 0,1; LR 8,4; LA 9,4095(4); SRST 9,8
    Loop { name: "SRST, 4095 bytes", code: "41000001 1884 41904FFF B25E0098" },
    // LA 0,1; LA 1,0(,6); LR 8,4; LA 9,4095; LR 10,6; TROO 8,10
    Loop { name: "TROO, 4095 bytes", code: "41000001 41106000 1884 41900FFF 18A6 B993008A" },
    // LA 1,0(,6); LR 8,4; LA 9,4095; TRTE 8,10
    Loop { name: "TRTE, 4095 bytes", code: "41106000 1884 41900FFF B9BF008A" },
    // LR 8,4; LA 9,4095; LR 10,6; LA 11,2000; CU12 8,10
    Loop { name: "CU12, 2000 bytes", code: "1884 41900FFF 18A6 41B007D0 B2A7008A" },
    // LR 8,4; LA 9,4095; LR 10,6; LA 11,2000; CU21 8,10
    Loop { name: "CU21, 2000 bytes", code: "1884 41900FFF 18A6 41B007D0 B2A6008A" },
    // LR 8,4; LA 9,4095; LLILL 10,0x8000; LA 11,2000; CU12 8,10
    Loop { name: "CU12, 2000 bytes, mixed", code: "1884 41900FFF A5AF8000 41B007D0 B2A7008A" },
    // LR 8,4; LA 9,4095; LR 10,6; LA 11,1000; CU14 8,10
    Loop { name: "CU14, 1000 bytes", code: "1884 41900FFF 18A6 41B003E8 B9B0008A" },
    // LA 1,0(,4); SR 2,2; LA 3,0(,6); CFC 7FE
    Loop { name: "CFC, 2048 bytes", code: "41104000 1B22 41306000 B21A07FE" },
    // LA 0,0; SR 2,2; PLO 2,0(4),2,0(6): compare and load
    Loop { name: "PLO, 4 bytes", code: "41000000 1B22 EE2240006000" },
    // LLILL 0,0x1000; LA 1,0(,6); LR 8,4; LA 9,4095; LLILL 10,0x8000; LA 11,2000;
    // CMPSC 8,10. The dictionary has symbols of one character only.
    Loop {
        name: "CMPSC, 2000 bytes",
        code: "A50F1000 41106000 1884 41900FFF A5AF8000 41B007D0 B263008A",
    },
    // CP A00(8),A08(8)
    Loop { name: "CP, 8 bytes", code: "F9770A000A08" },
    // ZAP 900(8),A00(8); AP 900(8),A08(8)
    Loop { name: "ZAP and AP, 8 bytes", code: "F87709000A00 FA7709000A08" },
    // ZAP 900(16),A00(8); MP 900(16),A08(8); DP 900(16),A08(8)
    Loop { name: "ZAP, MP and DP, 16 bytes", code: "F8F709000A00 FCF709000A08 FDF709000A08" },
    // MVC 900(16),A10; ED 900(16),A00
    Loop { name: "MVC and ED, 16 bytes", code: "D20F09000A10 DE0F09000A00" },
    // CVB 1,A20; CVD 1,900
    Loop { name: "CVB and CVD", code: "4F100A20 4E100900" },
    // LD 0,A40; AD 0,A48
    Loop { name: "LD and AD", code: "68000A40 6A000A48" },
    // LD 0,A40; MD 0,A48
    Loop { name: "LD and MD", code: "68000A40 6C000A48" },
    // LD 0,A40; DD 0,A48
    Loop { name: "LD and DD", code: "68000A40 6D000A48" },
    // LD 4,A40; SQXR 0,4
    Loop { name: "LD and SQXR", code: "68400A40 B3360004" },
    // LD 0,A50; ADB 0,A58
    Loop { name: "LD and ADB", code: "68000A50 ED000A58001A" },
    // LD 0,A50; MDB 0,A58
    Loop { name: "LD and MDB", code: "68000A50 ED000A58001C" },
    // LD 0,A50; DDB 0,A58
    Loop { name: "LD and DDB", code: "68000A50 ED000A58001D" },
    // LD 0,A50; AXBR 0,0
    Loop { name: "LD and AXBR", code: "68000A50 B34A0000" },
    // CDB 0,A58
    Loop { name: "CDB", code: "ED000A580019" },
    // LD 2,A60; LD 4,A68; ADTR 0,2,4. The other loops also have the two loads.
    Loop { name: "LD and ADTR", code: "68200A60 68400A68 B3D24002" },
    // MDTR 0,2,4
    Loop { name: "LD and MDTR", code: "68200A60 68400A68 B3D04002" },
    // DDTR 0,2,4
    Loop { name: "LD and DDTR", code: "68200A60 68400A68 B3D14002" },
    // LXDTR 0,2; LXDTR 4,4; DXTR 0,0,4
    Loop { name: "LXDTR and DXTR", code: "68200A60 68400A68 B3DC0002 B3DC0044 B3D94000" },
    // CDTR 2,4
    Loop { name: "LD and CDTR", code: "68200A60 68400A68 B3E40024" },
    // LD 4,A50; LLILF 0,function; PFPO. The long binary number has a small exponent.
    Loop { name: "PFPO, binary to decimal", code: "68400A50 C00F01090688 010A" },
    // LD 4,A60; LLILF 0,function; PFPO
    Loop { name: "PFPO, decimal to binary", code: "68400A60 C00F01060988 010A" },
    // LD 4,A60; LLILF 0,function; PFPO
    Loop { name: "PFPO, decimal to hex", code: "68400A60 C00F01010988 010A" },
    // LD 4,A70; LLILF 0,function; PFPO. The extended number has a very large exponent.
    Loop { name: "PFPO, large binary", code: "68400A70 C00F010A0788 010A" },
    // LD 4,A78; LLILF 0,function; PFPO. The extended number is approximately 1E-4000.
    Loop { name: "PFPO, small decimal", code: "68400A78 C00F01070A88 010A" },
    // CDPT 0,A00(8),8; CPDT 0,900(8),8
    Loop { name: "CDPT and CPDT", code: "ED070A0008AE ED07090008AC" },
    // VL 1,0(4); VST 1,0(6)
    Loop { name: "VL and VST", code: "E71040000006 E7106000000E" },
    // VLM 16,31,0(4); VSTM 16,31,0(6)
    Loop { name: "VLM and VSTM, 16 registers", code: "E70F40000C36 E70F60000C3E" },
    // VAF 1,2,3
    Loop { name: "VAF", code: "E712300020F3" },
    // VPERM 1,2,3,4
    Loop { name: "VPERM", code: "E7123000408C" },
    // VGFMG 1,2,3
    Loop { name: "VGFMG", code: "E712300030B4" },
    // VL 1,0(8); VFEEZBS 2,1,3
    Loop { name: "VL and VFEEZBS", code: "E71080000006 E72130300080" },
    // VL 1,A50; VFADB 2,1,1
    Loop { name: "VL and VFADB", code: "E7100A500006 E721100030E3" },
    // VL 1,A50; VFMADB 2,1,1,1
    Loop { name: "VL and VFMADB", code: "E7100A500006 E7211300108F" },
    // VL 1,A50; VFMAXDB 2,1,1,0
    Loop { name: "VL and VFMAXDB", code: "E7100A500006 E721100030EF" },
    // TBEGINC 0,0; L 1,0(,4); AHI 1,1; ST 1,0(,4); TEND
    Loop { name: "transaction, 1 page", code: "E56100000000 58104000 A71A0001 50104000 B2F80000" },
    // TBEGIN 0,0; STM 0,14,0(4); MVC 0(256,6),0(4); TEND
    Loop { name: "transaction, 2 pages", code: "E56000000000 90E04000 D2FF60004000 B2F80000" },
];

/// The decimal operands, and their address: two numbers of 8 bytes, an edit pattern, and a
/// number that fits in 32 bits.
const DECIMAL_AREA: (u64, &str) =
    (0xA00, "001234567890123C 000000098765432D 4020206B2020206B2020214B20204040 000000123456789C");

/// Long floating-point numbers, and their address: two hexadecimal, two binary and two decimal
/// numbers, and the first half of an extended binary and an extended decimal number.
const FLOAT_AREA: (u64, &str) = (
    0xA40,
    "4212345678901234 4198765432109876 3FF5345678901234 4008765432109877 26344D2C0D0C4A3B
     2238000012345ABC 73FF123456789ABC 0220123456789ABC",
);

/// Makes a PSW.
///
/// - `mask`: the first byte.
/// - `address`: the address of the first instruction.
fn psw(mask: u8, address: u64) -> [u8; 16] {
    let flags = [mask, 0, 0, 1, 0x80, 0, 0, 0];
    (u128::from(u64::from_be_bytes(flags)) << 64 | u128::from(address)).to_be_bytes()
}

/// Changes hexadecimal digits into bytes. It ignores spaces.
///
/// - `digits`: the digits.
fn bytes(digits: &str) -> Vec<u8> {
    let digits: Vec<u8> =
        digits.chars().filter_map(|digit| digit.to_digit(16)).map(|digit| digit as u8).collect();
    digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect()
}

/// Where a loop runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The addresses are real.
    Real,
    /// The CPU does address translation.
    Virtual,
    /// As [`Mode::Virtual`], but in a virtual machine.
    VirtualMachine,
}

/// Makes main storage with a loop and its data.
///
/// - `test`: the loop.
/// - `mask`: the first byte of the PSW that starts the loop.
fn storage_for(test: &Loop, mask: u8) -> MainStorage {
    let storage = MainStorage::new(0x4_0000).expect("the size is valid");
    let write = |address, bytes: &[u8]| storage.write(address, bytes).expect("it is valid");
    // LHI 4,0x4000; LHI 6,0x6000
    let mut program = bytes("A7484000 A7686000");
    let start = program.len();
    program.extend(bytes(test.code));
    // BRCTG 13,start: register 13 counts the passes.
    let distance = (start as i16 - program.len() as i16) / 2;
    program.extend([0xA7, 0xD7]);
    program.extend(distance.to_be_bytes());
    let text: Vec<u8> = TEXT.bytes().cycle().take(TEXT_AREA.1).collect();
    write(TEXT_AREA.0, &text);
    for (address, digits) in [DECIMAL_AREA, FLOAT_AREA] {
        write(address, &bytes(digits));
    }
    write(0x1A0, &psw(mask, PROGRAM));
    write(PROGRAM, &program);
    write_tables(&storage, TABLES);
    storage
}

/// Writes a segment table, and a page table after it. Each virtual address is equal to the
/// real address.
///
/// - `storage`: the main storage.
/// - `tables`: the address of the segment table.
fn write_tables(storage: &MainStorage, tables: u64) {
    storage.store(tables, tables + 0x1000).expect("the address is valid");
    for page in 0..0x10 {
        storage.store(tables + 0x1000 + 8 * page, page << 12).expect("the address is valid");
    }
}

/// Puts the loop in a virtual machine, and a host program in place of the loop. The virtual
/// machine has the same main storage as the host.
///
/// - `storage`: the main storage with the loop.
/// - `mask`: the first byte of the PSW of the virtual machine.
fn add_virtual_machine(storage: &MainStorage, mask: u8) {
    let write = |address, bytes: &[u8]| storage.write(address, bytes).expect("it is valid");
    // z/Architecture, the vector functions, and transactions.
    for (offset, byte) in [(0x02, 0x08), (0x4D, 0x02), (0x60, 0x10)] {
        write(DESCRIPTION + offset, &[byte]);
    }
    let fields = [(0x28, 1 << 60), (0x30, u64::MAX), (0x88, 0xF_FFFF)];
    let controls = [(0x100, CONTROL), (0x108, TABLES)];
    for (offset, value) in fields.into_iter().chain(controls) {
        write(DESCRIPTION + offset, &value.to_be_bytes());
    }
    write(DESCRIPTION + 0x90, &psw(mask, PROGRAM));
    write_tables(storage, HOST_TABLES);
    // SIE 0(15); BRC 15,*-4
    write(HOST_PROGRAM, &bytes("B214F000 A7F4FFFE"));
    write(0x1A0, &psw(0, HOST_PROGRAM));
}

/// Returns the number of nanoseconds for one pass through a loop.
///
/// - `instructions`: the instruction set of the CPU.
/// - `test`: the loop.
/// - `mode`: where the loop runs.
fn measure(instructions: &Arc<InstructionSet<ZArch>>, test: &Loop, mode: Mode) -> f64 {
    let mask = if mode == Mode::Real { 0 } else { TRANSLATION };
    let storage = storage_for(test, mask);
    let mut tables = TABLES;
    if mode == Mode::VirtualMachine {
        add_virtual_machine(&storage, mask);
        tables = HOST_TABLES;
    }
    let mut cpu = Cpu::new(Arc::new(storage), Arc::default(), Arc::clone(instructions));
    cpu.set_control_register(Register::new(0), CONTROL);
    cpu.set_control_register(Register::new(1), tables);
    cpu.set_register(Register::new(15), DESCRIPTION);
    cpu.restart();

    // The host executes two instructions while the virtual machine executes many.
    let budget = if mode == Mode::VirtualMachine { 2 } else { BUDGET };
    let mut best = f64::MAX;
    for _ in 0..MEASUREMENTS {
        let first: u64 = cpu.register(Register::new(13));
        let begin = Instant::now();
        while begin.elapsed() < TIME {
            cpu.run(budget);
        }
        let passes = first.wrapping_sub(cpu.register(Register::new(13)));
        best = best.min(begin.elapsed().as_secs_f64() * 1e9 / passes as f64);
    }
    best
}

/// Returns the number of instructions in a loop.
///
/// - `code`: the instructions.
fn instructions_in_loop(code: &[u8]) -> u64 {
    let mut count = 0;
    let mut offset = 0;
    while offset < code.len() {
        offset += usize::from(hh_cpu::format::Instruction::length_of(code[offset]));
        count += 1;
    }
    count
}

/// Measures each loop and prints the results.
fn main() {
    let features = FeatureSet::<ZArch>::default().build().expect("the features are valid");
    let instructions = Arc::new(features);
    println!(
        "{:<26} {:>12} {:>12} {:>12} {:>24}",
        "loop", "ns", "ns, DAT", "ns, VM", "million instructions/s"
    );
    let filter = std::env::args().nth(1).unwrap_or_default();
    for test in LOOPS.iter().filter(|test| test.name.contains(&filter)) {
        let time = measure(&instructions, test, Mode::Real);
        let translated = measure(&instructions, test, Mode::Virtual);
        let guest = measure(&instructions, test, Mode::VirtualMachine);
        // The branch is also an instruction.
        let count = instructions_in_loop(&bytes(test.code)) + 1;
        let speed = count as f64 * 1e3 / time;
        println!("{:<26} {time:>12.1} {translated:>12.1} {guest:>12.1} {speed:>24.0}", test.name);
    }
}
