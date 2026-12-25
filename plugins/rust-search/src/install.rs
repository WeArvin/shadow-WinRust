use crate::*;

pub(crate) const TASK: &str = "rs-search";

pub(crate) fn ps(script: &str) -> Result<String, String> {
    let o = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .map_err(|e| winrust_common::tf!("cannot run powershell: {e}", "cannot run powershell: {e}", tw: "無法執行 PowerShell：{e}", uk: "не вдалося запустити powershell: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).into_owned())
    }
}

pub(crate) fn install_dir() -> std::path::PathBuf {
    std::path::Path::new(&env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into())).join("rs-search")
}

/// Registers and starts one boot task per drive. A drive whose task was disabled (Task Scheduler, `Disable-ScheduledTask`)
/// stays disabled and is not started: reinstalling or updating must not bring back a drive the user turned off.
pub(crate) fn task_script(drives: &[char], exe: &str, sid: &str) -> String {
    let list = drives.iter().map(|d| format!("'{d}'")).collect::<Vec<_>>().join(",");
    format!(
        "$off = @(Get-ScheduledTask -TaskName '{TASK}-*' -ErrorAction SilentlyContinue | Where-Object State -eq 'Disabled' | ForEach-Object TaskName); \
         Unregister-ScheduledTask -TaskName {TASK} -Confirm:$false -ErrorAction SilentlyContinue; \
         $t = New-ScheduledTaskTrigger -AtStartup; $t.Delay = 'PT3M'; \
         $s = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -Priority 7 -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1); \
         foreach ($d in {list}) {{ \
           $n = \"{TASK}-$d\"; \
           $a = New-ScheduledTaskAction -Execute '{exe}' -Argument \"-d $d --serve --allow {sid}\"; \
           Register-ScheduledTask -TaskName $n -Action $a -Trigger $t -Settings $s -User SYSTEM -RunLevel Highest -Force | Out-Null; \
           if ($off -contains $n) {{ Disable-ScheduledTask -TaskName $n | Out-Null; \"off $d\" }} else {{ Start-ScheduledTask -TaskName $n }} \
         }}"
    )
}

/// Runs `rs --serve` for every fixed NTFS drive at boot, as SYSTEM, from Program Files (admin-only writable:
/// a SYSTEM task must never run a binary from a user-writable folder). The installing user gets the pipes.
pub(crate) fn install() -> Result<(), String> {
    // the installer passes the signed-in user's SID when UAC was answered with another administrator
    let (sid, who) = match env::var(winrust_common::reg::SID_ENV).ok().filter(|s| winrust_common::reg::valid_sid(s)) {
        Some(sid) => (sid, String::new()),
        None => {
            let who = ps("whoami /user /fo csv /nh")?;
            (who.trim().rsplit('"').nth(1).unwrap_or("").to_string(), who) // "DOM\user","S-1-5-..."
        }
    };
    if !winrust_common::reg::valid_sid(&sid) {
        return Err(winrust_common::tf!("cannot determine your SID from: {who}", "cannot determine your SID from: {who}", tw: "無法從以下內容判斷你的 SID：{who}", uk: "не вдалося визначити ваш SID із: {who}"));
    }
    let drives = fixed_ntfs_drives();
    if drives.is_empty() {
        return Err(winrust_common::t!("no fixed NTFS drives found", "no fixed NTFS drives found", tw: "找不到使用 NTFS 的固定式磁碟機", uk: "не знайдено фіксованих дисків NTFS").into());
    }
    let _ = ps(&format!("Get-ScheduledTask -TaskName '{TASK}*' -ErrorAction SilentlyContinue | Stop-ScheduledTask; Start-Sleep 1"));
    let dir = install_dir();
    let dst = dir.join("rs.exe");
    let me = env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| winrust_common::tf!("{}: {e} (run as admin)", "{}: {e} (run as admin)", tw: "{}：{e}（請以系統管理員身分執行）", uk: "{}: {e} (запустіть від імені адміністратора)", dir.display()))?;
    if me.canonicalize().ok() != dst.canonicalize().ok() {
        std::fs::copy(&me, &dst).map_err(|e| winrust_common::tf!("copy to {}: {e}", "copy to {}: {e}", tw: "無法複製到 {}：{e}", uk: "копіювання до {}: {e}", dst.display()))?;
    }
    let off: Vec<String> = ps(&task_script(&drives, &dst.display().to_string(), &sid))?.lines().filter_map(|l| l.trim().strip_prefix("off ")).map(|d| format!("{d}:")).collect();
    let names: Vec<String> = drives.iter().map(|d| format!("{d}:")).filter(|d| !off.contains(d)).collect();
    println!("{}", winrust_common::tf!("installed to {} for {} and started; runs at every boot. Query with: rs <term>", "installed to {} for {} and started; runs at every boot. Query with: rs <term>", tw: "已安裝至 {}，並啟動 {} 的搜尋服務。服務會在每次開機時啟動。查詢方式：rs <關鍵字>", uk: "встановлено до {} для {} і запущено; запускається під час кожного завантаження. Запит: rs <term>", dst.display(), names.join(" ")));
    if !off.is_empty() {
        println!("{}", winrust_common::tf!("kept disabled: {}", "kept disabled: {}", tw: "維持停用：{}", uk: "залишено вимкненим: {}", off.join(" ")));
    }
    Ok(())
}

pub(crate) fn uninstall() -> Result<(), String> {
    ps(&format!("Get-ScheduledTask -TaskName '{TASK}*' -ErrorAction SilentlyContinue | ForEach-Object {{ Stop-ScheduledTask -InputObject $_; Unregister-ScheduledTask -InputObject $_ -Confirm:$false }}; Start-Sleep 1"))?;
    let _ = std::fs::remove_dir_all(install_dir());
    // the service's saved indexes live in SYSTEM's profile
    let _ = std::fs::remove_dir_all(PathBuf::from(env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\config\systemprofile\AppData\Local\rs-search"));
    println!("{}", winrust_common::t!("uninstalled", "uninstalled", tw: "已解除安裝", uk: "видалено"));
    Ok(())
}

