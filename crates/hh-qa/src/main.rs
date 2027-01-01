// SPDX-License-Identifier: QPL-1.0

//! The command that runs the test scripts of Hyperion.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, io, thread};

use hh_qa::runner::{Outcome, run_file};

/// The text that the command shows if its arguments are not correct.
const USAGE: &str = "usage: hh-qa [--all] [--expect FILE] DIRECTORY [NAME]...

Runs the Hyperion test scripts in DIRECTORY, or only the scripts NAME.
With --all, the command shows all failures of each script.
With --expect, only the scripts in FILE must pass.";

/// The arguments of the command.
struct Arguments {
    /// Show all failures of each script, and not only the first ones.
    shows_all: bool,
    /// A file with the names of the scripts that must pass.
    expect: Option<PathBuf>,
    /// The directory that contains the scripts.
    directory: PathBuf,
    /// The scripts to run. If it is empty, the command runs all scripts.
    names: Vec<String>,
}

impl Arguments {
    /// Reads the arguments. Returns `None` if they are not correct.
    ///
    /// - `arguments`: the arguments, without the name of the command.
    fn parse(arguments: impl Iterator<Item = String>) -> Option<Self> {
        let mut arguments = arguments.peekable();
        let shows_all = arguments.next_if(|argument| argument == "--all").is_some();
        let expect = match arguments.next_if(|argument| argument == "--expect") {
            Some(_) => Some(arguments.next()?.into()),
            None => None,
        };
        let directory = arguments.next_if(|argument| !argument.starts_with('-'))?.into();
        Some(Self { shows_all, expect, directory, names: arguments.collect() })
    }
}

/// Reads a list of names, one on each line. It ignores comments that start with
/// `#`.
///
/// - `file`: the file.
fn read_names(file: &Path) -> io::Result<BTreeSet<String>> {
    let text = fs::read_to_string(file)?;
    let names = text.lines().map(|line| line.split('#').next().unwrap_or_default().trim());
    Ok(names.filter(|name| !name.is_empty()).map(str::to_owned).collect())
}

/// Returns the names of all scripts in a directory, in sequence.
///
/// - `directory`: the directory.
fn find_scripts(directory: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "tst") {
            names.extend(path.file_stem().map(|name| name.to_string_lossy().into_owned()));
        }
    }
    names.sort();
    Ok(names)
}

/// Runs scripts on all host CPUs. The results are in the sequence of the names.
///
/// - `directory`: the directory that contains the scripts.
/// - `names`: the scripts.
fn run_scripts(directory: &Path, names: &[String]) -> Vec<Outcome> {
    let next = AtomicUsize::new(0);
    let worker = || {
        let mut results = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(name) = names.get(index) else { return results };
            results.push((index, run_file(&directory.join(format!("{name}.tst")))));
        }
    };
    let workers = thread::available_parallelism().map_or(1, usize::from).min(names.len());
    let mut results: Vec<(usize, Outcome)> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(worker)).collect();
        handles.into_iter().flat_map(|handle| handle.join().expect("no worker panics")).collect()
    });
    results.sort_by_key(|&(index, _)| index);
    results.into_iter().map(|(_, outcome)| outcome).collect()
}

/// Runs the scripts and prints the results. Returns true if all scripts that
/// must pass did pass.
///
/// - `arguments`: the arguments of the command.
fn run(arguments: Arguments) -> io::Result<bool> {
    let Arguments { shows_all, expect, directory, mut names } = arguments;
    let all = names.is_empty();
    if all {
        names = find_scripts(&directory)?;
    }
    let mut expected = match expect {
        Some(file) => read_names(&file)?,
        None => names.iter().cloned().collect(),
    };
    if !all {
        expected.retain(|name| names.contains(name));
    }
    let outcomes = run_scripts(&directory, &names);

    let mut passed = BTreeSet::new();
    for (name, outcome) in names.iter().zip(outcomes) {
        match outcome {
            Outcome::Passed => {
                println!("PASS         {name}");
                passed.insert(name.clone());
            }
            Outcome::Unsupported { line, reason } => {
                println!("UNSUPPORTED  {name}, line {line}: {reason}");
            }
            Outcome::Failed(verdict) => {
                println!("FAIL         {name}");
                if verdict.completed == 0 {
                    println!("    the script did not complete a test case");
                }
                // One error can cause many failures. The first ones are sufficient.
                let limit = if shows_all { usize::MAX } else { 5 };
                for failure in verdict.failures.iter().take(limit) {
                    println!("    {failure}");
                }
            }
        }
    }
    println!("\n{} of {} scripts passed.", passed.len(), names.len());

    let missing: Vec<_> = expected.difference(&passed).collect();
    let new: Vec<_> = passed.difference(&expected).collect();
    if !missing.is_empty() {
        println!("These scripts must pass, but did not: {missing:?}");
    }
    if !new.is_empty() {
        println!("These scripts pass, but are not in the list: {new:?}");
    }
    Ok(missing.is_empty() && new.is_empty())
}

/// Starts the command.
fn main() -> ExitCode {
    let Some(arguments) = Arguments::parse(env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(arguments) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("hh-qa: {error}");
            ExitCode::from(2)
        }
    }
}
