use brockmann::{Input, InputSender};
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Start { id: String, path: String, check: bool },
    Diagnose { id: String, path: String, source: String },
    Stop,
}

impl Action {
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let kind = value.get("kind")?.as_str()?;
        if kind == "stop" {
            return Some(Self::Stop);
        }
        if kind == "diagnose" {
            let id = value.get("id")?.as_str()?;
            let path = value.get("path")?.as_str()?;
            let source = value.get("source")?.as_str()?;
            if id.is_empty() || id.len() > 128 || path.len() > 4096 {
                return None;
            }
            return Some(Self::Diagnose { id: id.into(), path: path.into(), source: source.into() });
        }
        let check = match kind {
            "run" => false,
            "check" => true,
            _ => return None,
        };
        let id = value.get("id")?.as_str()?;
        let path = value.get("path")?.as_str()?;
        if id.is_empty() || id.len() > 128 || path.len() > 4096 {
            return None;
        }
        Some(Self::Start { id: id.into(), path: path.into(), check })
    }
}

fn result(status: &str, message: Option<&str>) -> Value {
    json!({
        "status": status, "code": null, "stdout": "", "stderr": "",
        "truncated": false, "message": message,
    })
}

#[derive(Default)]
pub(crate) struct Runner {
    input: Option<InputSender>,
    #[cfg(target_os = "linux")]
    active: Option<linux::Active>,
}

impl Runner {
    pub(crate) fn connected(&mut self, input: InputSender) {
        self.input = Some(input);
    }

    pub(crate) fn apply(&mut self, action: Action, executable: Option<&str>) -> Option<(String, Value)> {
        match action {
            Action::Stop => {
                #[cfg(target_os = "linux")]
                if let Some(active) = &self.active {
                    active.cancel();
                }
                None
            }
            Action::Start { id, path, check } => self.start(id, path, check, None, executable),
            Action::Diagnose { id, path, source } => self.start(id, path, false, Some(source), executable),
        }
    }

