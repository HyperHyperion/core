// SPDX-License-Identifier: QPL-1.0
// CGIBIN.C     (C) Copyright Jan Jaeger, 2002-2012
// Translated to Rust from cgibin.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The pages with the state of the machine. Their names and their members agree with those of
//! Hyperion.

use std::sync::PoisonError;
use std::time::{Duration, Instant};

use hh_system::{CpuInfo, Emulator, Event, HasEnded, Listener, Registers};
use serde_json::{Map, Value, json};

use super::Site;
use super::request::{Request, Response};

/// A page.
struct Page {
    /// The path after `/cgi-bin/`.
    path: &'static str,
    function: fn(&Site, &Request) -> Result<Response, Failure>,
}

/// The reason why there is no page.
enum Failure {
    /// A value in the request is not correct.
    Incorrect(String),
    /// A page of a different site possibly caused the request.
    Forbidden,
    /// The system cannot do the function.
    NotDone(String),
}

impl From<HasEnded> for Failure {
    fn from(error: HasEnded) -> Self {
        Self::NotDone(error.to_string())
    }
}

/// The architectures, in the sequence of their numbers.
const MODES: [&str; 3] = ["S/370", "ESA/390", "z/Arch"];

/// The name of the page that lists the others.
const INDEX: &str = "api/v1";

/// The pages.
const PAGES: &[Page] = &[
    Page { path: INDEX, function: index },
    Page { path: "api/v1/version", function: version },
    Page { path: "api/v1/cpus", function: cpus },
    Page { path: "api/v1/psw", function: psw },
    Page { path: "api/v1/rates", function: rates },
    Page { path: "api/v1/devices", function: devices },
    Page { path: "api/v1/storage", function: storage },
    Page { path: "api/v1/syslog", function: log },
    Page { path: "tasks/cmd", function: command },
    Page { path: "xml/rates", function: xml_rates },
];

/// Makes a page.
///
/// - `site`: the data for all requests.
/// - `name`: the path after `/cgi-bin/`.
/// - `request`: the request.
pub fn answer(site: &Site, name: &str, request: &Request) -> Response {
    let Some(page) = PAGES.iter().find(|page| page.path == name) else {
        return Response::error(404, "The page does not exist");
    };
    (page.function)(site, request).unwrap_or_else(|failure| match failure {
        Failure::Incorrect(reason) => Response::error(400, &reason),
        Failure::Forbidden => Response::error(403, "Use POST for a command"),
        Failure::NotDone(reason) => Response::error(500, &reason),
    })
}

/// Makes a response with JSON.
///
/// - `value`: the contents.
fn answer_json(value: &Value) -> Result<Response, Failure> {
    Ok(Response::new("application/json", value.to_string()))
}

/// Lists the pages with JSON.
fn index(_: &Site, _: &Request) -> Result<Response, Failure> {
    let names = PAGES.iter().filter_map(|page| page.path.strip_prefix("api/v1/"));
    answer_json(&json!({
        "desc": "The names of the pages in /cgi-bin/api/v1/",
        "APIs": names.collect::<Vec<_>>(),
    }))
}

/// Describes the program.
fn version(_: &Site, _: &Request) -> Result<Response, Failure> {
    answer_json(&json!({
        "program": "HyperHyperion",
        "hercules_version": env!("CARGO_PKG_VERSION"),
        "modes": MODES,
    }))
}

