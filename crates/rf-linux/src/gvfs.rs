//! Network places on Linux through GVfs, the way GNOME's own file manager reaches them: `gio mount` connects a share
//! (`smb://server/share`, `dav://`, `nfs://`...), and GVfs shows it as an ordinary folder under `$XDG_RUNTIME_DIR/gvfs`, which
//! the rest of rustyfiles reads like any other. `sftp://` is not here: rustyfiles has its own SFTP (rf-win's sftp.rs, built for
//! Linux too), with the same questions about keys and passwords as on Windows.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The schemes GVfs mounts that an address may start with.
const SCHEMES: [&str; 5] = ["smb://", "dav://", "davs://", "nfs://", "afp://"];

/// Whether `text` is a network address to connect with GVfs (`smb://server/share`).
pub fn is_uri(text: &str) -> bool {
    let t = text.trim();
    SCHEMES.iter().any(|s| t.len() > s.len() && t[..s.len()].eq_ignore_ascii_case(s))
}

/// Where GVfs shows its mounts (`/run/user/1000/gvfs`).
fn root() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()).map(|d| PathBuf::from(d).join("gvfs"))
}

/// Connects `uri` (asking for nothing: a guest or a saved login) and returns the folder it is seen at. Waits at most
/// `limit`; run it off the UI thread.
pub fn mount(uri: &str, limit: Duration) -> anyhow::Result<PathBuf> {
    let uri = uri.trim();
    anyhow::ensure!(is_uri(uri), "not a network address: {uri}");
    // (on KDE, KIO first: the logins KDE already has)
    if let Some(p) = crate::kio::mount(uri)? {
        return Ok(p);
    }
    if let Some(p) = local_path(uri, limit) {
        return Ok(p);
    }
    // `-a`: as a guest when the server lets one in; stdin closed, so a share that wants a password fails instead of
    // waiting for one typed on a terminal nobody sees. The second try, without `-a`, mounts with a login the keyring has.
    let mut guest = String::new();
    for args in [vec!["mount", "-a", uri], vec!["mount", uri]] {
        match run_gio(&args, limit) {
            Ok(_) => {
                if let Some(p) = local_path(uri, limit) {
                    return Ok(p);
                }
            }
            Err(e) if guest.is_empty() => guest = e,
            Err(_) => {}
        }
    }
    // (an address below a share mounts the share: `gio info` then finds the folder in it)
    if let Some(p) = local_path(uri, limit) {
        return Ok(p);
    }
    anyhow::bail!("{uri}: {}", why_not(&guest, host_resolves(uri)))
}

/// Why a mount failed, from the guest try's error. Only that try says why: without `-a`, GVfs's SMB asks for a login
/// before it even looks for the server, so its question came for a server that does not exist too. `resolves`: whether
/// the address's server name is known (`None`: not checked).
fn why_not(guest: &str, resolves: Option<bool>) -> String {
    if resolves == Some(false) {
        return "server name not resolved".to_string();
    }
    if guest == NO_GIO {
        return NO_GIO.to_string();
    }
    if guest == ASKS_LOGIN || guest.to_ascii_lowercase().contains("denied") {
        return ASKS_LOGIN.to_string();
    }
    let reason = guest.rsplit(": ").next().unwrap_or("").trim();
    if reason.is_empty() { "could not connect".to_string() } else { reason.to_string() }
}

/// Whether the server name of `uri` resolves (`smb://nas/docs`: "nas"). `None` when the address names no server.
fn host_resolves(uri: &str) -> Option<bool> {
    use std::net::ToSocketAddrs;
    let rest = uri.split_once("://")?.1;
    let authority = rest.split('/').next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host_port.strip_prefix('[') {
        Some(v6) => v6.split_once(']')?.0,
        None => host_port.split(':').next()?,
    };
    if host.is_empty() {
        return None;
    }
    Some((host, 0).to_socket_addrs().map(|mut a| a.next().is_some()).unwrap_or(false))
}

/// What a failed mount says when GVfs's `gio` is not installed (a desktop without GVfs, such as KDE without it).
const NO_GIO: &str = "GVfs is not installed (the gio command was not found)";

/// What a failed mount says when the place wants a user name and password: the app then asks for the password
/// ([`wants_login`], [`mount_with_password`]).
const ASKS_LOGIN: &str = "the server asks for a user name and password";

