//! Stage implementations.
//!
//! On Windows 11 these call the real system tooling (pnputil, PowerShell
//! PnP/Windows Update Agent COM API, winget). On other platforms the same
//! interface runs a clearly labelled simulation so the UI can be developed,
//! reviewed and tested anywhere.

#[cfg(windows)]
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
#[cfg(windows)]
use std::process::{Command, Stdio};
use std::sync::Arc;

use crate::engine::{timestamp, wait_or_cancel, Emit, Snapshot};

fn emit_step(emit: &mut dyn Emit, local: f32, tag: &'static str, message: impl Into<String>, ok: bool) {
    emit.step(local, tag, message.into(), ok);
}

const DEMO_LOGS: [(&str, &str); 11] = [
    ("Stage 1", "Driver scan: detecting devices"),
    ("Stage 1", "Matching driver packages found"),
    ("Stage 1", "Drivers reinstalled"),
    ("Stage 2", "Windows Update: status checked"),
    ("Stage 2", "Installing updates"),
    ("Stage 2", "Windows Update complete"),
    ("Stage 3", "WinGet: reading package list"),
    ("Stage 3", "Updating packages"),
    ("Stage 3", "WinGet complete"),
    ("Log", "Preparing report"),
    ("Log", "Run complete"),
];

/// Deterministic simulation that mirrors the pacing and copy of the promo film.
pub fn run_demo_stage(stage: usize, emit: &mut dyn Emit, cancel: &Arc<std::sync::atomic::AtomicBool>) -> bool {
    let slice = match stage {
        0 => &DEMO_LOGS[0..3],
        1 => &DEMO_LOGS[3..6],
        2 => &DEMO_LOGS[6..9],
        _ => &DEMO_LOGS[9..11],
    };
    let steps = if stage == 3 { 2 } else { 12 };
    for i in 0..steps {
        if !wait_or_cancel(cancel, std::time::Duration::from_millis(110)) {
            return false;
        }
        let local = (i + 1) as f32 / steps as f32;
        let (tag, message) = slice[(i * slice.len() / steps).min(slice.len() - 1)];
        emit_step(emit,local, tag, message, true);
        if stage < 3 && i == steps - 1 {
            emit_step(emit,local, tag, slice[slice.len() - 1].1, true);
        }
    }
    true
}

#[cfg(not(windows))]
pub fn run_real_stage(stage: usize, emit: &mut dyn Emit, _cancel: &Arc<std::sync::atomic::AtomicBool>) -> bool {
    emit_step(emit,
        1.0,
        "System",
        "Native Windows commands are only available on Windows 11 – use demo mode here",
        false,
    );
    let _ = stage;
    false
}

#[cfg(windows)]
pub fn is_elevated() -> bool {
    Command::new("net")
        .args(["session"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

#[cfg(windows)]
pub fn run_real_stage(stage: usize, emit: &mut dyn Emit, cancel: &Arc<std::sync::atomic::AtomicBool>) -> bool {
    match stage {
        0 => drivers(emit),
        1 => windows_update(emit, cancel),
        2 => winget(emit),
        _ => true,
    }
}

#[cfg(windows)]
fn powershell_lines(script: &str) -> Vec<String> {
    let Ok(mut child) = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let clean = line.trim();
            if !clean.is_empty() {
                lines.push(clean.to_string());
            }
        }
    }
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let clean = line.trim();
            if !clean.is_empty() {
                lines.push(format!("ERROR: {clean}"));
            }
        }
    }
    let _ = child.wait();
    lines
}

#[cfg(windows)]
fn run_lines(program: &str, args: &[&str]) -> Vec<String> {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return Vec::new();
    };
    let mut raw = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut raw);
    }
    let text = String::from_utf8_lossy(&raw);
    let mut lines = Vec::new();
    for part in text.split(['\r', '\n']) {
        let clean = strip_ansi(part.trim());
        if !clean.is_empty() {
            lines.push(clean);
        }
    }
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let clean = line.trim().to_string();
            if !clean.is_empty() {
                lines.push(clean);
            }
        }
    }
    let _ = child.wait();
    lines
}

