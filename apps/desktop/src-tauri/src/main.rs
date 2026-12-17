#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn is_mac_app_bundle(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

fn mac_app_root(exe_parent: &Path) -> Option<PathBuf> {
    if is_mac_app_bundle(exe_parent) {
        return Some(exe_parent.to_path_buf());
    }
    let contents = exe_parent.parent()?;
    if contents.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let app = contents.parent()?;
    is_mac_app_bundle(app).then(|| app.to_path_buf())
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

#[cfg(unix)]
fn wait_for_exit(pid: u32, secs: u32) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid <= 0 {
        return;
    }
    for _ in 0..secs * 4 {
        let alive = unsafe { libc::kill(pid, 0) == 0 }
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !alive {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(not(unix))]
fn wait_for_exit(_pid: u32, _secs: u32) {}

fn copy_tree(src: &Path, dst: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(src) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            if let Ok(link) = fs::read_link(src) {
                if let Some(p) = dst.parent() {
                    let _ = fs::create_dir_all(p);
                }
                return std::os::unix::fs::symlink(link, dst).is_ok();
            }
        }
        return false;
    }
    if meta.is_dir() {
        if fs::create_dir_all(dst).is_err() {
            return false;
        }
        for entry in fs::read_dir(src).into_iter().flatten().flatten() {
            if !copy_tree(&entry.path(), &dst.join(entry.file_name())) {
                return false;
            }
        }
        return true;
    }
    if let Some(p) = dst.parent() {
        let _ = fs::create_dir_all(p);
    }
    fs::copy(src, dst).is_ok()
}

/// Self-update helper mode (adapted from Fridae's `splash.rs`):
/// `--apply-update <old_pid> <target.app> <version> [relaunch] [--installed-marker <file> <sha>]`
fn run_apply_update(args: &[String]) {
    let pid: u32 = args.first().and_then(|v| v.parse().ok()).unwrap_or(0);
    let Some(target) = args.get(1).map(PathBuf::from) else {
        return;
    };
    let version = args.get(2).cloned().unwrap_or_default();
    let relaunch = args.iter().any(|a| a == "relaunch");
    let marker = args
        .iter()
        .position(|a| a == "--installed-marker")
        .and_then(|i| Some((PathBuf::from(args.get(i + 1)?), args.get(i + 2)?.clone())))
        .filter(|(_, sha)| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()));

    let Some(exe_parent) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    else {
        return;
    };
    let Some(source_app) = mac_app_root(&exe_parent) else {
        return;
    };
    if !is_mac_app_bundle(&target) || same_folder(&source_app, &target) {
        return;
    }

    wait_for_exit(pid, 60);

    let Some(parent) = target.parent() else {
        return;
    };
    let Some(name) = target.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let staged_new = parent.join(format!(".{name}.new"));
    let backup_prev = parent.join(format!(".{name}.prev"));
    let _ = fs::remove_dir_all(&staged_new);
    let _ = fs::remove_dir_all(&backup_prev);

    let copied = if cfg!(target_os = "macos") && Path::new("/usr/bin/ditto").is_file() {
        Command::new("/usr/bin/ditto")
            .arg(&source_app)
            .arg(&staged_new)
            .stdin(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    } else {
        copy_tree(&source_app, &staged_new)
    };
    if !copied || !staged_new.join("Contents").join("MacOS").is_dir() {
        let _ = fs::remove_dir_all(&staged_new);
        return;
    }

    let had_target = target.exists();
    if had_target && fs::rename(&target, &backup_prev).is_err() {
        let _ = fs::remove_dir_all(&staged_new);
        return;
    }
    if fs::rename(&staged_new, &target).is_err() {
        if had_target {
            let _ = fs::rename(&backup_prev, &target);
        }
        let _ = fs::remove_dir_all(&staged_new);
        return;
    }
    let _ = fs::remove_dir_all(&backup_prev);

    if let Some((marker_path, sha)) = marker {
        if let Some(p) = marker_path.parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = fs::write(
            marker_path,
            format!(r#"{{"sha256":"{sha}","version":"{version}"}}"#),
        );
    }

    if relaunch && cfg!(target_os = "macos") && Path::new("/usr/bin/open").is_file() {
        let _ = Command::new("/usr/bin/open")
            .arg("-n")
            .arg(&target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--apply-update") {
        run_apply_update(&args[i + 1..]);
        return;
    }
    motif_desktop_lib::run();
}
