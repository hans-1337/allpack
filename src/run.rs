// SPDX-License-Identifier: GPL-3.0-only

//! Starts other programs: quietly, to read what they say, or in the terminal,
//! so that they can ask the user something.

use std::{
    env,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

/// Where a program is, if it is installed.
pub fn find(program: &str) -> Option<PathBuf> {
    let folders = env::var_os("PATH").unwrap_or_default();
    // Some systems hide these from normal users.
    let more = ["/usr/sbin", "/sbin", "/usr/bin", "/bin"].map(PathBuf::from);
    env::split_paths(&folders)
        .chain(more)
        .map(|folder| folder.join(program))
        .find(|path| {
            path.metadata()
                .is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
        })
}

pub fn has(program: &str) -> bool {
    find(program).is_some()
}

pub struct Said {
    pub text: String,
    pub code: i32,
}

/// Reads what a program says. It gets no input, and speaks English.
pub fn ask(program: &str, args: &[&str]) -> Result<Said> {
    ask_for(program, args, Duration::from_secs(60))
}

fn ask_for(program: &str, args: &[&str], most: Duration) -> Result<Said> {
    let path = find(program).with_context(|| format!("{program} is not installed"))?;
    let mut child = Command::new(path)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .env("LANGUAGE", "C")
        // Some fit their tables into the terminal, which would cut texts off.
        .env("COLUMNS", "400")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Both in threads, as a full pipe would make the program wait forever.
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let said = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let problems = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > most {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{program} took too long");
        }
        thread::sleep(Duration::from_millis(4));
    };
    let text = said.join().unwrap_or_default();
    let code = status.code().unwrap_or(-1);
    // Many say "nothing found" with an error code, but without a text about it.
    if code != 0 && text.trim().is_empty() {
        let problems = problems.join().unwrap_or_default();
        let last = problems
            .lines()
            .map(str::trim)
            .find(|line| is_problem(line));
        if let Some(line) = last {
            bail!("{program}: {line}");
        }
    }
    Ok(Said { text, code })
}

/// "error: ..." is one, and "No matches found." isn't.
fn is_problem(line: &str) -> bool {
    let line = line.to_lowercase();
    let nothing = [
        "no match",
        "not found",
        "no package",
        "nothing",
        "no apps",
        "no formulae",
    ];
    !line.is_empty()
        && !nothing.iter().any(|text| line.contains(text))
        && !line.starts_with("warning")
}

/// One command that changes something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub root: bool,
    pub program: String,
    pub args: Vec<String>,
}

impl Step {
    pub fn new(root: bool, program: &str, args: &[&str]) -> Self {
        Step {
            root,
            program: program.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
        }
    }

    pub fn and(mut self, args: impl IntoIterator<Item = String>) -> Self {
        self.args.extend(args);
        self
    }

    /// With what makes it run as root, if that is needed.
    fn words(&self) -> Result<Vec<String>> {
        let mut words = Vec::new();
        if self.root && !is_root() {
            let Some(tool) = ["sudo", "doas", "run0", "pkexec"]
                .into_iter()
                .find(|tool| has(tool))
            else {
                bail!("This needs root rights. Install sudo or doas, or run it as root.");
            };
            words.push(tool.to_string());
        }
        words.push(self.program.clone());
        words.extend(self.args.iter().cloned());
        Ok(words)
    }

    /// As one would type it.
    pub fn text(&self) -> String {
        let words = self.words().unwrap_or_else(|_| {
            let program = std::iter::once(self.program.clone());
            program.chain(self.args.iter().cloned()).collect()
        });
        words.join(" ")
    }

    /// Runs it in this terminal, where it can ask questions.
    pub fn run(&self) -> Result<()> {
        let words = self.words()?;
        let path = find(&words[0]).with_context(|| format!("{} is not installed", words[0]))?;
        let status = Command::new(path).args(&words[1..]).status()?;
        if !status.success() {
            bail!("{} ({status})", self.text());
        }
        Ok(())
    }
}

pub fn is_root() -> bool {
    // The owner of our own process, without asking the C library.
    std::fs::metadata("/proc/self")
        .is_ok_and(|about| std::os::unix::fs::MetadataExt::uid(&about) == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking() {
        let said = ask("sh", &["-c", "echo $LC_ALL; exit 3"]).unwrap();
        assert_eq!((said.text.as_str(), said.code), ("C.UTF-8\n", 3));
        assert!(ask("sh", &["-c", "echo 'cannot reach server' >&2; exit 1"]).is_err());
        assert!(ask("sh", &["-c", "echo 'No matches found.' >&2; exit 1"]).is_ok());
        assert!(ask("does-not-exist", &[]).is_err());
        let late = ask_for("sleep", &["5"], Duration::from_millis(50));
        assert!(late.err().unwrap().to_string().contains("too long"));
        // More than fits into a pipe.
        let long = ask(
            "sh",
            &["-c", "yes | head -c 300000; yes | head -c 300000 >&2"],
        )
        .unwrap();
        assert_eq!(long.text.len(), 300_000);
    }
}
