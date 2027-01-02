// SPDX-License-Identifier: QPL-1.0

//! Tests of the configuration files.

use std::path::{Path, PathBuf};

use hh_machine::Architecture;
use hh_system::Symbols;
use hh_system::config::{Action, Format, MachineConfig, Note, StorageSize};

/// The same machine in the format of Hyperion.
const HYPERION: &str = "
# A small machine
CPUSERIAL 002623
CPUMODEL  3090     # a comment
ARCHLVL   z/Arch
NUMCPU    2
MAINSIZE  4G
LOADPARM  0120....
CNSLPORT  3270
MSGLEVEL  VERBOSE # all messages

000C    3505  cards/job.txt ascii
0120    3390  'dasd/linux disk.cckd'
0200.4  3270
ipl 120
";

/// The same machine in TOML.
const TOML: &str = r#"
commands = ["MSGLEVEL VERBOSE"]
start_commands = ["ipl 120"]

[machine]
architecture = "z/Arch"
cpus = 2
main_storage = "4G"
serial = "002623"
model = "3090"
load_parameter = "0120...."

[console]
port = 3270

[[device]]
number = "000C"
type = "3505"
args = ["cards/job.txt", "ascii"]

[[device]]
number = "0120"
type = "3390"
args = ["dasd/linux disk.cckd"]

[[device]]
number = "0200"
count = 4
type = "3270"
"#;

/// The same machine in YAML.
const YAML: &str = r#"
commands: ["MSGLEVEL VERBOSE"]
start_commands: [ipl 120]
machine:
  architecture: z/Arch
  cpus: 2
  main_storage: 4G
  serial: "002623"
  model: "3090"
  load_parameter: "0120...."
console:
  port: 3270
device:
  - { number: "000C", type: "3505", args: [cards/job.txt, ascii] }
  - { number: "0120", type: "3390", args: [dasd/linux disk.cckd] }
  - { number: "0200", count: 4, type: "3270" }
"#;

/// The same machine in JSON.
const JSON: &str = r#"{
  "commands": ["MSGLEVEL VERBOSE"],
  "start_commands": ["ipl 120"],
  "machine": {
    "architecture": "z/Arch", "cpus": 2, "main_storage": "4G", "serial": "002623",
    "model": "3090", "load_parameter": "0120...."
  },
  "console": { "port": 3270 },
  "device": [
    { "number": "000C", "type": "3505", "args": ["cards/job.txt", "ascii"] },
    { "number": "0120", "type": "3390", "args": ["dasd/linux disk.cckd"] },
    { "number": "0200", "count": 4, "type": "3270" }
  ]
}"#;

/// A directory for one test. The value removes the directory when the test ends.
struct TestDirectory(PathBuf);

impl TestDirectory {
    /// Makes a directory.
    ///
    /// - `name`: a name that no other test uses.
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-config-{name}-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// Writes a file, and returns its name.
    ///
    /// - `name`: the name of the file.
    /// - `text`: the contents.
    fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Reads a configuration.
    ///
    /// - `name`: the name of the file.
    /// - `text`: the contents.
    fn load(&self, name: &str, text: impl AsRef<[u8]>) -> (MachineConfig, Vec<Note>) {
        MachineConfig::load(&self.file(name, text), &Symbols::new()).unwrap()
    }

