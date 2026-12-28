use super::*;
use crate::protocol::*;
use anyhow::anyhow;
use std::{
    env,
    fs::{self, File},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Stdio,
    thread::sleep,
    time::Instant,
};
mod at;
mod ui;
const APP: &str = "/usr/bin/bionic";
fn root() -> Result<PathBuf> {
    let d = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })))
        .join("bionic-virtual");
    if !d.exists() {
        fs::create_dir(&d)?;
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700))?
    }
    let m = d.symlink_metadata()?;
    ensure!(
        m.is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0,
        "Session directory is not private"
    );
    Ok(d)
}
fn home(file: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(env::var("HOME")?)
        .join(".lmstudio/apps/bionic/.internal")
        .join(file))
}
fn read(p: impl AsRef<Path>) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(p)?)?)
}
fn catalog() -> Models {
    let mut list = vec![(ACTIVE.into(), "Bionic · active model".into())];
    if let Ok(v) = home("ng-cloud-models.json").and_then(read) {
        if let Some(items) = v["payload"].as_array() {
            for m in items {
                if let (Some(id), Some(label)) =
                    (m["modelIdentifier"].as_str(), m["label"].as_str())
                {
                    list.push((id.into(), label.into()))
                }
            }
        }
    }
    list
}
fn process(pid: u32) -> Result<Value> {
    let p = format!("/proc/{pid}");
    ensure!(
        fs::metadata(&p)?.uid() == unsafe { libc::getuid() },
        "Unexpected process owner"
    );
    let s = fs::read_to_string(format!("{p}/stat"))?;
    let fields: Vec<_> = s
        .rsplit_once(')')
        .context("stat")?
        .1
        .split_whitespace()
        .collect();
    ensure!(fields.len() > 19, "Incomplete process stat");
    Ok(json!([
        fields[1].parse::<u64>()?,
        fields[19].parse::<u64>()?
    ]))
}
fn get<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().context("Incomplete session")
}
fn server(v: &Value) -> Result<Value> {
    let n = get(v, "DISPLAY")?
        .strip_prefix(':')
        .context("Expected a local DISPLAY")?
        .parse::<u32>()?;
    let auth = get(v, "XAUTHORITY")?;
    ensure!(
        auth.contains("/xvfb-run.")
            && Path::new(auth).is_file()
            && get(v, "DBUS_SESSION_BUS_ADDRESS")?.starts_with("unix:"),
        "A private Xvfb session is required"
    );
    let xp = fs::read_to_string(format!("/tmp/.X{n}-lock"))?
        .trim()
        .parse::<u32>()?;
    ensure!(
        fs::read_link(format!("/proc/{xp}/exe"))? == Path::new("/usr/bin/Xvfb"),
        "Unexpected X server"
    );
    let cmd = fs::read(format!("/proc/{xp}/cmdline"))?;
    let a: Vec<_> = cmd.split(|&x| x == 0).collect();
    ensure!(
        a.contains(&get(v, "DISPLAY")?.as_bytes())
            && a.windows(2)
                .any(|x| x[0] == b"-auth" && x[1] == auth.as_bytes()),
        "XAUTHORITY does not match Xvfb"
    );
    Ok(json!([xp, process(xp)?[1]]))
}
fn verify(v: &Value) -> Result<u32> {
    let pid = u32::try_from(v["pid"].as_u64().context("Missing PID")?)?;
    ensure!(
        process(pid)? == v["identity"]
            && fs::read_link(format!("/proc/{pid}/exe"))? == fs::canonicalize(APP)?
            && server(v)? == v["server"],
        "Could not verify display isolation"
    );
    Ok(pid)
}
fn session() -> Result<(Value, u32)> {
    let v = read(root()?.join("session.json")).context("Run acp-bionic-bridge start")?;
    let pid = verify(&v).context("Could not verify Bionic or Xvfb for this session")?;
    Ok((v, pid))
}
fn ready() -> Result<(Value, u32)> {
    let (v, pid) = session()?;
    ensure!(
        read(home("http-server.json")?)?["pid"] == pid,
        "Bionic PID changed"
    );
    Ok((v, pid))
}
fn connect() -> Result<u32> {
    let (v, pid) = ready()?;
    // Run before any worker or GTK thread starts.
    for key in [
        "WAYLAND_DISPLAY",
        "AT_SPI_BUS_ADDRESS",
        "NO_AT_BRIDGE",
        "DBUS_STARTER_ADDRESS",
        "DBUS_STARTER_BUS_TYPE",
        "SESSION_MANAGER",
    ] {
        env::remove_var(key)
    }
    for k in ["DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XAUTHORITY"] {
        env::set_var(k, get(&v, k)?)
    }
    env::set_var("GDK_BACKEND", "x11");
    env::set_var("XDG_SESSION_TYPE", "x11");
    Ok(pid)
}
fn lock(name: &str) -> Result<File> {
    let f = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root()?.parent().unwrap().join(name))?;
    f.try_lock().context("Another operation holds the lock")?;
    Ok(f)
}
fn x(args: &[&str]) -> Result<String> {
    let o = Command::new("xdotool").args(args).output()?;
    ensure!(o.status.success(), "xdotool {} failed", args[0]);
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}
fn active(pid: u32) -> Result<()> {
    ensure!(
        x(&["getwindowfocus", "getwindowpid"])? == pid.to_string(),
        "Bionic does not have focus on the virtual display"
    );
    Ok(())
}
fn focus(pid: u32) -> Result<()> {
    if active(pid).is_ok() {
        return Ok(());
    }
    let ids = x(&["search", "--onlyvisible", "--pid", &pid.to_string()])?;
    let mut wins = vec![];
    for w in ids.split_whitespace() {
        let g = x(&["getwindowgeometry", "--shell", w])?;
        let size = |name: &str| {
            g.lines()
                .find_map(|s| s.strip_prefix(name)?.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let (a, b) = (size("WIDTH="), size("HEIGHT="));
        if a >= 320 && b >= 220 {
            wins.push((a * b, w))
        }
    }
    wins.sort();
    let &(size, w) = wins.last().context("No suitable window")?;
    ensure!(
        wins.iter().filter(|z| z.0 == size).count() == 1,
        "Multiple matching windows"
    );
    x(&[
        "windowmove",
        w,
        "0",
        "0",
        "windowsize",
        w,
        "1440",
        "940",
        "windowfocus",
        w,
    ])?;
    active(pid)
}
fn host() -> Result<()> {
    let d = root()?;
    let mut v = json!({"DISPLAY":env::var("DISPLAY")?,"XAUTHORITY":env::var("XAUTHORITY")?,"DBUS_SESSION_BUS_ADDRESS":env::var("DBUS_SESSION_BUS_ADDRESS")?});
    v["server"] = server(&v)?;
    ensure!(
        env::var("ORIGINAL_X").ok().as_deref() != v["DISPLAY"].as_str(),
        "Refusing to use the main display"
    );
    let mut app = Command::new(APP)
        .args([
            "--ozone-platform=x11",
            "--disable-gpu",
            "--force-renderer-accessibility=complete",
            "--window-size=1440,940",
        ])
        .spawn()?;
    let pid = app.id();
    let result = (|| -> Result<()> {
        v["pid"] = json!(pid);
        v["identity"] = process(pid)?;
        for _ in 0..110 {
            ensure!(app.try_wait()?.is_none(), "Bionic exited");
            if verify(&v).is_ok() && focus(pid).is_ok() {
                fs::write(d.join("rust.tmp"), serde_json::to_vec(&v)?)?;
                fs::rename(d.join("rust.tmp"), d.join("session.json"))?;
                app.wait()?;
                return Ok(());
            }
            sleep(Duration::from_millis(400));
        }
        bail!("No verified window after 44 s")
    })();
    if result.is_err() && app.try_wait()?.is_none() {
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
    if read(d.join("session.json")).ok() == Some(v) {
        fs::remove_file(d.join("session.json"))?
    }
    result
}
fn launch_systemd(logpath: &Path, exe: &Path, orig_x: &str) -> Option<String> {
    let log = logpath.to_str()?;
    let home_dir = env::var("HOME").ok()?;
    let safe = |s: &str| {
        !s.is_empty()
            && !s
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '"' | '\\'))
    };
    if !safe(log) || !safe(&home_dir) {
        return None;
    }
    let unit = format!(
        "acp-bionic-bridge-host-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs()
    );
    let mut cmd = Command::new("systemd-run");
    cmd.args([
        "--user",
        "--quiet",
        "--collect",
        &format!("--unit={unit}"),
        "-p",
        "UMask=0077",
        "-p",
        "StandardInput=null",
        "-p",
        &format!("StandardOutput=truncate:{log}"),
        "-p",
        "StandardError=inherit",
        "-p",
        "UnsetEnvironment=WAYLAND_DISPLAY AT_SPI_BUS_ADDRESS NO_AT_BRIDGE SESSION_MANAGER DBUS_STARTER_ADDRESS DBUS_STARTER_BUS_TYPE XDG_CURRENT_DESKTOP DISPLAY XAUTHORITY DBUS_SESSION_BUS_ADDRESS",
        "-p",
        &format!("Environment=HOME={home_dir}"),
        "-p",
        "Environment=ACCESSIBILITY_ENABLED=1",
        "-p",
        "Environment=XDG_SESSION_TYPE=x11",
        "-p",
        "Environment=GDK_BACKEND=x11",
    ]);
    if safe(orig_x) {
        cmd.args(["-p", &format!("Environment=ORIGINAL_X={orig_x}")]);
    }
    if let Ok(rt) = env::var("XDG_RUNTIME_DIR") {
        if safe(&rt) {
            cmd.args(["-p", &format!("Environment=XDG_RUNTIME_DIR={rt}")]);
        }
    }
    cmd.args([
        "--",
        "xvfb-run",
        "-a",
        "-s",
        "-screen 0 1600x1000x24",
        "dbus-run-session",
        "--",
    ])
    .arg(exe)
    .arg("host")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    cmd.status()
        .ok()
        .is_some_and(|s| s.success())
        .then_some(unit)
}
fn start() -> Result<()> {
    let _guard = lock("acp-bionic-bridge-start.lock")?;
    if ready().is_ok() {
        return Ok(());
    }
    ensure!(
        Command::new("pgrep")
            .args(["-u", &unsafe { libc::getuid() }.to_string(), "-x", "bionic"])
            .stdout(Stdio::null())
            .status()?
            .code()
            == Some(1),
        "Close Bionic before starting the virtual display"
    );
    let logpath = root()?.join("rust.log");
    let log = File::create(&logpath)?;
    fs::set_permissions(&logpath, fs::Permissions::from_mode(0o600))?;
    let exe = env::current_exe()?;
    let orig_x = env::var("DISPLAY").unwrap_or_default();
    if let Some(unit) = launch_systemd(&logpath, &exe, &orig_x) {
        drop(log);
        for i in 0..210 {
            if ready().is_ok() {
                return Ok(());
            }
            if i >= 4
                && Command::new("systemctl")
                    .args(["--user", "is-active", "--quiet", &unit])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| !s.success())
            {
                break;
            }
            sleep(Duration::from_millis(250));
        }
        bail!("Startup failed. See {}", logpath.display())
    }
    let mut c = Command::new("xvfb-run");
    for key in [
        "WAYLAND_DISPLAY",
        "AT_SPI_BUS_ADDRESS",
        "NO_AT_BRIDGE",
        "SESSION_MANAGER",
        "DBUS_STARTER_ADDRESS",
        "DBUS_STARTER_BUS_TYPE",
        "XDG_CURRENT_DESKTOP",
    ] {
        c.env_remove(key);
    }
    c.env("ORIGINAL_X", orig_x)
        .env("ACCESSIBILITY_ENABLED", "1")
        .env("XDG_SESSION_TYPE", "x11")
        .env("GDK_BACKEND", "x11");
    unsafe {
        c.pre_exec(|| {
            libc::umask(0o077);
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = c
        .args([
            "-a",
            "-s",
            "-screen 0 1600x1000x24",
            "dbus-run-session",
            "--",
        ])
        .arg(exe)
        .arg("host")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    for _ in 0..210 {
        if ready().is_ok() {
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            break;
        }
        sleep(Duration::from_millis(250))
    }
    bail!("Startup failed. See {}", logpath.display())
}
pub fn run(args: Args) -> Result<()> {
    let models = catalog();
    let model = resolve(&models, args.model.as_deref().unwrap_or(ACTIVE))?;
    let mut chat = Chat {
        model,
        new: !args.current,
        tag: None,
        title: None,
        cwd: None,
    };
    let cmd = args.cmd.unwrap_or(Cmd::Acp);
    match cmd {
        Cmd::Host => host(),
        Cmd::Start | Cmd::Status => {
            if matches!(cmd, Cmd::Start) {
                start()?
            }
            let (v, pid) = session()?;
            println!(
                "Bionic on virtual display {} PID {pid}",
                get(&v, "DISPLAY")?
            );
            Ok(())
        }
        Cmd::Stop => {
            let _guard = lock("acp-bionic-bridge.lock")?;
            let (_, pid) = session()?;
            ensure!(
                unsafe { libc::kill(pid as i32, libc::SIGTERM) } == 0,
                "Failed to stop Bionic"
            );
            for _ in 0..25 {
                if session().is_err() {
                    break;
                }
                sleep(Duration::from_millis(200));
            }
            Ok(())
        }
        Cmd::Models => {
            for (k, v) in models {
                println!("{k}\t{v}")
            }
            Ok(())
        }
        Cmd::Acp => {
            let pid = if ready().is_ok() {
                connect()
            } else if home("settings.json").is_ok_and(|p| p.is_file()) {
                start().and_then(|()| connect())
            } else {
                connect()
            };
            let desktop = ui::Desktop::new(pid.map_err(|e| format!("{e:#}")), models.clone());
            let store = root().ok().map(|d| d.join("sessions.json"));
            serve(desktop, models, chat, store)
        }
        other => {
            let mut desk = ui::Desktop::new(Ok(connect()?), models);
            match other {
                Cmd::Ask { prompt } => {
                    let text = match prompt {
                        Some(p) => p,
                        None => io::read_to_string(io::stdin())?,
                    };
                    let out = desk.ask(
                        &mut chat,
                        &sanitize(&text),
                        &AtomicBool::new(false),
                        &|_| None,
                    )?;
                    println!(
                        "{}",
                        out.chars()
                            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                            .collect::<String>()
                    );
                    Ok(())
                }
                _ => desk.utility(other, &chat.model),
            }
        }
    }
}