#[cfg(windows)]
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Stage 01: read the driver store, find problem devices, restart their PnP
/// device nodes and trigger a hardware rescan. Nothing is deleted blindly.
#[cfg(windows)]
fn drivers(emit: &mut dyn Emit) -> bool {
    emit_step(emit,0.05, "Drivers", "Reading driver store", true);
    let store = run_lines("pnputil", &["/enum-drivers"]);
    let count = store.iter().filter(|l| l.starts_with("Published Name")).count();
    emit_step(emit,
        0.25,
        "Drivers",
        format!("Driver store read: {count} packages"),
        true,
    );

    emit_step(emit,0.40, "Drivers", "Checking devices for problems", true);
    let script = r#"
$devices = Get-PnpDevice | Where-Object { $_.Status -in @('Error','Degraded','Unknown') -and $_.InstanceId }
$devices | Select-Object -First 40 FriendlyName, InstanceId, Status | ConvertTo-Json -Compress
"#;
    let lines = powershell_lines(script);
    let json = lines.iter().find(|l| l.starts_with('[') || l.starts_with('{')).cloned().unwrap_or_else(|| "[]".into());
    let devices: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap_or_default();
    let total = devices.len().max(1) as f32;
    let mut handled = 0usize;

    for (i, dev) in devices.iter().enumerate() {
        let name = dev["FriendlyName"].as_str().unwrap_or("Unbekanntes Gerät");
        let id = dev["InstanceId"].as_str().unwrap_or("");
        let status = dev["Status"].as_str().unwrap_or("Unknown");
        let local = 0.45 + 0.45 * (i as f32 + 1.0) / total;
        emit_step(emit,local, "Drivers", format!("{name} ({status}) – restarting device node"), true);
        let escaped = id.replace('\'', "''");
        let restart = format!(
            "try {{ Restart-PnpDevice -InstanceId '{escaped}' -Confirm:$false -ErrorAction Stop; Write-Output 'OK' }} catch {{ Write-Output \"FAIL: $($_.Exception.Message)\" }}"
        );
        let result = powershell_lines(&restart);
        let ok = result.iter().any(|l| l == "OK");
        handled += usize::from(ok);
        emit_step(emit,
            local,
            "Drivers",
            if ok { format!("{name}: restarted") } else { format!("{name}: restart not permitted") },
            ok,
        );
    }

    emit_step(emit,0.95, "Drivers", "Triggering hardware rescan", true);
    let scan = run_lines("pnputil", &["/scan-devices"]);
    let scan_ok = !scan.iter().any(|l| l.contains("ERROR") || l.contains("Fehler"));
    emit_step(emit,
        1.0,
        "Drivers",
        format!("Driver stage finished · {handled} device nodes restarted"),
        scan_ok,
    );
    scan_ok
}

