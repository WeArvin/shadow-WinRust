use super::*;

/// Leftovers of earlier swaps whose program has exited since. A `.old` with no target beside it is restored, not
/// deleted: a crash between the swap's two renames left it as the only working copy (A1-14, `swap::sweep_leftovers`).
pub(super) fn sweep() {
    let names = PAYLOAD.iter().map(|(n, _)| *n).chain(["WinRust.exe"]);
    let mut dirs: Vec<PathBuf> = names.flat_map(targets).filter_map(|t| t.parent().map(Path::to_path_buf)).collect();
    dirs.sort();
    dirs.dedup();
    for d in &dirs {
        swap::sweep_leftovers(d);
    }
    let _ = fs::remove_dir_all(home().join("update")); // legacy fixed staging dir
}

pub(super) fn sync_arp_version(version: &str) {
    let v = version.trim().trim_start_matches('v');
    if !v.is_empty() {
        let _ = run("reg", &["add", ARP, "/v", "DisplayVersion", "/t", "REG_SZ", "/d", v, "/f"]);
    }
}

pub(super) fn run_self_apply() -> Result<String, String> {
    let o = Command::new(self_exe()).args(["autoupdate", "apply"]).creation_flags(0x0800_0000).output().map_err(|e| format!("autoupdate apply: {e}"))?;
    let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
    if o.status.success() {
        return Ok(out);
    }
    // Older releases (such as v0.8.7) do not have `autoupdate apply` yet: fall back to `autoupdate`,
    // which runs `from_self()` once `UpdateLock` has been released.
    if o.status.code() == Some(2) || out.contains("usage:") || err.contains("usage:") {
        let fb = Command::new(self_exe()).arg("autoupdate").creation_flags(0x0800_0000).output().map_err(|e| format!("autoupdate fallback: {e}"))?;
        let fb_out = String::from_utf8_lossy(&fb.stdout).trim().to_string();
        let fb_err = String::from_utf8_lossy(&fb.stderr).trim().to_string();
        return if fb.status.success() {
            Ok(fb_out)
        } else if !fb_out.is_empty() {
            Err(fb_out)
        } else if !fb_err.is_empty() {
            Err(fb_err)
        } else {
            Err(format!("autoupdate fallback: exit {}", fb.status))
        };
    }
    if !out.is_empty() {
        Err(out)
    } else if !err.is_empty() {
        Err(err)
    } else {
        Err(format!("autoupdate apply: exit {}", o.status))
    }
}

