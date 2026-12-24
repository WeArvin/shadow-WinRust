# Shadow fork of WinRust — phase 1 hardening

This fork (`WeArvin/shadow-WinRust`, branch `shadow-hardening`, based on upstream
`HuhDept/WinRust` @ `a290e412`) exists to make WinRust safe enough to install on one
specific machine: a Windows Unity development PC that is also reached remotely over
SSH/Tailscale, whose power settings (display off / sleep / hibernate = never) must
not be undone. It is not a general-purpose release.

A deep audit and bug hunt of upstream found 131 findings (1 critical, 32 high,
74 medium, 24 low). Phase 1 fixes the critical bug, the data-loss and
half-broken-Windows high-severity bugs, and the weaknesses that matter on that PC.
The rest is deferred to phase 2 (summary at the end) and is avoided meanwhile by the
safe install profile below.

## What was fixed (by bug-hunt ID)

### Data loss
- **A4-18 (critical)** — app-store project names can no longer normalize to the
  store root (`...`, trailing dots/spaces, reserved device names rejected);
  recursive delete only ever targets a canonicalized direct child of the store
  root, and a planted junction is unlinked, never followed.
- **A3-01/A3-02/A3-03/A3-04** — rs-du disk cleaner: wipe roots come from known
  folders, not the elevated environment; roots that are drive roots, home or
  system folders, or reparse points (at the root or any ancestor) are refused;
  items are re-checked against the scan-time cutoff immediately before deletion;
  TEMP-type wipes keep anything touched within a day.
- **A2-02** — cross-volume move deletes the source only after size, exact mtime
  (filesystem-aware tolerance) and byte-identical contents are verified.
- **A2-04** — copy/ZIP report skipped folder junctions instead of plain success;
  move refuses source deletion when links were skipped.
- **A2-01** — redo of a Recycle-Bin delete recycles the file undo actually
  restored, not a newer file that took its name.
- **A4-20** — store `extract_zip` validates every entry before writing (hostile
  names, duplicates/case collisions, junction write-through refused).

### Half-broken Windows
- **A1-01** — install/remove abort dependent steps after a failed prerequisite;
  topbar cannot be removed while rust-explorer is installed and rust-explorer
  cannot disable Explorer unless topbar is installed *and running*.
- **A1-04/A1-05/A1-06** — partial uninstall is an error, not success; the
  journal/ARP/update-task teardown runs only after verified full removal;
  rust-search journal is replayed last; a missing debloat/taskmgr exe surfaces an
  error and never deletes the copy needed to undo.
- **A1-02** — auto-update stage 2 is decided from state (`plugins.txt` vs
  `version.txt`), not a message substring, so a partial update no longer stalls
  forever; the watcher hands over to the new image after a self-swap.

### Security / weakness hardening
- **A4-01 + open() hole** — script mods need a declared `open` permission;
  web opens only to declared hosts; document opens use an allowlist judged on
  the canonicalized target (trailing dot/space and symlink disguises fail).
- **A4-02 (partial)** — `open()`/`say()` are paced per mod, registrations are
  capped, and the consent dialog lists registrations.
- **A3-32** — PEAP-MSCHAPv2 Wi-Fi profiles validate the server certificate
  (system trust + pinned server name); validation is never silently disabled.
- **A3-22** — Task Manager re-verifies process identity (creation time + image)
  on the same handle before kill/suspend/priority; PID reuse cannot kill an
  unrelated process.
- **A3-25** — Game/Work profiles only touch the current session/user, confirm
  first, close gracefully, and never kill or throttle protected processes:
  `sshd`, Tailscale, Unity/UnityHub/shader compilers/Bee and licensing helpers.
- **A3-28** — system tools are spawned by absolute System32 path in
  taskmgr/settings/rs-du, not by bare name.
- **A2-16** — ReShell saver and topbar Energy Saver save the prior power
  plan/overlay before switching and restore exactly that on off; a custom
  never-sleep plan comes back untouched (Balanced is only a legacy fallback).
