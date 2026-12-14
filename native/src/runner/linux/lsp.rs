//! One-shot structured diagnostics from the trusted Ject 1.0 language server.
use super::{absolute_file, nonblocking, AtomicBool, Command, CommandExt, Duration, Group, Instant, Ordering, Path, Stdio};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::thread;

const MESSAGE_LIMIT: usize = 1024 * 1024;
const HEADER_LIMIT: usize = 1024;
const DIAGNOSTIC_LIMIT: usize = 40;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn uri(path: &str) -> String {
    use std::fmt::Write as _;
    let mut result = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            result.push(char::from(byte));
        } else {
            write!(result, "%{byte:02X}").unwrap();
        }
    }
    result
}

struct Wire {
    input: std::process::ChildStdin,
    output: std::process::ChildStdout,
    buffer: Vec<u8>,
}

fn guard(cancel: &AtomicBool, end: Instant) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "Check cancelled"));
    }
    if Instant::now() >= end {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "Ject language server timed out"));
    }
    Ok(())
}

impl Wire {
    fn send(&mut self, value: &Value, cancel: &AtomicBool, end: Instant) -> io::Result<()> {
        let wire = serde_json::to_vec(value)?;
        let header = format!("Content-Length: {}\r\n\r\n", wire.len());
        for packet in [header.as_bytes(), wire.as_slice()] {
            let mut ready = packet;
            while !ready.is_empty() {
                guard(cancel, end)?;
                match self.input.write(ready) {
                    Ok(0) => return Err(invalid("Ject language server closed the connection")),
                    Ok(n) => ready = &ready[n..],
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(6)),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    fn next(&mut self, cancel: &AtomicBool, end: Instant) -> io::Result<Value> {
        loop {
            guard(cancel, end)?;
            if let Some((header, size)) = frame(&self.buffer)? {
                let frame_end = header + size;
                if self.buffer.len() >= frame_end {
                    let message = serde_json::from_slice(&self.buffer[header..frame_end])?;
                    self.buffer.drain(..frame_end);
                    return Ok(message);
                }
            }
            let mut tmp = [0; 8192];
            match self.output.read(&mut tmp) {
                Ok(0) => return Err(invalid("Ject language server closed the connection")),
                Ok(n) => self.buffer.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(6)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

fn frame(bytes: &[u8]) -> io::Result<Option<(usize, usize)>> {
    let Some(offset) = bytes[..bytes.len().min(HEADER_LIMIT)].windows(4)
        .position(|w| w == b"\r\n\r\n") else {
        return if bytes.len() > HEADER_LIMIT { Err(invalid("Oversized LSP header")) } else { Ok(None) };
    };
    if offset + 4 > HEADER_LIMIT {
        return Err(invalid("Oversized LSP header"));
    }
    let text = std::str::from_utf8(&bytes[..offset]).map_err(io::Error::other)?;
    let mut lengths = text.split("\r\n").filter_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case("content-length").then_some(value.trim())
    });
    let size = lengths.next().and_then(|n| n.parse::<usize>().ok())
        .filter(|n| *n <= MESSAGE_LIMIT && *n > 0)
        .ok_or_else(|| invalid("Invalid LSP Content-Length"))?;
    if lengths.next().is_some() {
        return Err(invalid("Multiple LSP Content-Length headers"));
    }
    Ok(Some((offset + 4, size)))
}

// Ject 1.0 emits scalar spans despite the LSP default of UTF-16.
fn column(line: &str, position: usize, scalar: bool) -> Option<usize> {
    if scalar {
        return (position <= line.chars().count()).then_some(position + 1);
    }
    let mut utf16 = 0;
    for (index, ch) in line.char_indices() {
        if utf16 == position {
            return Some(line[..index].chars().count() + 1);
        }
        utf16 += ch.len_utf16();
        if utf16 > position {
            return None;
        }
    }
    (utf16 == position).then(|| line.chars().count() + 1)
}

fn rows(source: &str, diagnostics: &[Value], scalar: bool) -> Vec<Value> {
    let lines: Vec<_> = source.split('\n').map(|s| s.strip_suffix('\r').unwrap_or(s)).collect();
    diagnostics.iter().filter_map(|entry| {
        let range = entry.get("range")?;
        let start = range.get("start")?;
        let li = usize::try_from(start["line"].as_u64()?).ok()?;
        let line = *lines.get(li)?;
        let offset = usize::try_from(start["character"].as_u64()?).ok()?;
        let start = column(line, offset, scalar)?;
        let end = (range["end"]["line"].as_u64() == Some(li as u64))
            .then(|| range["end"]["character"].as_u64().and_then(|n| usize::try_from(n).ok()).and_then(|n| column(line, n, scalar)))
            .flatten().filter(|n| *n > start).unwrap_or(start);
        let severity = match entry["severity"].as_u64() {
            Some(1) => "error",
            Some(2) => "warning",
            _ => "info",
        };
        let message: String = entry["message"].as_str()?.lines().next()?.chars()
            .filter(|c| !c.is_control()).take(220).collect();
        let code: String = entry["code"].as_str().unwrap_or("").chars()
            .filter(|c| c.is_ascii_alphanumeric()).take(12).collect();
        Some(json!({"line": li + 1, "column": start, "end_column": end, "severity": severity, "message": message, "code": code}))
    }).take(DIAGNOSTIC_LIMIT).collect()
}

pub(super) fn check(executable: &str, path: &str, text: &str, cancel: &AtomicBool, timeout: Duration) -> io::Result<Value> {
    let deadline = Instant::now() + timeout;
    guard(cancel, deadline)?;
    let executable = absolute_file(executable)?;
    let fallback = format!("/tmp/jgui-unsaved-{}/untitled.ject", std::process::id());
    let path = if path.is_empty() { &fallback } else { path };
    if !Path::new(path).is_absolute() || Path::new(path).extension().and_then(|s| s.to_str()) != Some("ject") {
        return Err(invalid("Diagnostics need an absolute .ject filename"));
    }
    let uri = uri(path);
    let mut command = Command::new(executable);
    command.arg("lsp").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0);
    if let Some(dir) = Path::new(path).parent().filter(|p| p.is_dir()) {
        command.current_dir(dir);
    }
    let mut owner = Group(Some(command.spawn()?));
    let child = owner.0.as_mut().unwrap();
    let mut wire = Wire{input: child.stdin.take().unwrap(), output: child.stdout.take().unwrap(), buffer: Vec::new()};
    nonblocking(&wire.input)?;
    nonblocking(&wire.output)?;
    let answer = (|| {
        wire.send(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}), cancel, deadline)?;
        let initialized = loop {
            let message = wire.next(cancel, deadline)?;
            if message["id"].as_u64() == Some(1) { break message; }
        };
        if !initialized["result"]["capabilities"].is_object() {
            return Err(invalid("Ject language server initialization failed"));
        }
        let info = &initialized["result"]["serverInfo"];
        let scalar = info["name"] == "ject-language-server" && info["version"] == "1.0.0"
            || initialized["result"]["capabilities"]["positionEncoding"] == "utf-32";
        wire.send(&json!({"jsonrpc":"2.0","method":"initialized","params":{}}), cancel, deadline)?;
        wire.send(&json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"ject","version":1,"text":text}}}), cancel, deadline)?;
        loop {
            let message = wire.next(cancel, deadline)?;
            let params = &message["params"];
            if message["method"] == "textDocument/publishDiagnostics" && params["uri"] == uri
                && params["version"].as_u64() == Some(1) {
                let diagnostics = params["diagnostics"].as_array().ok_or_else(|| invalid("Malformed Ject diagnostics"))?;
                let rows = rows(text, diagnostics, scalar);
                return Ok(json!({"status":"ok","diagnostics":rows,"truncated":diagnostics.len() > DIAGNOSTIC_LIMIT}));
            }
        }
    })();
    drop(wire);
    owner.finish()?;
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_and_unicode_are_bounded_and_exact() {
        assert_eq!(frame(b"Content-Length: 5\r\n\r\n").unwrap(), Some((21, 5)));
        assert!(frame(b"Content-Length: 999999999\r\n\r\n").is_err());
        assert!(frame(b"content-length: 4\r\nContent-Length: 3\r\n\r\n").is_err());
        assert_eq!(uri("/tmp/λ x.ject"), "file:///tmp/%CE%BB%20x.ject");
        assert_eq!(column("a🙂x", 2, false), None);
        assert_eq!(column("a🙂x", 3, false), Some(3));
        assert_eq!(column("a🙂x", 4, false), Some(4));
    }
    #[test]
    #[ignore = "requires JGUI_TEST_JECT pointing to Ject 1.0"]
    fn real_language_server_checks_unsaved_unicode_source() {
        let bin = std::env::var("JGUI_TEST_JECT").expect("path to Ject CLI");
        let text = "fn one()\n    return \"🙂\" + missing\nend\nprint one()\n";
        let result = check(&bin, "", text, &AtomicBool::new(false), Duration::from_secs(5)).unwrap();
        let issues = result["diagnostics"].as_array().unwrap();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0]["code"], "E2001");
        assert_eq!(issues[0]["line"], 2);
        assert_eq!(issues[0]["column"], 18);
    }
}