/// Writes a PSW in hexadecimal digits.
///
/// - `psw`: the PSW in its storage format.
fn hexadecimal(psw: &[u8]) -> String {
    psw.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// Describes the CPUs and their registers.
fn cpus(site: &Site, _: &Request) -> Result<Response, Failure> {
    let describe = |info: CpuInfo| {
        let registers = site.emulator.registers(info.address)?;
        let registers = registers.map_err(|error| Failure::NotDone(error.to_string()))?;
        let Registers { are_long, general, control, access, .. } = registers;
        let digits = if are_long { 16 } else { 8 };
        let list = |name: &str, values: [u64; 16], digits: usize| -> Map<String, Value> {
            let mask = if digits == 8 { u64::from(u32::MAX) } else { u64::MAX };
            let text = |value| format!("{:0digits$X}", value & mask);
            (0..16).map(|index| (format!("{name}{index}"), text(values[index]).into())).collect()
        };
        Ok(json!({
            "cpuid": format!("CPU{:04}", info.address),
            "online": true,
            "started": info.is_operating,
            "mode": info.architecture,
            "PSW": hexadecimal(&info.psw),
            "general_registers": list("GR", general, digits),
            "control_registers": list("CR", control, digits),
            "access_registers": list("AR", access.map(u64::from), 8),
        }))
    };
    let cpus =
        site.emulator.cpus()?.into_iter().map(describe).collect::<Result<Vec<_>, Failure>>()?;
    answer_json(&json!({ "cpus": cpus }))
}

/// Returns the PSW of the CPU that the operator selected.
fn psw(site: &Site, _: &Request) -> Result<Response, Failure> {
    let target = site.emulator.target();
    let cpu = site.emulator.cpus()?.into_iter().find(|cpu| cpu.address == target);
    let cpu = cpu.ok_or_else(|| Failure::NotDone(format!("there is no CPU {target:02X}")))?;
    let (first, rest) = cpu.psw.split_at(4);
    let (second, address) = rest.split_at(4);
    let words = [first, second, address].map(hexadecimal).join(" ");
    answer_json(&json!({ "psw": words.trim_end() }))
}

/// The number of instructions and of channel programs in one second.
pub struct Rates {
    time: Instant,
    instructions: u64,
    programs: u64,
    /// The last result.
    instruction_rate: u64,
    program_rate: u64,
}

impl Rates {
    /// Starts to measure.
    ///
    /// - `emulator`: the system.
    pub fn new(emulator: &Emulator) -> Self {
        Self {
            time: Instant::now(),
            instructions: count_instructions(emulator).unwrap_or(0),
            programs: emulator.channel_programs(),
            instruction_rate: 0,
            program_rate: 0,
        }
    }

    /// Calculates the rates since the last time. The function does not do this again in the same
    /// second, because the CPUs stop for it.
    ///
    /// - `emulator`: the system.
    fn measure(&mut self, emulator: &Emulator) -> Result<(u64, u64), HasEnded> {
        const INTERVAL: Duration = Duration::from_secs(1);
        let elapsed = self.time.elapsed();
        if elapsed >= INTERVAL {
            let (instructions, programs) =
                (count_instructions(emulator)?, emulator.channel_programs());
            let rate = |new: u64, old: u64| {
                (new.saturating_sub(old) as f64 / elapsed.as_secs_f64()).round() as u64
            };
            self.instruction_rate = rate(instructions, self.instructions);
            self.program_rate = rate(programs, self.programs);
            (self.time, self.instructions, self.programs) =
                (Instant::now(), instructions, programs);
        }
        Ok((self.instruction_rate, self.program_rate))
    }
}

/// Returns the number of instructions of all CPUs.
///
/// - `emulator`: the system.
fn count_instructions(emulator: &Emulator) -> Result<u64, HasEnded> {
    Ok(emulator.cpus()?.iter().map(|cpu| cpu.instructions).sum())
}

/// Returns the rates of the system.
///
/// - `site`: the data for all requests.
fn measure(site: &Site) -> Result<(u64, u64), HasEnded> {
    site.rates.lock().unwrap_or_else(PoisonError::into_inner).measure(&site.emulator)
}

/// Shows the number of instructions and of channel programs in one second.
fn rates(site: &Site, _: &Request) -> Result<Response, Failure> {
    let (instructions, programs) = measure(site)?;
    answer_json(&json!({ "mipsrate": instructions, "siosrate": programs }))
}

/// Shows the architecture and the same as [`rates`], in XML.
fn xml_rates(site: &Site, _: &Request) -> Result<Response, Failure> {
    let (instructions, programs) = measure(site)?;
    let mode = site.emulator.cpus()?.first().map_or("", |cpu| cpu.architecture);
    let mode = MODES.iter().position(|known| *known == mode).unwrap_or_default();
    let text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<hercules>\n\t<arch>{mode}</arch>\n\t<mips>{:.2}</mips>\n\
         \t<siosrate>{programs}</siosrate>\n</hercules>\n",
        instructions as f64 / 1e6
    );
    Ok(Response::new("text/xml", text))
}

