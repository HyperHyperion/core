// SPDX-License-Identifier: QPL-1.0

//! Tests of the running system and of the commands of the operator.

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hh_devices::disk::create::NewDisk;
use hh_devices::disk::model::DiskType;
use hh_system::config::MachineConfig;
use hh_system::{Emulator, Event, Listener, Symbols};

/// Keeps the events for the test.
#[derive(Default)]
struct Log(Mutex<Vec<Event>>);

impl Listener for Log {
    fn event(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

impl Log {
    /// Returns a copy of all events.
    fn events(&self) -> Vec<Event> {
        self.0.lock().unwrap().clone()
    }

    /// Waits until an event has a text. The test fails after one minute.
    ///
    /// - `text`: a part of the text.
    fn wait_for(&self, text: &str) {
        let begin = Instant::now();
        loop {
            let events = self.events();
            if events.iter().any(|event| event.to_string().contains(text)) {
                return;
            }
            assert!(begin.elapsed() < Duration::from_secs(60), "no {text:?} in {events:?}");
            thread::sleep(Duration::from_millis(1));
        }
    }
}

/// A system for a test, and the directory with its files.
struct Bench {
    emulator: Emulator,
    log: Arc<Log>,
    directory: PathBuf,
}

impl Bench {
    /// Starts a system.
    ///
    /// - `name`: the name of the directory. It must be different for each test.
    /// - `files`: the names and the contents of the files. In each text, `@` is the directory.
    ///   The first file is the configuration.
    /// - `failures`: the number of steps that must fail.
    fn new(name: &str, files: &[(&str, &[u8])], failures: usize) -> Self {
        let directory =
            std::env::temp_dir().join(format!("hh-system-{name}-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let replacement = directory.to_str().unwrap().to_owned();
        for (file, contents) in files {
            let contents = match std::str::from_utf8(contents) {
                Ok(text) => text.replace('@', &replacement).into_bytes(),
                Err(_) => contents.to_vec(),
            };
            fs::write(directory.join(file), contents).unwrap();
        }
        let symbols = Arc::new(Symbols::new());
        let (config, _) = MachineConfig::load(&directory.join(files[0].0), &symbols).unwrap();
        let log = Arc::new(Log::default());
        let emulator = Emulator::new(&config, symbols, log.clone()).unwrap();
        let bench = Self { emulator, log, directory };
        assert_eq!(bench.emulator.run_steps(&config.steps), failures, "{:?}", bench.log.0);
        bench
    }

    /// Does a command that must be successful, and returns its response as one text.
    ///
    /// - `command`: the command.
    fn run(&self, command: &str) -> String {
        match self.emulator.command(command) {
            Ok(lines) => lines.join("\n"),
            Err(error) => panic!("{command}: {error}"),
        }
    }

    /// Does a command that must fail, and returns the error.
    ///
    /// - `command`: the command.
    fn fail(&self, command: &str) -> String {
        self.emulator.command(command).expect_err(command).to_string()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.emulator.end();
        let _ = fs::remove_dir_all(&self.directory);
    }
}

/// The cards of an S/370 program. The first card contains the PSW and the command that reads the
/// second card to the address X'200'.
///
/// The program writes the line `HELLO` on the console 009, waits for the interruption, and then
/// enters a wait state with the address X'AAA'.
fn program() -> Vec<u8> {
    let mut first = vec![0; 80];
    first[..24].copy_from_slice(
        &[0x0008_0000_0000_0200_u64, 0x0200_0200_2000_0050, 0].map(u64::to_be_bytes).concat(),
    );
    let words: [u32; 16] = [
        // 200: MVC 48(4),230   the channel address word
        0xD203_0048,
        0x0230_D207,
        // 206: MVC 78(8),238   the input/output new PSW
        0x0078_0238,
        // 20C: SIO 009; LPSW 228
        0x9C00_0009,
        0x8200_0228,
        0,
        0,
        0,
        0,
        0,
        // 228: a wait state with input/output interruptions
        0x020A_0000,
        0x0000_0000,
        // 230: the address of the channel program, and a space
        0x0000_0240,
        0,
        // 238: the last wait state
        0x000A_0000,
        0x0000_0AAA,
    ];
    let mut second = words.map(u32::to_be_bytes).concat();
    // 240: write five characters. 248: the text
    second.extend([0x09, 0x00, 0x02, 0x48, 0x20, 0x00, 0x00, 0x05]);
    second.extend([0xC8, 0xC5, 0xD3, 0xD3, 0xD6, 0, 0, 0]);
    second.resize(80, 0);
    [first, second].concat()
}

/// A configuration with a card reader, a console in the window and a printer.
const CONFIG: &[u8] = b"ARCHLVL S/370
MAINSIZE 1
CPUSERIAL 123456
CPUMODEL 3033
PANRATE FAST
000C 3505 @/program.deck ebcdic
0009 1052-C
000E 1403 @/printer.txt
";

/// Makes the system of [`CONFIG`].
///
/// - `name`: see [`Bench::new`].
fn bench(name: &str) -> Bench {
    Bench::new(name, &[("test.cnf", CONFIG), ("program.deck", &program())], 0)
}

#[test]
fn an_operator_loads_a_program_and_reads_its_console() {
    let bench = bench("load");
    bench.log.wait_for("PANRATE has no effect");
    assert_eq!(bench.run("ipl 00c"), "CPU 00 starts the program from device 0:000C");
    bench.log.wait_for("HELLO");
    bench
        .log
        .wait_for("CPU 00 is in a wait state that no interruption can end. PSW 000A0000 00000AAA");
    assert_eq!(bench.run("psw"), "PSW 000A0000 00000AAA");
    assert!(bench.run("r 248.5").contains("C8C5D3D3 D6"), "{}", bench.run("r 248.5"));
    // The second load needs the cards again.
    assert!(bench.fail("ipl 00c").ends_with("sense 40100000"));
    bench.run("devinit 00c");
    bench.run("iplc 00c parm abc");
    assert!(bench.run("gpr").starts_with("GR00=C1C2C300 GR01=00000000"), "{}", bench.run("gpr"));
}

/// A program that reads one command from the service processor. It enters a wait state with the
/// address X'AAA', and the command is in the block at the address X'2000'.
fn console_program() -> Vec<u8> {
    let mut bytes = vec![0; 0x2008];
    let mut put =
        |place: usize, data: &[u8]| bytes[place..place + data.len()].copy_from_slice(data);
    put(0, &[0, 8, 0, 0, 0x80, 0, 2, 0]);
    // The external new PSW
    put(0x58, &[0, 8, 0, 0, 0x80, 0, 2, 0x20]);
    // 200: LM 1,2,280; SERVC 1,2; LCTL 0,0,290; LPSW 298
    put(0x200, &[0x98, 0x12, 2, 0x80, 0xB2, 0x20, 0, 0x12]);
    put(0x208, &[0xB7, 0, 2, 0x90, 0x82, 0, 2, 0x98]);
    // 220: LM 1,2,288; SERVC 1,2; LPSW 2A0
    put(0x220, &[0x98, 0x12, 2, 0x88, 0xB2, 0x20, 0, 0x12, 0x82, 0, 2, 0xA0]);
    put(0x280, &[0, 0x78, 0, 5, 0, 0, 0x10, 0, 0, 0x77, 0, 5, 0, 0, 0x20, 0]);
    put(0x290, &[0, 0, 2, 0, 0, 0, 0, 0, 1, 0x0A, 0, 0, 0x80, 0, 0, 0]);
    put(0x2A0, &[0, 0x0A, 0, 0, 0x80, 0, 0x0A, 0xAA]);
    // The program accepts usual commands. Both functions complete without an interruption.
    put(0x1000, &[0, 0x40, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0x80, 0, 0, 0]);
    put(0x2000, &[2, 0, 0x80]);
    bytes
}

#[test]
fn the_service_processor_has_a_console() {
    let config = b"ARCHLVL ESA/390\nMAINSIZE 1\n0009 1052-C .\n";
    let bench = Bench::new("service", &[("a.cnf", config), ("core", &console_program())], 0);
    assert_eq!(bench.fail("!x"), "the operating system does not accept urgent commands");
    let file = bench.directory.join("core");
    let file = file.to_str().unwrap();
    assert!(bench.run(&format!("ipl {file} clear")).ends_with("core"));
    bench.log.wait_for("the operating system uses the console of the service processor");
    assert_eq!(bench.fail("ssd 5"), "the operating system does not accept a request to shut down");
    // The prefix of a device has priority.
    bench.run(".first");
    bench.run("detach 009");
    bench.run(". HELLO");
    bench.log.wait_for("PSW 000A0000 80000AAA");
    assert!(bench.run("r 2000.80").contains("HELLO"), "{}", bench.run("r 2000.80"));
    assert!(bench.fail(&format!("ipl {file} parm x")).ends_with("is not a Linux kernel"));
    assert!(bench.fail("ipl 009 initrd x").starts_with("use the command like this"));
}

#[test]
fn the_commands_have_responses() {
    let bench = bench("commands");
    for (command, response) in [
        ("cpu", "CPU 00 is selected"),
        ("qproc", "CPU 00 S/370 stopped, 0 instructions"),
        ("archlvl", "ARCHLVL S/370"),
        ("loadparm", "LOADPARM has its usual value"),
        ("numcpu 2", ""),
        ("numcpu", "NUMCPU 2"),
        ("cpu 1", ""),
        ("cpu", "CPU 01 is selected"),
        ("cpu 0 cpu", "CPU 00 is selected"),
        ("pr", "prefix 00000000"),
        ("ipending", "no interruption waits"),
        ("ext", "the interrupt key was pressed"),
        ("ipending", "the interrupt key"),
        ("sysreset clear", "the reset is complete"),
        ("ipending", "no interruption waits"),
        (
            "gpr 3 = 1234",
            "GR00=00000000 GR01=00000000 GR02=00000000 GR03=00001234\n\
             GR04=00000000 GR05=00000000 GR06=00000000 GR07=00000000\n\
             GR08=00000000 GR09=00000000 GR10=00000000 GR11=00000000\n\
             GR12=00000000 GR13=00000000 GR14=00000000 GR15=00000000",
        ),
        (
            "r 1FC=C1C2C3C4 C5",
            "000001FC C1C2C3C4                            |ABCD|\n\
                              00000200 C5                                  |E|",
        ),
        ("devlist prt", "0:000E PRT  1403   printer"),
        ("stop 00e", "device 0:000E stopped"),
        ("start 00e", "device 0:000E started"),
        ("detach 00e", ""),
        ("attach 00e 1403 @/new.txt", ""),
        ("defsym A b", ""),
        ("help pr", "pr \nShows the prefix register."),
    ] {
        let command = command.replace('@', bench.directory.to_str().unwrap());
        let text = bench.run(&command);
        if command.starts_with("devlist") {
            assert!(
                text.starts_with("0:000E PRT  1403   ") && text.contains("printer.txt"),
                "{text}"
            );
        } else {
            assert_eq!(text, response, "{command}");
        }
    }
    for (command, error) in [
        ("nonsense 1", "the command \"nonsense\" does not exist"),
        ("gpr 16=1", "use the command like this: gpr [register=value]"),
        ("cpu 7", "CPU 07 does not exist"),
        ("devinit 123", "device 0:0123 does not exist"),
        ("attach 00c 3505", "device 0:000C is not available: device 0:000C exists already"),
        ("i 00g", "\"00g\" is not a device number, such as 0190"),
        ("start 009", "the device does not have this function"),
        ("mainsize x", "x: \"x\" is not a storage size, such as 16M"),
        ("r 200000", "the address 200000 is not in main storage"),
        ("=hello", "no console has this command prefix"),
        ("devlist dasd", "there is no such device"),
    ] {
        assert_eq!(bench.fail(command), error, "{command}");
    }
}

#[test]
fn a_running_cpu_prevents_some_changes() {
    let bench = bench("running");
    // BC 15,200
    bench.run("r 200=47F00200");
    bench.run("r 0=0008000000000200");
    assert_eq!(bench.run("restart"), "CPU 00 restarts");
    while !bench.run("qproc").contains("started") {}
    assert_eq!(bench.fail("mainsize 2"), "all CPUs must be stopped");
    assert_eq!(bench.fail("start"), "CPU 00 is not stopped");
    assert_eq!(bench.fail("store"), "CPU 00 is not stopped");
    // The CPU continues after each command that needs the machine.
    let count = || bench.run("qproc").split_whitespace().nth(4).unwrap().parse::<u64>().unwrap();
    let first = count();
    while count() == first {}
    bench.run("stop");
    while bench.run("qproc").contains("started") {}
    bench.run("store");
    while bench.run("r 100.8") != "00000100 00080000 00000200                   |........|" {}
    bench.run("mainsize 2");
    assert!(bench.run("r 100000.1").contains("00100000 00"));
}

#[test]
fn a_medium_that_is_not_correct_does_not_remove_the_old_one() {
    let bench = bench("devinit");
    let error = bench.fail("devinit 00c missing.deck");
    assert!(error.contains("missing.deck"), "{error}");
    assert!(bench.run("devlist 00c").contains("program.deck"));
    bench.run("ipl 00c");
    bench.log.wait_for("HELLO");
}

#[test]
fn consoles_have_different_prefixes() {
    let config = b"0009 1052-C
0010 1052-C
0011 3215-C /
0012 3215-C x noprompt
";
    let bench = Bench::new("prefixes", &[("test.cnf", config)], 1);
    bench.log.wait_for("already uses the command prefix \"/\"");
    for line in ["/one", "`two"] {
        bench.run(line);
    }
    assert_eq!(bench.fail("=three"), "no console has this command prefix");
}

#[test]
fn a_program_can_do_commands_if_the_operator_permits_it() {
    let bench = bench("guest");
    // LA 1,300; LA 2,7; DIAG 1,2,8; LPSW 210
    bench.run("r 200=41100300 41200007 83120008 82000210");
    bench.run("r 210=000A000000000CCC");
    // The command is "msg hey".
    bench.run("r 300=94A28740 8885A8");
    bench.run("r 0=0008000000000200");
    bench.run("diag8cmd enable");
    bench.run("restart");
    bench.log.wait_for("hey");
    bench.log.wait_for("00000CCC");
    // This command needs the machine, and thus the CPU must not wait for it: "psw".
    bench.run("r 300=97A2A6");
    bench.run("r 204=41200003");
    bench.run("restart");
    bench.log.wait_for("PSW 000A0000 00000CCC");
}

#[test]
fn a_script_continues_after_an_error() {
    let script =
        b"# a comment\ncpuserial $(NUMBER)\nnonsense\npause 0.01\nmessage done\nscript @/test.rc\n";
    let config = b"NUMCPU 1\ndefsym NUMBER 654321\nscript @/test.rc\n";
    let bench = Bench::new("script", &[("test.cnf", config), ("test.rc", script)], 0);
    bench.log.wait_for("test.rc, line 3: the command \"nonsense\" does not exist");
    bench.log.wait_for("more than 10 scripts");
    assert_eq!(bench.run("cpuserial"), "CPUSERIAL 654321");
}

#[test]
fn the_end_writes_all_data() {
    let bench = bench("end");
    bench.run("quit");
    assert_eq!(bench.log.0.lock().unwrap().last(), Some(&Event::Ended));
    assert_eq!(bench.fail("psw"), "the system ended");
}

#[test]
fn the_automatic_operator_answers_messages() {
    let bench = bench("automatic");
    bench.run("hao tgt ^HE(L+)O$");
    bench.run("hao cmd message  two  spaces $1");
    bench.run("hao tgt HHC00809I");
    assert_eq!(bench.run("hao cmd psw"), "this is rule 01");
    assert!(bench.run("hao list").ends_with("01 HHC00809I -> psw"));
    bench.run("ipl 00c");
    bench.log.wait_for("two  spaces LL");
    bench.log.wait_for("PSW 000A0000 00000AAA");
    assert_eq!(bench.fail("hao del 9"), "rule 9 does not exist");
}

#[test]
fn two_systems_share_a_disk() {
    // The port is free after this statement.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let config = format!("0190 3390 127.0.0.1:{port}:0123\n0191 3390 127.0.0.1:{port}:0124\n");
    let other = Bench::new("share-client", &[("test.cnf", config.as_bytes())], 0);
    other.log.wait_for("device 0:0190 waits: the disk");
    assert_eq!(
        other.fail("attach 190 1403"),
        "device 0:0190 is not available: device 0:0190 exists already"
    );

    let owner = bench("share-owner");
    let path = owner.directory.join("disk");
    let disk_type = DiskType::with_cylinders(0x3390, 2).unwrap();
    NewDisk { cylinders: 2, ..NewDisk::new(disk_type, "TEST01") }.create(&path).unwrap();
    owner.run(&format!("attach 123 3390 {}", path.display()));
    owner.run(&format!("shrdport 127.0.0.1:{port}"));
    assert_eq!(owner.run("shrdport"), format!("SHRDPORT 127.0.0.1:{port}"));
    other.log.wait_for("device 0:0190 is available now");
    assert!(other.run("devlist dasd").contains("[2 cyls]"));
    // The second device waits until the operator removes it.
    other.run("detach 191");
    assert_eq!(other.fail("detach 191"), "device 0:0191 does not exist");

    // A new server has a different address.
    owner.run("shrdport 127.0.0.1:0");
    assert!(other.emulator.reinitialize("190".parse().unwrap(), None).is_err());
    other.run("quit");
}