/// What [`mount_with_password`] says when the server refused the login.
const WRONG_LOGIN: &str = "the user name or password was not accepted";

/// Whether a failed [`mount`] or [`mount_with_password`] wants a password (asked again after a refused one).
pub fn wants_login(e: &anyhow::Error) -> bool {
    let s = e.to_string();
    s.ends_with(ASKS_LOGIN) || s.ends_with(WRONG_LOGIN)
}

/// Whether a failed [`mount_with_password`] was refused for its login.
pub fn login_refused(e: &anyhow::Error) -> bool {
    e.to_string().ends_with(WRONG_LOGIN)
}

/// Who the password is asked for: `me@nas`, the address's user or the login's name, which is the one GVfs signs in as.
pub fn login_target(uri: &str) -> String {
    let authority = uri.split_once("://").map_or("", |(_, r)| r).split('/').next().unwrap_or("");
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((u, h)) => (u.to_string(), h),
        None => (std::env::var("USER").unwrap_or_default(), authority),
    };
    let host = host_port.strip_prefix('[').and_then(|v6| v6.split_once(']')).map_or_else(|| host_port.split(':').next().unwrap_or(""), |(h, _)| h);
    if user.is_empty() { host.to_string() } else { format!("{user}@{host}") }
}

/// Connects `uri` signed in with `password`, as the address's user (`smb://me@nas/docs`; `DOMAIN;me@` for a domain) or the
/// login's name, and returns the folder it is seen at. gio asks on its terminal; here its questions are answered as they come:
/// the user and the domain with their defaults, the password with `password`. Asked for the password a second time, the
/// server refused it: gio is stopped and [`login_refused`] says so. Waits at most `limit`; run it off the UI thread.
pub fn mount_with_password(uri: &str, password: &str, limit: Duration) -> anyhow::Result<PathBuf> {
    let uri = uri.trim();
    anyhow::ensure!(is_uri(uri), "not a network address: {uri}");
    if let Some(p) = local_path(uri, limit) {
        return Ok(p);
    }
    let mut child = Command::new("gio")
        .args(["mount", uri])
        // (the questions in English, as `question` reads them)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { anyhow::anyhow!("{uri}: {NO_GIO}") } else { anyhow::anyhow!("gio: {e}") })?;
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else { anyhow::bail!("gio: no pipes") };
    // (gio's output on a thread of its own: a read waits, and the limit must not)
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let stop = |child: &mut Child, why: &str| {
        let _ = child.kill();
        let _ = child.wait();
        anyhow::anyhow!("{uri}: {why}")
    };
    let began = Instant::now();
    let mut printed = String::new();
    let mut passwords = 0;
    loop {
        if began.elapsed() > limit {
            return Err(stop(&mut child, "the server did not answer in time"));
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(chunk) => printed.push_str(&String::from_utf8_lossy(&chunk)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            // (gio closed its output: it has ended)
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let Some(q) = question(&printed) else { continue };
        let answer = match &q {
            Question::User | Question::Domain => String::new(),
            Question::Password if passwords == 0 => password.to_string(),
            Question::Password => return Err(stop(&mut child, WRONG_LOGIN)),
            Question::Other(line) => return Err(stop(&mut child, &format!("gio asked what rustyfiles cannot answer yet: {line}"))),
        };
        passwords += usize::from(q == Question::Password);
        printed.clear();
        if writeln!(stdin, "{answer}").is_err() {
            break;
        }
    }
    drop(stdin);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if began.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => return Err(stop(&mut child, "the server did not answer in time")),
            Err(e) => return Err(stop(&mut child, &e.to_string())),
        }
    };
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    if status.success()
        && let Some(p) = local_path(uri, limit)
    {
        return Ok(p);
    }
    let reason = err.trim().rsplit(": ").next().unwrap_or("").trim();
    anyhow::bail!("{uri}: {}", if reason.is_empty() { "could not connect" } else { reason })
}

/// One of gio's questions on its terminal.
#[derive(Debug, PartialEq, Eq)]
enum Question {
    User,
    Domain,
    Password,
    /// One this does not answer (a choice, such as whether to trust a server).
    Other(String),
}