- **Hosts block** — Unity Ads domains are no longer blocked (Unity Editor and
  ad testing on a dev machine); re-applying refreshes an existing hosts block.
- **Auto-update default** — fresh installs default to **notify-only**; silent
  auto-update is an explicit opt-in. Existing installs keep their setting.
- **purge/debloat** — require a second explicit confirmation (GUI danger dialog,
  CLI `--confirm-cleanup` on top of `--yes`); never part of Recommended.

## Deliberate changes vs upstream
- Notify-only update default (above) — upstream defaults to silent.
- Unity Ads hosts unblocked (above).
- Mod `open()` permission grammar (`open`, `open:host …`) — upstream mods that
  call `open()` without declaring it will now be refused; no shipped mod does.
- Cleaner ignores custom `TEMP` outside the profile/Windows folders and skips
  legitimately redirected profiles whose ancestors are junctions (safe failure).
- PEAP setup now asks for the RADIUS server name and refuses without one.

## Build
`.github/workflows/shadow-build.yml` builds on `windows-latest` (manual dispatch
or push to `shadow-hardening`): zh-TW and ADR-0001 checks, `scripts/build-all.ps1`,
`scripts/check.ps1` (clippy warnings = errors + tests), then uploads
`plugin-launcher.exe` with its SHA-256 as the `WinRust-shadow` artifact. The
binary that gets installed must be that CI artifact, hash-verified — never a
locally built or upstream-downloaded exe.

## Safe install profile (this PC)
1. Create a restore point first (and confirm System Protection is on); note the
   current power plan/timeouts and that SSH + Tailscale answer.
2. Install **Recommended components only** (disk analysis, photo viewer,
   Settings). No shell replacement (topbar/rust-explorer), no rust-search, no
   wintools, no mods, no debloat, **never purge** in phase 1.
3. Keep auto-update on notify-only.
4. After install, verify: taskbar/desktop normal, SSH login works, Tailscale
   connected, power plan/timeouts unchanged, Unity opens the project.
5. Only after days of clean use, consider adding components one at a time,
   re-verifying after each.

## Rollback
- Installer first page → **Remove WinRust**, or Settings → Apps → WinRust →
  Uninstall. With the A1-04/05/06 fixes, a partial removal now reports an error
  and keeps the journal, so repeating the uninstall can finish the job.
- If the screen is ever left without taskbar/desktop:
  Ctrl+Alt+Del → Task Manager → Run new task → `explorer.exe`, then run the
  installer and Remove WinRust.
- Restore point from step 1 is the last resort.

## Deferred to phase 2 (known, avoided by the profile above)
Remaining high-severity findings include: preset `WINRUST_SID` trust (A1-07),
multi-user/session blindness in the installer (A1-10), update swap crash window
(A1-14), shell overlay supervision (A2-08), cleaner scope on shared PCs and
default `target`-dir deletion (A3-05/A3-06), crafted-NTFS MFT robustness and
hardlink indexing (A3-11/A3-12), search pipe DoS (A3-16), mod `expand`
keystroke buffer (A4-08), consent-dialog spoofing (A4-12), elevated mod
installation (A4-13) and app-store install confirmation (A4-17), plus the
medium/low tail. Until phase 2, do not install mods from untrusted sources,
do not use the app store, and keep the shell/search replacements off this PC.

## Verification status
Phase-1 fixes were written and reviewed on Linux; the Windows crates do not build
there and no Rust toolchain was available, so **nothing here is proven until the
shadow-build CI run compiles, lints and tests it on Windows**. New regression
tests were added for every fix area for that CI run. Live behaviour on this PC
is verified only at install time, step by step, with rollback ready.

CI note: the fork's phase-1 verification runs through the upstream `build`
workflow on the pull request into this fork's `main` (the separate
shadow-build workflow file could not be pushed by the GitHub App, which
lacks workflows permission). Merging that PR produces the installer artifact
from the `main` push.