    /// Reads a configuration with errors, and returns the message.
    ///
    /// - `name`: the name of the file.
    /// - `text`: the contents.
    fn error(&self, name: &str, text: &str) -> String {
        MachineConfig::load(&self.file(name, text), &Symbols::new()).unwrap_err().to_string()
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Returns the commands of a configuration, and the numbers of its devices.
///
/// - `config`: the configuration.
fn actions(config: &MachineConfig) -> Vec<String> {
    let text = |action: &Action| match action {
        Action::Command(command) => command.clone(),
        Action::Attach(device) => format!("attach {}", device.numbers),
    };
    config.steps.iter().map(|step| text(&step.action)).collect()
}

/// Removes the positions in the files, which are different in each format.
///
/// - `config`: the configuration.
fn without_places(mut config: MachineConfig) -> MachineConfig {
    config.steps.iter_mut().for_each(|step| step.place = Default::default());
    config
}

#[test]
fn all_formats_give_the_same_machine() {
    let directory = TestDirectory::new("formats");
    let files = [
        ("machine.cnf", HYPERION, Format::Hyperion),
        ("machine.toml", TOML, Format::Toml),
        ("machine.YML", YAML, Format::Yaml),
        ("machine.json", JSON, Format::Json),
    ];
    let expected = without_places(directory.load("expected.cnf", HYPERION).0);
    assert_eq!(expected.machine.architecture, Some(Architecture::ZArch));
    assert_eq!(expected.machine.main_storage, Some(StorageSize(4 << 30)));
    assert_eq!(expected.console.port, Some(3270));
    assert_eq!(
        actions(&expected),
        ["MSGLEVEL VERBOSE", "attach 000C", "attach 0120", "attach 0200-0203", "ipl 120"]
    );
    for (name, text, format) in files {
        assert_eq!(Format::of(Path::new(name)), format);
        let (config, notes) = directory.load(name, text);
        assert!(notes.is_empty());
        let config = without_places(config);
        assert_eq!(config, expected, "{name}");
        // The program can write each format and read it again.
        let (text, notes) = config.to_text(format);
        assert!(notes.is_empty());
        assert_eq!(without_places(directory.load(name, &text).0), expected, "{text}");
    }
}

#[test]
fn all_properties_stay_in_each_format() {
    let text = "ARCHMODE ESA/390\nCPUSERIAL 1\nCPUMODEL 9672\nCPUVERID 0a FORCE\nMAXCPU 4\n\
                NUMCPU 1\nMAINSIZE 128 UNLOCKED\nXPNDSIZE 1G\nMANUFACTURER ABC\nMODEL R1 R2\n\
                PLANT Z1\nLPARNUM 0A\nLPARNAME 'MY LPAR'\nLOADPARM \"A B\"\nCODEPAGE 819/1047\n\
                LEGACYSENSEID ON\nSYSEPOCH 1900 -28\nTZOFFSET -0530\nCNSLPORT localhost:3271\n\
                SHRDPORT 127.0.0.1:3991\n\
                HERCLOGO logo.txt\n1:0200-0203,0210 3270 \"a \\\" # b\n0300 3505 \"\"\n";
    let directory = TestDirectory::new("properties");
    let config = without_places(directory.load("a.cnf", text).0);
    assert_eq!(config.machine.always_has_version, Some(true));
    assert_eq!(config.clock.year_offset, Some(-28));
    assert_eq!(config.console.address.as_deref(), Some("localhost"));
    assert_eq!(config.sharing.port, Some(3991));
    for (name, format) in [
        ("b.cnf", Format::Hyperion),
        ("b.toml", Format::Toml),
        ("b.yaml", Format::Yaml),
        ("b.json", Format::Json),
    ] {
        let text = config.to_text(format).0;
        assert_eq!(without_places(directory.load(name, &text).0), config, "{text}");
    }
}

#[test]
fn the_server_for_the_disks_has_a_usual_port() {
    let mut config = MachineConfig::default();
    for (word, port) in [("start", 3990), ("4000", 4000), ("STOP", 0)] {
        config.set("shrdport", &[word]).unwrap().unwrap();
        assert_eq!(config.sharing.port, Some(port));
    }
    config.set("shrdport", &["x"]).unwrap().unwrap_err();
}

#[test]
fn a_file_can_give_the_address_of_the_schema() {
    let directory = TestDirectory::new("schema");
    let (config, _) =
        directory.load("a.json", r#"{ "$schema": "schema.json", "machine": { "cpus": 3 } }"#);
    assert_eq!(config.machine.cpus, Some(3));
}

#[test]
fn the_published_schema_agrees_with_the_program() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/config.schema.json");
    let published = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    assert!(
        published == MachineConfig::schema(),
        "write the schema again: cargo run -p hh-cli -- config schema > docs/config.schema.json"
    );
}

#[test]
fn a_file_can_include_others_and_use_symbols() {
    let directory = TestDirectory::new("include");
    let inner = directory.file("inner.cnf", "mainsize ${SIZE=16}\n0200.2 3390 d$(CUU).cckd\n");
    let text = format!(
        "* a loud comment\nDEFSYM SIZE 32\ninclude '{}'\nIGNORE include_errors\n\
         include {}/none\nPAUSE 1\n\x1Amainsize x",
        inner.display(),
        directory.0.display()
    );
    let (config, notes) = directory.load("outer.cnf", text);
    assert_eq!(config.machine.main_storage, Some(StorageSize(32 << 20)));
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].text, "* a loud comment");
    assert_eq!(actions(&config), ["attach 0200-0201", "PAUSE 1"]);
    assert_eq!((&config.steps[0].place.file, config.steps[0].place.line), (&inner, Some(2)));
    let Action::Attach(device) = &config.steps[0].action else { panic!("not a device") };
    let devices: Vec<_> = device.devices().collect();
    assert_eq!(devices[1], (0x201, vec!["d201.cckd".to_owned()]));