/// Stage 02: Windows Update Agent COM API via PowerShell – scan, download,
/// install one update at a time, then check whether a reboot is pending.
#[cfg(windows)]
fn windows_update(emit: &mut dyn Emit, cancel: &Arc<std::sync::atomic::AtomicBool>) -> bool {
    emit_step(emit,0.05, "Update", "Contacting Windows Update Agent", true);
    let script = r#"
$ErrorActionPreference = 'Stop'
$session = New-Object -ComObject Microsoft.Update.Session
$searcher = $session.CreateUpdateSearcher()
$result = $searcher.Search("IsInstalled=0 and Type='Software'")
Write-Output "FOUND=$($result.Updates.Count)"
foreach ($u in $result.Updates) {
  Write-Output "TITLE=$($u.Title)"
  try {
    if (-not $u.EulaAccepted) { $u.AcceptEula() }
    if (-not $u.IsDownloaded) { $u.Download() }
    $coll = New-Object -ComObject Microsoft.Update.UpdateColl
    $coll.Add($u) | Out-Null
    $installer = $session.CreateUpdateInstaller()
    $installer.Updates = $coll
    $r = $installer.Install()
    Write-Output "OK=$($u.Title)|$($r.ResultCode)"
  } catch {
    Write-Output "FAIL=$($u.Title)|$($_.Exception.Message)"
  }
}
if (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending') {
  Write-Output 'REBOOT=yes'
} else {
  Write-Output 'REBOOT=no'
}
"#;

    let Ok(mut child) = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        emit_step(emit,1.0, "Update", "Could not start PowerShell", false);
        return false;
    };

    let mut found = 0usize;
    let mut done = 0usize;
    let mut failures = 0usize;
    let mut reboot = false;
    let mut all_ok = true;

    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = child.kill();
                return false;
            }
            let line = line.trim();
            if let Some(n) = line.strip_prefix("FOUND=") {
                found = n.parse().unwrap_or(0);
                emit_step(emit,0.15, "Update", format!("{found} pending updates found"), true);
                if found == 0 {
                    emit_step(emit,0.9, "Update", "Windows is already up to date", true);
                }
            } else if let Some(title) = line.strip_prefix("TITLE=") {
                emit_step(emit,0.2, "Update", format!("Queued: {title}"), true);
            } else if let Some(rest) = line.strip_prefix("OK=") {
                done += 1;
                let title = rest.split('|').next().unwrap_or("Update");
                let local = 0.25 + 0.65 * (done as f32 / found.max(done) as f32);
                emit_step(emit,local, "Update", format!("Installed: {title}"), true);
            } else if let Some(rest) = line.strip_prefix("FAIL=") {
                done += 1;
                failures += 1;
                all_ok = false;
                let local = 0.25 + 0.65 * (done as f32 / found.max(done) as f32);
                emit_step(emit,local, "Update", format!("Failed: {rest}"), false);
            } else if line == "REBOOT=yes" {
                reboot = true;
            } else if !line.is_empty() {
                emit_step(emit,0.5, "Update", line, false);
            }
        }
    }
    let _ = child.wait();
    emit_step(emit,
        0.97,
        "Update",
        if reboot { "A restart is required to finish updates" } else { "No restart required" },
        true,
    );
    emit_step(emit,
        1.0,
        "Update",
        format!("Windows Update complete · {done} processed, {failures} failed"),
        failures == 0,
    );
    all_ok
}

/// Stage 03: WinGet package upgrades.
#[cfg(windows)]
fn winget(emit: &mut dyn Emit) -> bool {
    emit_step(emit,0.05, "WinGet", "Reading installed WinGet packages", true);
    let version = run_lines("winget", &["--version"]);
    if version.is_empty() || version.iter().any(|l| l.contains("not recognized") || l.contains("nicht erkannt")) {
        emit_step(emit,1.0, "WinGet", "winget not found – install App Installer from Microsoft Store", false);
        return false;
    }
    emit_step(emit,0.15, "WinGet", format!("Using {}", version[0]), true);

    let output = run_lines(
        "winget",
        &[
            "upgrade",
            "--all",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ],
    );
    let mut step = 0usize;
    for line in output {
        let interesting = line.starts_with("Found ")
            || line.starts_with("Upgrading ")
            || line.starts_with("Installing ")
            || line.starts_with("Successfully installed")
            || line.starts_with("No available upgrades")
            || line.contains("failed")
            || line.contains("Fehler");
        if !interesting {
            continue;
        }
        step += 1;
        let local = (0.2 + (step as f32 * 0.06)).min(0.98);
        let ok = !line.to_lowercase().contains("failed") && !line.contains("Fehler");
        emit_step(emit,local, "WinGet", line, ok);
    }
    emit_step(emit,1.0, "WinGet", "WinGet stage finished", true);
    true
}

/// Writes the full text log next to the app data folder and returns its path.
pub fn write_report(snapshot: &Snapshot) -> String {
    let base = if cfg!(windows) {
        std::env::var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("SpeedWin")
            .join("reports")
    } else {
        std::env::temp_dir().join("speedwin-reports")
    };
    if std::fs::create_dir_all(&base).is_err() {
        return "Report could not be saved".into();
    }
    let file = base.join(format!("speedwin-{}.txt", timestamp()));
    match std::fs::write(&file, snapshot.text_report()) {
        Ok(()) => format!("Report saved: {}", file.display()),
        Err(_) => "Report could not be saved".into(),
    }
}
