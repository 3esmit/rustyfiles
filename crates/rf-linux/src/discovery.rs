//! The computers of the local network that share files, as they announce themselves over mDNS (`_smb._tcp`): what the Network
//! view lists on Linux. Asked from Avahi with `avahi-browse`, as gvfs.rs runs `gio`. A computer that does not announce itself
//! (Windows without mDNS sharing) is not found; its address can still be typed.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How long the network is listened to at most.
const BROWSE_LIMIT: Duration = Duration::from_secs(10);

/// A computer found on the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computer {
    /// The name it announces ("Attic").
    pub name: String,
    /// Its address (`smb://Attic.local`).
    pub uri: String,
}

/// Avahi's escapes in a name: `\032` is a byte in decimal, `\.` the character itself.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let code = b.get(i + 1..i + 4).filter(|d| d.iter().all(u8::is_ascii_digit));
        match code.and_then(|d| std::str::from_utf8(d).ok()?.parse::<u8>().ok()) {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(b[i + 1]);
                i += 2;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One resolved line: `=;interface;protocol;name;type;domain;host;address;port;txt`.
fn computer(line: &str) -> Option<Computer> {
    let f: Vec<&str> = line.strip_prefix("=;")?.split(';').collect();
    let (name, host, port) = (f.get(2)?, f.get(5)?, f.get(7)?.parse::<u16>().ok()?);
    // (the host comes from the network: only what a host name holds goes into the address)
    if host.is_empty() || !host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        return None;
    }
    let port = if port == 445 { String::new() } else { format!(":{port}") };
    Some(Computer { name: unescape(name), uri: format!("smb://{host}{port}") })
}

/// The computers in `avahi-browse -p`'s text, once each, by name.
fn parse(out: &str) -> Vec<Computer> {
    let mut found: Vec<Computer> = Vec::new();
    for c in out.lines().filter_map(computer) {
        if !found.iter().any(|f| f.uri.eq_ignore_ascii_case(&c.uri)) {
            found.push(c);
        }
    }
    found.sort_by(|a, b| rf_core::sort::natural_cmp(&a.name, &b.name));
    found
}

/// Waits for `child`, stopping it when `cancel` says so or the time is up. Whether it ended by itself with an error.
fn wait(child: &mut Child, cancel: &dyn Fn() -> bool) -> bool {
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return !status.success(),
            Ok(None) => {}
            Err(_) => return true,
        }
        if cancel() || began.elapsed() > BROWSE_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Listens to the network for the computers sharing files. Blocking: off the UI thread.
pub fn computers(cancel: &dyn Fn() -> bool) -> anyhow::Result<Vec<Computer>> {
    let mut child = Command::new("avahi-browse")
        .args(["--terminate", "--parsable", "--resolve", "_smb._tcp"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("avahi-browse: {e}"))?;
    let Some(mut stdout) = child.stdout.take() else { anyhow::bail!("avahi-browse: no output") };
    // (read on a thread of its own: a full pipe would stop avahi-browse)
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let said = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text);
            String::from_utf8_lossy(&text).trim().to_string()
        })
    });
    let failed = wait(&mut child, cancel);
    let found = parse(&reader.join().unwrap_or_default());
    // (Avahi not running: avahi-browse starts, says so and ends with an error. An empty page would look like an empty network.)
    if failed && found.is_empty() {
        let said = said.and_then(|t| t.join().ok()).unwrap_or_default();
        anyhow::bail!("avahi-browse: {}", if said.is_empty() { "failed" } else { said.as_str() });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computer(name: &str, uri: &str) -> Computer {
        Computer { name: name.into(), uri: uri.into() }
    }

    #[test]
    fn resolved_services_become_computers_once_each_by_name() {
        let out = "+;eno1;IPv4;Tower;_smb._tcp;local\n\
                   =;eno1;IPv4;Tower;_smb._tcp;local;Tower.local;10.0.0.5;445;\n\
                   =;eno1;IPv6;Tower;_smb._tcp;local;Tower.local;fe80::1;445;\n\
                   =;eno1;IPv4;Attic;_smb._tcp;local;Attic.local;10.0.0.9;445;\n";
        assert_eq!(parse(out), vec![computer("Attic", "smb://Attic.local"), computer("Tower", "smb://Tower.local")]);
        assert_eq!(parse(""), Vec::new());
    }

    #[test]
    fn another_port_is_written_in_the_address() {
        let out = "=;eno1;IPv4;box;_smb._tcp;local;box.local;10.0.0.2;1445;\n";
        assert_eq!(parse(out), vec![computer("box", "smb://box.local:1445")]);
    }

    #[test]
    fn escaped_names_are_read() {
        assert_eq!(unescape("Mac\\032de\\032L\\195\\169a"), "Mac de Léa");
        assert_eq!(unescape("a\\.b\\\\c"), "a.b\\c");
    }

    #[test]
    fn a_host_name_that_could_change_the_address_is_left_out() {
        let out = "=;eno1;IPv4;bad;_smb._tcp;local;evil.local/share@x;10.0.0.3;445;\n";
        assert_eq!(parse(out), Vec::new());
    }

    /// Needs Avahi and a computer sharing files: `cargo test -p rf-linux discovery -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn the_real_network_is_listened_to() {
        let found = computers(&|| false).unwrap();
        println!("{found:?}");
        assert!(!found.is_empty());
    }
}