## Phase 2 hardening (2026-12-24)
Research and audit first (RustSec/OSV dependency check, unsafe/unwrap counts,
clippy/CI practice), then fixes, all with regression tests:
- **A1-07** preset `WINRUST_SID` can no longer aim per-user changes at another
  account: the installer settles or removes it from the detected session, and
  task/profile paths read the detected session, not the environment.
- **A1-14** update swap crash window: sweep restores a stranded `.old` when the
  target is missing instead of deleting the only copy; staged copies and
  version/plugins markers are synced (temp + rename) before they count.
- **A1-08** debloat/purge spawn system tools by absolute System32 path.
- **A3-05/A3-06** cleaner: other users' profiles are out of scope for project
  and big-old items; `target` folders are Ask-only like `node_modules`, never
  default-deleted; unreadable folders count as busy, not idle; ProgramData,
  Recovery, System Volume Information and $Recycle.Bin are excluded.
- **A3-11** MFT parser rejects implausible record/cluster geometry, uses
  checked/saturating arithmetic and caps its capacity hint, so a crafted NTFS
  volume cannot panic it or force a giant allocation.
- **A3-16** search pipe: silent clients time out instead of holding all 8
  instances, fragmented requests are read whole, replies are capped at 8 MiB
  on both sides, and a non-reading client has its write cancelled after 10 s.
- **A4-13** an elevated launcher refuses mod/app install, removal and startup
  commands; mods never run as admin.
- **A4-12** consent text is sanitised and capped (bidi/control stripped,
  startup lines highlighted first), so a mod cannot push its permissions
  off-screen or spoof a checked badge.
- **A4-08** expand keystroke buffer clears on foreground change, after 5 s
  idle and on reload; classic Win32 password fields are never recorded
  (browser/UIA password fields remain a known gap); triggers are capped and
  listed in consent.
- **A4-02 remainder** `search` (query access) and `widget` are now real
  declared permissions; shipped mods declare them. Note: two shipped mods are
  in `mods/verified.txt`; their header edits change their hashes, so checked
  installs refuse them until the owner re-signs (fail-closed, by design).
- **A4-17** app-store install shows a confirmation with manifest
  name/version/author/repo/description/permissions/download host and warns the
  app runs with user rights; the unconditional "Reviewed" badge is gone;
  removal confirms and surfaces errors; name/category/author are pinned.
- Dependency check: one RustSec advisory touches the tree
  (curve25519-dalek 4.1.3 AVX-512 backend). Verified not exposed here: no
  AVX-512 feature is enabled and CI builds for generic x86-64; production use
  is signature verification only. Re-check if target flags ever change.

Still deferred, avoided by the safe profile: A1-10 multi-user installer
blindness, A2-08 shell overlay supervision, the
medium/low tail, blanket pedantic/unwrap lints (328 unwraps, 1,775 unsafe
blocks with 4 SAFETY comments — ratchet per touched crate, not big-bang), and
`overflow-checks` in release (panic=abort makes it a crash-risk tradeoff to
measure first). Do not install mods from untrusted sources and keep the
shell replacement off this PC until those land.

## Search + task manager round (2026-12-24)

- **A3-12** hardlink indexing fixed: the MFT parser keeps every `$FILE_NAME`
  of a record (DOS 8.3 aliases dropped), the search index stores extra link
  names as their own searchable paths (snapshot format v2; v1 snapshots are
  rebuilt), the initial scan reads the raw MFT so all links are indexed, and
  the USN tail follows `HARD_LINK_CHANGE` (reconciling the record's names
  from its MFT record) and `RENAME_OLD_NAME` (one name removed, other links
  stay). Regression tests cover multi-link search, rename/delete of one link,
  promotion, snapshot roundtrip and reconcile.
- Lag fix: `rust-settings` and `winrust-common` now build with
  `opt-level = 3` like topbar (software GDI/GDI+ redraws whole windows per
  animation frame; size optimisation was the wrong trade there).
