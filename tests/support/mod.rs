#![allow(dead_code, reason = "every test crate compiles this module and uses only part of it")]

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const LONGEST_RUN: Duration = Duration::from_secs(60);

pub(crate) struct Project {
    pub(crate) root: PathBuf,
    home: Option<PathBuf>,
    siblings: RefCell<Vec<PathBuf>>,
}

impl Project {
    pub(crate) fn temporary(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("regula-{}-{name}-{}", env!("CARGO_CRATE_NAME"), std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root, home: None, siblings: RefCell::new(Vec::new()) }
    }

    pub(crate) fn sibling(&self, label: &str) -> PathBuf {
        let mut name = self.root.file_name().unwrap().to_os_string();
        name.push(format!(".{label}"));
        let path = self.root.with_file_name(name);
        let mut siblings = self.siblings.borrow_mut();
        if !siblings.contains(&path) {
            let _ = std::fs::remove_dir_all(&path);
            siblings.push(path.clone());
        }
        path
    }

    pub(crate) fn with_home(mut self) -> Self {
        self.home = Some(self.sibling("home"));
        self
    }

    pub(crate) fn home(&self) -> PathBuf {
        self.home.clone().unwrap_or_else(|| self.sibling("home"))
    }

    pub(crate) fn write(&self, path: &str, text: &str) {
        write_file(&self.root.join(path), text.as_bytes());
    }

    pub(crate) fn write_bytes(&self, path: &str, bytes: &[u8]) {
        write_file(&self.root.join(path), bytes);
    }

    pub(crate) fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root.join(path)).unwrap()
    }

    pub(crate) fn read_bytes(&self, path: &str) -> Vec<u8> {
        std::fs::read(self.root.join(path)).unwrap()
    }

    pub(crate) fn regula(&self) -> Command {
        let mut command = isolated(Command::new(env!("CARGO_BIN_EXE_regula")));
        command.current_dir(&self.root);
        if let Some(home) = &self.home {
            command.env("HOME", home);
        }
        command
    }

    pub(crate) fn run(&self, arguments: &[&str]) -> Output {
        let mut command = self.regula();
        command.args(arguments);
        finish(&mut command, arguments, None)
    }

    pub(crate) fn run_with_input(&self, arguments: &[&str], input: &str) -> Output {
        self.run_with_bytes(arguments, input.as_bytes())
    }

    pub(crate) fn run_with_bytes(&self, arguments: &[&str], input: &[u8]) -> Output {
        let mut command = self.regula();
        command.args(arguments);
        finish(&mut command, arguments, Some(input))
    }

    pub(crate) fn git_output(&self, arguments: &[&str]) -> Output {
        isolated(Command::new("git"))
            .args(["-c", "user.name=regula", "-c", "user.email=regula@example.invalid"])
            .args(arguments)
            .current_dir(&self.root)
            .output()
            .unwrap()
    }

    pub(crate) fn git(&self, arguments: &[&str]) {
        let output = self.git_output(arguments);
        assert!(output.status.success(), "git {arguments:?}: {}", stderr(&output));
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept the fixture of the failed test at {}", self.root.display());
            return;
        }
        let _ = std::fs::remove_dir_all(&self.root);
        for sibling in self.siblings.get_mut().iter() {
            let _ = std::fs::remove_dir_all(sibling);
        }
    }
}

// Permissions do not bind root, so the tests that rely on them pass without running.
pub(crate) fn running_as_root() -> bool {
    Command::new("id").arg("-u").output().is_ok_and(|output| output.stdout == b"0\n")
}

pub(crate) fn write_file(path: &Path, contents: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

// A test started from a git hook inherits variables that would point the fixture's git at the outer repository.
pub(crate) fn isolated(mut command: Command) -> Command {
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    command
}

pub(crate) fn finish(command: &mut Command, arguments: &[&str], input: Option<&[u8]>) -> Output {
    let piped = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    let mut child: Child = command.stdin(piped).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let id = child.id();
    let (done, finished) = mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        let late = finished.recv_timeout(LONGEST_RUN).is_err();
        if late {
            let _ = Command::new("kill").args(["-9", &id.to_string()]).status();
        }
        late
    });
    // Writing on another thread lets the child fill its output pipes while the input is still going in.
    let writer = input.map(<[u8]>::to_vec).zip(child.stdin.take()).map(|(input, mut stdin)| {
        std::thread::spawn(move || {
            if let Err(error) = stdin.write_all(&input) {
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
            }
        })
    });
    let mut output = child.wait_with_output().unwrap();
    output.stderr = without_pending_notice(&output.stderr);
    if let Some(writer) = writer {
        writer.join().unwrap();
    }
    let _ = done.send(());
    assert!(!watchdog.join().unwrap(), "{arguments:?} still running after {LONGEST_RUN:?}");
    output
}

pub(crate) fn without_pending_notice(stderr: &[u8]) -> Vec<u8> {
    stderr
        .split_inclusive(|&byte| byte == b'\n')
        .filter(|line| !line.starts_with(b"regula: pending norms are off until"))
        .flatten()
        .copied()
        .collect()
}

pub(crate) fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub(crate) fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