/// Lists the devices.
fn devices(site: &Site, _: &Request) -> Result<Response, Failure> {
    let devices = site.emulator.devices().into_iter().map(|info| {
        json!({
            "devnum": format!("{:04X}", info.address.number),
            "set": info.address.set,
            "devclass": info.class.to_string(),
            "devtype": info.device_type,
            "status": if info.is_enabled { "enabled" } else { "" },
            "assignment": info.description,
        })
    });
    answer_json(&json!({ "devices": devices.collect::<Vec<_>>() }))
}

/// Shows main storage at an absolute address.
fn storage(site: &Site, request: &Request) -> Result<Response, Failure> {
    /// The largest number of words in one response.
    const MOST: u64 = 16 << 10;
    const WORD: u64 = 4;
    let number = |name: &str, usual: u64, radix: u32| {
        request.variable(name).map_or(Ok(usual), |text| {
            u64::from_str_radix(text.trim_start_matches("0x"), radix)
                .map_err(|_| Failure::Incorrect(format!("The value of {name} is not correct")))
        })
    };
    let (address, words) = (number("address", 0, 16)?, number("fullwords", 32, 10)?);
    if words > MOST {
        return Err(Failure::Incorrect(format!("The largest number of fullwords is {MOST}")));
    }
    let (size, data) = site.emulator.with_machine(move |machine| {
        let storage = machine.storage();
        let mut data = vec![0; (words * WORD) as usize];
        let result = storage.read(address, &mut data);
        (storage.size(), result.is_ok().then_some(data))
    })?;
    let data =
        data.ok_or_else(|| Failure::Incorrect("The address is not in main storage".to_owned()))?;
    answer_json(&json!({
        "address": format!("{address:08X}"),
        "fullwords": words.to_string(),
        "mainsize": size,
        "storage": hexadecimal(&data),
    }))
}

/// Does a command, and gives its response to all operators.
///
/// - `site`: the data for all requests.
/// - `request`: the request.
/// - `line`: the command.
fn run(site: &Site, request: &Request, line: &str) -> Result<String, Failure> {
    if !request.can_change() {
        return Err(Failure::Forbidden);
    }
    let (text, event) = match site.emulator.command(line) {
        Ok(lines) => {
            let text = lines.join("\n");
            (text.clone(), Event::Message(text))
        }
        Err(error) => (error.to_string(), Event::Error(error.to_string())),
    };
    if !text.is_empty() {
        site.log.event(event);
    }
    Ok(text)
}

/// Shows the last messages. Before this, it does a command if the request contains one.
fn log(site: &Site, request: &Request) -> Result<Response, Failure> {
    /// The usual number of lines.
    const USUAL: usize = 22;
    let command = request.variable("command").unwrap_or_default();
    if !command.trim().is_empty() {
        run(site, request, command)?;
    }
    let count = request.variable("msgcount").map_or(Ok(USUAL), str::parse);
    let count =
        count.map_err(|_| Failure::Incorrect("The value of msgcount is not correct".to_owned()))?;
    answer_json(&json!({
        "command": command,
        "msgcount": count,
        "syslog": site.log.last_lines(count),
    }))
}

/// Does a command, and shows only its response.
fn command(site: &Site, request: &Request) -> Result<Response, Failure> {
    let line = request.variable("cmd").filter(|line| !line.trim().is_empty());
    let line = line.ok_or_else(|| Failure::Incorrect("The value cmd is missing".to_owned()))?;
    let text =
        run(site, request, line)?.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    Ok(Response::new("text/html; charset=utf-8", format!("<PRE>\n{text}\n</PRE>\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_contains_all_pages() {
        let document = include_str!("../../../../docs/WEB.md");
        for page in PAGES {
            assert!(document.contains(&format!("\n| `{}` |", page.path)), "{}", page.path);
        }
    }
}