/// The question at the end of what gio printed, once it is whole: gio ends one with ": " and waits (`User [me]: `,
/// `Domain [WORKGROUP]: `, `Password: `). Pure.
fn question(printed: &str) -> Option<Question> {
    if !printed.ends_with(": ") {
        return None;
    }
    let line = printed.trim_end().rsplit('\n').next().unwrap_or("").trim();
    Some(if line.starts_with("User") {
        Question::User
    } else if line.starts_with("Domain") {
        Question::Domain
    } else if line.starts_with("Password") {
        Question::Password
    } else {
        Question::Other(line.to_string())
    })
}

/// Disconnects the network place GVfs shows at `dir` (a folder [`mounts`] gave): `gio mount -u` takes the place's address,
/// not its folder, so the address is found among the mounted ones by the folder each is seen at.
pub fn unmount(dir: &Path, limit: Duration) -> anyhow::Result<()> {
    let list = run_gio(&["mount", "-l"], limit).map_err(|e| anyhow::anyhow!("gio: {e}"))?;
    let uri = list
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Mount(").and_then(|r| r.split_once(" -> ")).map(|(_, u)| u.trim()))
        .find(|u| local_path(u, limit).as_deref() == Some(dir))
        .ok_or_else(|| anyhow::anyhow!("{}: not a connected network place", dir.display()))?
        .to_string();
    run_gio(&["mount", "-u", &uri], limit).map(|_| ()).map_err(|e| anyhow::anyhow!("{uri}: {e}"))
}

/// The readable name of a GVfs mount folder ("docs on nas"), for the breadcrumb and the tab title; `None` for any other path.
/// From the path alone, so it is cheap enough for drawing.
pub fn mount_label(p: &Path) -> Option<String> {
    let root = root()?;
    let name = p.file_name()?;
    (p.parent()? == root).then(|| mount_name(&name.to_string_lossy()))
}

/// The local folder of a mounted address (`gio info`'s "local path"), or `None` when it is not mounted.
fn local_path(uri: &str, limit: Duration) -> Option<PathBuf> {
    let out = run_gio(&["info", "-a", "standard::name", uri], limit).ok()?;
    out.lines().find_map(|l| l.trim().strip_prefix("local path: ")).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Runs `gio` with `args`, stdin closed, and returns its output; its error text when it fails or takes over `limit`.
fn run_gio(args: &[&str], limit: Duration) -> Result<String, String> {
    let mut child = Command::new("gio")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        // (said whole by why_not: its "No such file or directory" would read as a missing share)
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { NO_GIO.to_string() } else { format!("gio: {e}") })?;
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = child.wait_with_output().map_err(|e| e.to_string())?;
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                if status.success() {
                    return Ok(text);
                }
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                // (asked for a login, gio prints the question on stdout and says nothing on stderr)
                return Err(if text.contains("Authentication Required") { ASKS_LOGIN.to_string() } else { err });
            }
            Ok(None) if began.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the server did not answer in time".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// The network places GVfs has mounted, by name ("docs on server"), each with its folder.
pub fn mounts() -> Vec<(String, PathBuf)> {
    let Some(root) = root() else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(&root) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd.flatten().map(|e| (mount_name(&e.file_name().to_string_lossy()), e.path())).collect();
    out.sort_by(|a, b| rf_core::sort::natural_cmp(&a.0, &b.0));
    out
}

/// A readable name for a GVfs mount folder: `smb-share:server=nas,share=docs` is "docs on nas", `sftp:host=box,user=me`
/// "me on box". Pure.
pub(crate) fn mount_name(folder: &str) -> String {
    let Some((kind, rest)) = folder.split_once(':') else { return folder.to_string() };
    let field = |k: &str| rest.split(',').find_map(|kv| kv.split_once('=').filter(|(key, _)| *key == k).map(|(_, v)| unescape(v)));
    let host = field("server").or_else(|| field("host"));
    let what = field("share").or_else(|| field("user")).or_else(|| field("prefix").map(|p| p.trim_matches('/').to_string()).filter(|p| !p.is_empty()));
    match (what, host) {
        (Some(w), Some(h)) => format!("{w} on {h}"),
        (None, Some(h)) => h,
        _ => kind.to_string(),
    }
}

/// GVfs writes characters a key cannot hold as `%xx`.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `p` is inside a GVfs mount (a network folder: slower, and not watched).
pub fn is_mounted_path(p: &Path) -> bool {
    root().is_some_and(|r| p.starts_with(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_addresses_are_told_apart() {
        assert!(is_uri("smb://nas/docs"));
        assert!(is_uri(" SMB://Nas/Docs "));
        assert!(!is_uri("sftp://me@box/home"), "SFTP is rustyfiles' own");
        assert!(!is_uri("smb://"), "a scheme alone is no place");
        assert!(!is_uri("/home/me"));
        assert!(!is_uri("https://example.com"));
        assert!(!is_uri("ftp://host/"), "FTP is rustyfiles' own");
    }

    #[test]
    fn mount_folders_get_readable_names() {
        assert_eq!(mount_name("smb-share:server=127.0.0.1,share=rftest"), "rftest on 127.0.0.1");
        assert_eq!(mount_name("sftp:host=box.local,user=me"), "me on box.local");
        assert_eq!(mount_name("dav:host=cloud,ssl=true,prefix=%2Fremote.php%2Fwebdav"), "remote.php/webdav on cloud");
        assert_eq!(mount_name("smb-share:server=nas,share=my%20files"), "my files on nas");
        assert_eq!(mount_name("odd"), "odd");
    }

    #[test]
    fn a_failed_mount_says_why_from_the_guest_try() {
        // (what gio said for each, tried against Samba: SMB asks for a login without -a even when there is no server)
        assert_eq!(why_not("gio: smb://h/priv/: Anonymous access denied", Some(true)), ASKS_LOGIN);
        assert_eq!(why_not(ASKS_LOGIN, Some(true)), ASKS_LOGIN);
        assert_eq!(why_not("gio: smb://h/nosuch/: Failed to mount Windows share: No such file or directory", Some(true)), "No such file or directory");
        assert_eq!(why_not("gio: smb://h:1446/pub/: Failed to mount Windows share: Connection refused", Some(true)), "Connection refused");
        assert_eq!(why_not("gio: smb://nohost.invalid/x/: Failed to mount Windows share: Invalid argument", Some(false)), "server name not resolved");
        assert_eq!(why_not("", None), "could not connect");
        assert_eq!(why_not(NO_GIO, Some(true)), NO_GIO, "not the 'No such file or directory' of a missing share");
    }

    #[test]
    fn the_server_name_is_read_from_the_address() {
        assert_eq!(host_resolves("smb://localhost/docs"), Some(true));
        assert_eq!(host_resolves("sftp://me@localhost:2222/home"), Some(true));
        assert_eq!(host_resolves("smb://nohost.invalid/x"), Some(false));
        assert_eq!(host_resolves("smb:///x"), None);
    }

    #[test]
    fn gio_questions_are_read_once_whole() {
        assert_eq!(question("Authentication Required\nEnter user and password for share \u{201c}docs\u{201d} on \u{201c}nas\u{201d}:\nUser [me]: "), Some(Question::User));
        assert_eq!(question("Domain [WORKGROUP]: "), Some(Question::Domain));
        assert_eq!(question("Password: "), Some(Question::Password));
        assert_eq!(question("Authentication Required\nUser [m"), None, "not whole yet");
        assert_eq!(question("Pass"), None);
        assert_eq!(question("Choice [0]: "), Some(Question::Other("Choice [0]:".into())));
    }

    #[test]
    fn the_password_is_asked_for_the_user_gvfs_signs_in_as() {
        assert_eq!(login_target("smb://me@nas/docs"), "me@nas");
        assert_eq!(login_target("smb://me@nas:1445/docs"), "me@nas");
        assert_eq!(login_target("smb://DOM;me@[::1]:445/x"), "DOM;me@::1");
        let user = std::env::var("USER").unwrap_or_default();
        assert_eq!(login_target("smb://nas/docs"), if user.is_empty() { "nas".to_string() } else { format!("{user}@nas") });
    }

    #[test]
    fn only_a_mount_folder_has_a_place_name() {
        let Some(root) = root() else { return };
        assert_eq!(mount_label(&root.join("smb-share:server=nas,share=docs")).as_deref(), Some("docs on nas"));
        assert_eq!(mount_label(&root.join("smb-share:server=nas,share=docs").join("sub")), None);
        assert_eq!(mount_label(&root), None);
        assert_eq!(mount_label(Path::new("/home")), None);
    }

    #[test]
    fn a_missing_gio_or_address_fails_instead_of_waiting() {
        assert!(mount("/not/a/uri", Duration::from_millis(100)).is_err());
    }
}