    fn start(&mut self, id: String, path: String, check: bool, source: Option<String>, executable: Option<&str>) -> Option<(String, Value)> {
        let Some(executable) = executable else {
            return Some((id, result("error", Some("No trusted Ject executable configured"))));
        };
        if source.as_deref().is_some_and(|s| s.len() > 1024 * 1024 || s.contains('\0')) {
            return Some((id, result("error", Some("Check accepts source up to 1 MiB without NUL"))));
        }
        #[cfg(target_os = "linux")]
        {
            if self.active.is_some() {
                return Some((id, result("busy", Some("A Ject command is already running"))));
            }
            match linux::Active::start(id.clone(), executable.into(), path, check, source, self.input.clone()) {
                Ok(active) => { self.active = Some(active); None }
                Err(_) => Some((id, result("error", Some("Could not start the runner worker")))),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (path, check, source, executable);
            Some((id, result("error", Some("The Ject runner currently supports Linux only"))))
        }
    }

    pub(crate) fn poll(&mut self) -> Option<(String, Value)> {
        #[cfg(target_os = "linux")]
        {
            let value = self.active.as_ref()?.poll()?;
            let active = self.active.take()?;
            Some((active.id.clone(), value))
        }
        #[cfg(not(target_os = "linux"))]
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    mod lsp;
    use super::*;
    use std::{
        io::{self, Read},
        os::{fd::AsRawFd, unix::process::CommandExt},
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc},
        thread,
        time::{Duration, Instant},
    };

    const LIMIT: usize = 64 * 1024;
    const TIMEOUT: Duration = Duration::from_secs(10);

    pub(super) struct Active {
        pub(super) id: String,
        stop: Arc<AtomicBool>,
        receiver: mpsc::Receiver<Value>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl Active {
        pub(super) fn start(id: String, executable: String, path: String, check: bool, source: Option<String>, input: Option<InputSender>) -> io::Result<Self> {
            let stop = Arc::new(AtomicBool::new(false));
            let cancelled = Arc::clone(&stop);
            let (send, receiver) = mpsc::channel();
            let worker = thread::Builder::new().name("jgui-ject-runner".into()).spawn(move || {
                let outcome = match source {
                    Some(source) => lsp::check(&executable, &path, &source, &cancelled, TIMEOUT),
                    None => execute(&executable, &path, check, &cancelled, TIMEOUT),
                };
                let value = outcome.unwrap_or_else(|e| {
                    let status = match e.kind() {
                        io::ErrorKind::TimedOut => "timeout",
                        io::ErrorKind::Interrupted => "cancelled",
                        _ => "error",
                    };
                    result(status, Some(&e.to_string()))
                });
                let _ = send.send(value);
                if let Some(input) = input {
                    input.send(Input::Refresh);
                }
            })?;
            Ok(Self { id, stop, receiver, worker: Some(worker) })
        }

        pub(super) fn cancel(&self) {
            self.stop.store(true, Ordering::Relaxed);
        }

        pub(super) fn poll(&self) -> Option<Value> {
            match self.receiver.try_recv() {
                Ok(value) => Some(value),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(result("error", Some("Runner worker ended unexpectedly"))),
            }
        }
    }

    impl Drop for Active {
        fn drop(&mut self) {
            self.cancel();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    // The unreaped direct child's PID pins the process group ID. Never signal
    // it after wait() has returned and the ID can become reusable.
    struct Group(Option<Child>);
    impl Group {
        fn finish(&mut self) -> io::Result<std::process::ExitStatus> {
            let mut child = self.0.take().expect("live child");
            let pid = child.id() as libc::pid_t;
            // Group cancellation also covers ordinary descendants. A script
            // can start a separate session; this is not process containment.
            unsafe { libc::kill(-pid, libc::SIGKILL); }
            let _ = child.kill();
            child.wait()
        }

        fn exited(&self) -> io::Result<bool> {
            let pid = self.0.as_ref().expect("live child").id();
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // Observe the exit but leave the child unreaped until after the
            // process group has been cleaned up.
            let rc = unsafe {
                libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT)
            };
            if rc == 0 { Ok(unsafe { info.si_pid() } != 0) }
            else {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(e) }
            }
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            if self.0.is_some() {
                let _ = self.finish();
            }
        }
    }

    fn nonblocking(stream: &impl AsRawFd) -> io::Result<()> {
        let fd = stream.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[derive(Default)]
    struct Capture { bytes: Vec<u8>, truncated: bool }
    impl Capture {
        // A per-iteration budget keeps a continuously writing child from
        // starving stderr, cancellation, or the timeout clock.
        fn drain(&mut self, stream: &mut impl Read) -> io::Result<bool> {
            let mut buffer = [0; 8192];
            for _ in 0..16 {
                let count = match stream.read(&mut buffer) {
                    Ok(0) => return Ok(false),
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                let keep = count.min(LIMIT - self.bytes.len());
                self.bytes.extend_from_slice(&buffer[..keep]);
                self.truncated |= keep < count;
            }
            Ok(true)
        }
    }

    fn absolute_file(input: &str) -> io::Result<PathBuf> {
        let path = Path::new(input);
        if !path.is_absolute() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "An absolute file path is required"));
        }
        let path = path.canonicalize()?;
        if !path.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "A regular file is required"));
        }
        Ok(path)
    }

    fn execute(executable: &str, file: &str, check: bool, cancel: &AtomicBool, timeout: Duration) -> io::Result<Value> {
        let executable = absolute_file(executable)?;
        let file = absolute_file(file)?;
        if file.extension().and_then(|ext| ext.to_str()) != Some("ject") {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "A saved .ject file is required"));
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(result("cancelled", None));
        }

        let mut command = Command::new(executable);
        if check {
            command.arg("--check");
        }
        command.arg(&file)
            .current_dir(file.parent().expect("absolute file has parent"))
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .process_group(0);

        let child = command.spawn()?;
        let mut group = Group(Some(child));
        let child = group.0.as_mut().expect("live child");
        let mut stdout = child.stdout.take().expect("stdout pipe");
        let mut stderr = child.stderr.take().expect("stderr pipe");
        nonblocking(&stdout)?;
        nonblocking(&stderr)?;
        let (mut out, mut err) = (Capture::default(), Capture::default());
        let start = Instant::now();
        let reason = loop {
            let busy = out.drain(&mut stdout)? | err.drain(&mut stderr)?;
            if cancel.load(Ordering::Relaxed) { break "cancelled"; }
            if group.exited()? { break "finished"; }
            if start.elapsed() >= timeout { break "timeout"; }
            if !busy { thread::sleep(Duration::from_millis(8)); }
        };
        let exit = group.finish()?;
        // Never block waiting for EOF; a separate process may still hold a pipe.
        out.drain(&mut stdout)?;
        err.drain(&mut stderr)?;
        let status = match (reason, exit.success()) {
            ("finished", true) => "ok",
            ("finished", false) => "failed",
            _ => reason,
        };
        Ok(json!({
            "status": status, "code": if reason == "finished" { exit.code() } else { None },
            "stdout": String::from_utf8_lossy(&out.bytes),
            "stderr": String::from_utf8_lossy(&err.bytes),
            "truncated": out.truncated || err.truncated, "message": null,
        }))
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        struct Scratch(PathBuf);
        impl Scratch {
            fn new() -> Self {
                use std::sync::atomic::AtomicU32;
                static NEXT: AtomicU32 = AtomicU32::new(0);
                let path = std::env::temp_dir().join(format!(
                    "jgui-runner-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                std::fs::create_dir(&path).unwrap();
                Self(path)
            }
            fn source(&self, name: &str, body: &str) -> String {
                let path = self.0.join(name);
                std::fs::write(&path, body).unwrap();
                path.to_str().unwrap().into()
            }
        }
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }

        #[test]
        fn rejects_relative_files_and_executables() {
            let stop = AtomicBool::new(false);
            assert!(execute("ject", "/tmp/input.ject", false, &stop, TIMEOUT).is_err());
            assert!(execute("/bin/sh", "script.ject", false, &stop, TIMEOUT).is_err());
        }

        #[test]
        fn caps_both_streams_even_with_continuously_noisy_children() {
            let dir = Scratch::new();
            // The test shell substitutes for the CLI only to exercise both OS pipes.
            let file = dir.source("noisy.ject",
                "head -c 100000 /dev/zero; head -c 100000 /dev/zero >&2; exit 7");
            let value = execute("/bin/sh", &file, false, &AtomicBool::new(false), TIMEOUT).unwrap();
            assert_eq!(value["status"], "failed");
            assert_eq!(value["code"], 7);
            assert_eq!(value["stdout"].as_str().unwrap().len(), LIMIT);
            assert_eq!(value["stderr"].as_str().unwrap().len(), LIMIT);
            assert_eq!(value["truncated"], true);
        }

        #[test]
        fn timeout_cleans_up_group_and_does_not_wait_for_pipe_eof() {
            let dir = Scratch::new();
            let file = dir.source("timeout.ject", "sleep 30 & echo ready; wait");
            let start = Instant::now();
            let value = execute("/bin/sh", &file, false, &AtomicBool::new(false), Duration::from_millis(250)).unwrap();
            assert_eq!(value["status"], "timeout");
            assert_eq!(value["stdout"], "ready\n");
            assert!(start.elapsed() < Duration::from_secs(3));

            // Normal completion also releases pipes held open by children.
            let file = dir.source("normal.ject", "sleep 30 & echo done");
            let start = Instant::now();
            let value = execute("/bin/sh", &file, false, &AtomicBool::new(false), TIMEOUT).unwrap();
            assert_eq!(value["status"], "ok");
            assert_eq!(value["stdout"], "done\n");
            assert!(start.elapsed() < Duration::from_secs(3));
        }

        #[test]
        fn worker_cancels_and_reaps_direct_child() {
            let dir = Scratch::new();
            let path = dir.source("blocking.ject", "echo $$ > child.pid; while :; do echo running; done");
            let active = Active::start("run".into(), "/bin/sh".into(), path, false, None, None).unwrap();
            let pid_path = dir.0.join("child.pid");
            let until = Instant::now() + Duration::from_secs(3);
            let pid: libc::pid_t = loop {
                if let Ok(pid) = std::fs::read_to_string(&pid_path) {
                    if let Ok(pid) = pid.trim().parse() { break pid; }
                }
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            };
            active.cancel();
            let until = Instant::now() + Duration::from_secs(3);
            let value = loop {
                if let Some(value) = active.poll() { break value; }
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(value["status"], "cancelled");
            drop(active);
            assert!(!Path::new(&format!("/proc/{pid}")).exists());
        }

        #[test]
        #[ignore = "set JGUI_TEST_JECT to an absolute path to the released Ject CLI"]
        fn real_ject_run_and_check() {
            let ject = std::env::var("JGUI_TEST_JECT").unwrap();
            let dir = Scratch::new();
            let stop = AtomicBool::new(false);
            let file = dir.source("file with spaces;not a command.ject", "print \"Hello, Лев\"\n");
            let value = execute(&ject, &file, true, &stop, TIMEOUT).unwrap();
            assert_eq!(value["status"], "ok", "{value}");
            assert!(!value["stdout"].as_str().unwrap().contains("Hello, Лев"));
            let value = execute(&ject, &file, false, &stop, TIMEOUT).unwrap();
            assert_eq!(value["status"], "ok", "{value}");
            assert_eq!(value["stdout"], "Hello, Лев\n");
            let file = dir.source("bad.ject", "let =\n");
            let value = execute(&ject, &file, true, &stop, TIMEOUT).unwrap();
            assert_eq!(value["status"], "failed", "{value}");
            assert_ne!(value["stderr"], "");
        }
    }

}