    let path = directory.0.join("loop.cnf");
    let error = directory.error("loop.cnf", &format!("include '{}'", path.display()));
    assert!(error.ends_with("line 1: more than 8 files include each other"), "{error}");
}

#[test]
fn an_old_file_starts_with_the_properties_of_the_cpu() {
    let directory = TestDirectory::new("old");
    let text = "002623 3090 16 0 3270 1 0120....\n0009 3215\n";
    // Some files are not in UTF-8.
    let (config, _) = directory.load("old.cnf", [text.as_bytes(), b"0120 3390 \xE9"].concat());
    assert_eq!(config.machine.cpus, Some(1));
    assert_eq!(config.machine.load_parameter.as_deref(), Some("0120...."));
    assert_eq!(actions(&config), ["attach 0009", "attach 0120"]);
    let Action::Attach(device) = &config.steps[1].action else { panic!("not a device") };
    assert_eq!(device.arguments, ["\u{E9}"]);
}

#[test]
fn a_hyperion_file_reports_all_errors() {
    let directory = TestDirectory::new("errors");
    let error = directory.error(
        "bad.cnf",
        "mainsize 16 # good\nmainsize 16X\nnumcpu\nnumcpu 1 2\n0200\n0200-0100 3390\nmodel abc\n",
    );
    let lines: Vec<_> = error.lines().map(|line| line.split_once(", ").unwrap().1).collect();
    assert_eq!(
        lines,
        [
            "line 2: mainsize: 16X: \"16X\" is not a storage size, such as 16M",
            "line 4: numcpu: the number of arguments is not correct",
            "line 5: the device type is not given",
            "line 6: the range 0200-0100 is not correct",
            "line 7: model: abc: \"abc\" is not a name with digits and up to 16 uppercase letters",
        ]
    );
}

#[test]
fn a_number_without_quotation_marks_is_not_a_device_number() {
    let directory = TestDirectory::new("quotes");
    for (name, text) in [
        ("a.yaml", "device:\n  - { number: 0200, type: \"3390\" }\n"),
        ("b.yaml", "device:\n  - { number: 00E0, type: \"3390\" }\n"),
        ("a.json", "{\"device\": [{\"number\": 200, \"type\": \"3390\"}]}"),
        ("a.toml", "[[device]]\nnumber = 200\ntype = \"3390\"\n"),
    ] {
        let error = directory.error(name, text);
        assert!(error.contains("text in quotation marks"), "{error}");
    }
}

#[test]
fn an_unknown_key_is_an_error() {
    let directory = TestDirectory::new("unknown");
    let error = directory.error("a.toml", "[machine]\nmain_size = \"4G\"\n");
    assert!(error.contains("main_size") && error.contains("main_storage"), "{error}");
    let error =
        directory.error("b.toml", "[[device]]\nnumber = \"02FF\"\ncount = 2\ntype = \"3390\"\n");
    assert!(error.contains("not on one channel"), "{error}");
}

#[test]
fn a_command_between_devices_moves_and_gives_a_message() {
    let directory = TestDirectory::new("order");
    let (config, _) = directory.load("a.cnf", "0009 3215\ndetach 9\n0009 1052\nuptime\n");
    let (text, notes) = config.to_text(Format::Toml);
    assert_eq!(notes.len(), 1, "{text}");
    assert!(notes[0].contains("detach 9"));
    let (config, _) = directory.load("a.toml", text);
    assert_eq!(actions(&config), ["detach 9", "attach 0009", "attach 0009", "uptime"]);
}