/// Stage 2 invoked synchronously by a freshly swapped `WinRust.exe` so embedded plugins apply right away.
pub(crate) fn autoupdate_apply() -> Result<String, String> {
    let work = home().join(format!("update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let r = from_self(&work);
    let _ = fs::remove_dir_all(&work);
    sync_updater_presence(&self_exe());
    if autoupdate_enabled() && PLUGINS.iter().any(|p| (p.installed)()) {
        let _ = register_watch_task();
    }
    r
}

/// `autoupdate`: one check. Each file is on its own: a failed download leaves the others updated and itself as it was.
/// Only the version explicitly approved by the user may override the scheduled update preference.
pub(crate) fn autoupdate(approved: Option<&str>) -> Result<String, String> {
    if approved.is_none() && !autoupdate_enabled() {
        return Ok(t!("автообновление отключено", "autoupdate: disabled", ja: "自動更新: 無効", pt: "autoupdate: desativado", zh: "自动更新：已禁用", tw: "自動更新：已停用", uk: "автооновлення: вимкнено").into());
    }
    let Some(lock) = UpdateLock::acquire() else {
        return Ok(t!("обновление уже выполняется", "autoupdate: already running", ja: "自動更新: 実行中です", pt: "autoupdate: já em execução", zh: "自动更新：正在运行", tw: "自動更新：正在執行中", uk: "автооновлення: уже виконується").into());
    };
    sweep();
    // an older release left WinRust Disk in the real WizTree's folder (#410): move it to its own before anything else
    if wz_old_install() {
        match wz_install() {
            Ok(()) => log(&format!("autoupdate: WinRust Disk -> {}", wz_dir().display())),
            Err(e) => log(&format!("autoupdate: WinRust Disk: {e}")),
        }
    }
    let work = home().join(format!("update-{}", std::process::id())); // under Program Files: a normal user cannot swap a file between check and copy
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let r = check(&work, approved);
    // A1-02: stage 2 is decided from the markers on disk, not from stage 1's message text. A partial
    // run that swapped WinRust.exe but failed another file leaves version.txt behind; the later run
    // that completes it no longer lists WinRust.exe, yet plugins.txt != version.txt still hands over
    // to the new self. A failed stage 2 is likewise retried on the next run for the same reason.
    let marker = |f: &str| fs::read_to_string(home().join(f)).unwrap_or_default();
    let (version_txt, plugins_txt) = (marker("version.txt"), marker("plugins.txt"));
    if marker_outdated(current(), &version_txt) {
        sync_arp_version(&version_txt);
    }
    let _ = fs::remove_dir_all(&work);
    // Release UpdateLock before invoking the newly swapped WinRust.exe so legacy releases (like v0.8.7)
    // that fall back to `WinRust.exe autoupdate` can acquire the mutex cleanly.
    drop(lock);
    let own = if stage2_via_self(&version_txt, &plugins_txt, current(), running_is_self_exe(), is_standalone_updater()) {
        run_self_apply()
    } else if approved.is_some() && r.is_err() {
        Ok(String::new())
    } else if is_standalone_updater() {
        // Standalone updater never overwrites plugins with its own (possibly dev) payload.
        Ok(String::new())
    } else {
        let w2 = home().join(format!("update-self-{}", std::process::id()));
        let _ = fs::create_dir_all(&w2);
        let out = from_self(&w2);
        let _ = fs::remove_dir_all(&w2);
        out
    };
    for r in [&r, &own] {
        match r {
            Ok(m) if m.is_empty() => {}
            Ok(m) => log(&format!("autoupdate: {m}")),
            Err(e) => log(&tf!("autoupdate: ОШИБКА {e}", "autoupdate: ERROR {e}", ja: "自動更新: エラー {e}", pt: "autoupdate: ERRO {e}", zh: "autoupdate: 错误 {e}", es: "actualización automática: ERROR {e}", de: "autoupdate: FEHLER {e}", fr: "mise à jour automatique : ERREUR {e}", tr: "autoupdate: HATA {e}", tw: "autoupdate：錯誤 {e}", uk: "autoupdate: ПОМИЛКА {e}")),
        }
    }
    let outcome = combine_outcomes(r, own);
    if outcome.is_ok() {
        sync_updater_presence(&self_exe());
        save_state(None, outcome.as_deref().unwrap_or("Up to date"));
    } else if let Err(e) = &outcome {
        save_state(None, &i18n::install::friendly_update_error(e));
    }
    outcome
}

/// A release may ship WinRust.exe alone (the plugins ride inside it). Once the auto-updater has put such a release in
/// (version.txt is this copy's own version), this copy replaces installed plugins that differ from the ones it carries,
/// once per version (plugins.txt). A plugin updated by hand afterwards (`update`, a dev build) is left alone.
pub(super) fn from_self(work: &Path) -> Result<String, String> {
    let own = format!("v{}", env!("CARGO_PKG_VERSION"));
    let read = |f: &str| fs::read_to_string(home().join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
    let me = env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    if read("version.txt") != own || read("plugins.txt") == own || me != self_exe().canonicalize().ok() {
        return Ok(String::new());
    }
    let (mut done, mut errs) = (vec![], vec![]);
    for (name, bytes) in PAYLOAD.iter() {
        let sha = sha256_hex(bytes);
        let mut stale = vec![];
        let mut read_err = false;
        for t in targets(name) {
            match needs_update(name, &t, &sha) {
                Ok(true) => stale.push(t),
                Ok(false) => {}
                Err(e) => {
                    errs.push(e);
                    read_err = true;
                }
            }
        }
        if read_err || stale.is_empty() {
            continue;
        }
        let tmp = work.join(name);
        match fs::write(&tmp, bytes).map_err(|e| format!("{name}: {e}")).and_then(|_| apply_targets(&tmp, &stale, &put)) {
            Ok(()) => done.push(*name),
            Err(e) => errs.push(e),
        }
    }
    let msg = if done.is_empty() { String::new() } else { tf!("{own}: обновлено {}", "{own}: updated {}", ja: "{own}: {} を更新しました", pt: "{own}: atualizado {}", zh: "{own}：已更新 {}", es: "{own}: actualizado {}", de: "{own}: {} aktualisiert", fr: "{own} : {} mis à jour", tr: "{own}: {} güncellendi", tw: "{own}：已更新 {}", uk: "{own}: оновлено {}", done.join(", ")) };
    if errs.is_empty() {
        // failed files are retried on the next run; a marker that could not be recorded is an error too, so the
        // retry (plugins.txt still behind version.txt) is visible instead of silently looping
        swap::write_marker(&home().join("plugins.txt"), &own).map_err(|e| format!("{msg}; {e}"))?;
        sync_arp_version(&own);
        Ok(msg)
    } else { Err(format!("{msg}; {}", errs.join("; "))) }
}

