//! Default component selection for the installer window and `install all`.

pub(crate) const RUST_EXPLORER: &str = "rust-explorer";

pub(crate) fn selected_by_default(name: &str, installed: bool) -> bool {
    name != RUST_EXPLORER || installed
}

/// Resolve explicit names and "all" in installer table order, regardless of the argument order.
pub(crate) fn install_order<'a, I: Iterator<Item = usize>>(
    names: &[&'a str],
    defaults: impl Fn() -> I,
    find: impl Fn(&str) -> Option<usize>,
) -> Result<Vec<usize>, &'a str> {
    let mut indices = Vec::new();
    for &name in names {
        if name == "all" {
            indices.extend(defaults());
        } else {
            indices.push(find(name).ok_or(name)?);
        }
    }
    indices.sort_unstable();
    indices.dedup();
    Ok(indices)
}

/// What the window's button does with the switches: (to remove, to install). A switch says "I want this installed", so
/// only the difference is touched. `rows` is in install order; removal runs backwards (rust-explorer before topbar).
pub(crate) fn plan(rows: &[usize], installed: impl Fn(usize) -> bool, wanted: impl Fn(usize) -> bool) -> (Vec<usize>, Vec<usize>) {
    let remove = rows.iter().rev().copied().filter(|&i| installed(i) && !wanted(i)).collect();
    let install = rows.iter().copied().filter(|&i| !installed(i) && wanted(i)).collect();
    (remove, install)
}

/// A switch that drags another along: rust-explorer needs topbar (on pulls topbar on, topbar off pulls rust-explorer off).
pub(crate) fn linked(name: &str, on: bool) -> Option<(&'static str, bool)> {
    match (name, on) {
        (RUST_EXPLORER, true) => Some(("topbar", true)),
        ("topbar", false) => Some((RUST_EXPLORER, false)),
        _ => None,
    }
}

/// The earlier step of the same job that blocks this one, if it failed (A1-01): rust-explorer must not be
/// installed over a topbar that just failed to install, and topbar must not be removed while the
/// rust-explorer removal that had to go first failed — either leaves the session with no bar and no shell.
/// `failed` holds (name, install?) of the steps that already failed in this job.
pub(crate) fn blocked_by(name: &str, install: bool, failed: &[(&str, bool)]) -> Option<&'static str> {
    match (name, install) {
        (RUST_EXPLORER, true) if failed.contains(&("topbar", true)) => Some("topbar"),
        ("topbar", false) if failed.contains(&(RUST_EXPLORER, false)) => Some(RUST_EXPLORER),
        _ => None,
    }
}

/// Which installed plugins `update all` refreshes: bulk components only, never extras (debloat/purge would re-apply).
pub(crate) fn updatable_all(plugins: impl IntoIterator<Item = (usize, bool, bool, bool)>) -> Vec<usize> {
    plugins.into_iter().filter(|&(_, has_actions, bulk, installed)| has_actions && bulk && installed).map(|(i, ..)| i).collect()
}

/// Whether `update <plugin>` must require `--yes` and print the plugin's warning first.
pub(crate) fn update_needs_yes(bulk: bool) -> bool {
    !bulk
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum UpdateAction { Confirm, RefreshPurge, RefreshDebloat, Install }

pub(crate) fn update_action(name: &str, bulk: bool, yes: bool) -> UpdateAction {
    if update_needs_yes(bulk) && !yes { return UpdateAction::Confirm; }
    // These installers invoke --apply. An update may replace the tool but must not run it.
    match name {
        "purge" => UpdateAction::RefreshPurge,
        "debloat" => UpdateAction::RefreshDebloat,
        _ => UpdateAction::Install,
    }
}

/// Purge (irreversible app removal) and debloat (system-wide service/policy changes) need an extra
/// explicit confirmation beyond the ordinary install confirmation, in the window and on the CLI
/// (`--confirm-cleanup`). They are extras, so Recommended / `install all` never include them.
pub(crate) fn cleanup_needs_confirm(name: &str) -> bool {
    matches!(name, "purge" | "debloat")
}

/// The window's "Recommended" choice: the tools that replace nothing. (the ones to add, true when all of them are
/// already there and the list is the installed ones instead).
pub(crate) fn safe_plan<'a>(components: impl IntoIterator<Item = (usize, &'a str, bool)>) -> (Vec<usize>, bool) {
    let mut add = Vec::new();
    let mut installed = Vec::new();
    for (index, name, is_installed) in components {
        if matches!(name, "wiztree" | "photoview" | "rust-settings") {
            if is_installed {
                installed.push(index);
            } else {
                add.push(index);
            }
        }
    }
    if add.is_empty() { (installed, true) } else { (add, false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_order_expands_defaults_and_deduplicates_in_table_order() {
        let plugins = ["rust-search", "topbar", RUST_EXPLORER, "purge"];
        let defaults = || [0, 1].into_iter();
        let find = |name: &str| plugins.iter().position(|&plugin| plugin == name);
        assert_eq!(install_order(&[RUST_EXPLORER, "all", "topbar"], defaults, find), Ok(vec![0, 1, 2]));
        assert_eq!(install_order(&["purge", "unknown"], defaults, find), Err("unknown"));
    }

    #[test]
    fn plan_touches_only_the_difference() {
        // 0 installed+wanted, 1 installed+unwanted, 2 new+wanted, 3 new+unwanted, 4 installed+unwanted
        let inst = [true, true, false, false, true];
        let want = [true, false, true, false, false];
        let (rm, add) = plan(&[0, 1, 2, 3, 4], |i| inst[i], |i| want[i]);
        assert_eq!(rm, vec![4, 1]); // backwards
        assert_eq!(add, vec![2]);
    }

    #[test]
    fn explorer_and_topbar_go_together() {
        assert_eq!(linked(RUST_EXPLORER, true), Some(("topbar", true)));
        assert_eq!(linked("topbar", false), Some((RUST_EXPLORER, false)));
        assert_eq!(linked("topbar", true), None);
    }

    #[test]
    fn fresh_install_does_not_replace_explorer_by_default() {
        assert!(!selected_by_default(RUST_EXPLORER, false));
        assert!(selected_by_default("topbar", false));
        assert!(selected_by_default("rust-search", false));
    }

    #[test]
    fn existing_rust_explorer_is_selected_for_gui_updates() {
        assert!(selected_by_default(RUST_EXPLORER, true));
    }

    #[test]
    fn recommended_only_adds_the_tools_that_replace_nothing() {
        let names = [
            "rust-search", "rtaskmgr-win32", "topbar", RUST_EXPLORER, "wiztree", "photoview",
            "rust-settings", "debloat", "purge", "future-plugin",
        ];
        let plan = |installed: &[usize]| safe_plan(
            names.into_iter().enumerate().map(|(i, name)| (i, name, installed.contains(&i)))
        );
        assert_eq!(plan(&[]), (vec![4, 5, 6], false));
        assert_eq!(plan(&[0, 1, 2, 3, 4, 7, 8]), (vec![5, 6], false));
        assert_eq!(plan(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]), (vec![4, 5, 6], true));
    }

    #[test]
    fn a_failed_prerequisite_blocks_the_dependent_step() {
        // install: explorer after a failed topbar install is blocked, anything else is not
        assert_eq!(blocked_by(RUST_EXPLORER, true, &[("topbar", true)]), Some("topbar"));
        assert_eq!(blocked_by(RUST_EXPLORER, true, &[("wiztree", true)]), None);
        assert_eq!(blocked_by(RUST_EXPLORER, true, &[]), None);
        // remove: topbar after a failed explorer removal is blocked
        assert_eq!(blocked_by("topbar", false, &[(RUST_EXPLORER, false)]), Some(RUST_EXPLORER));
        assert_eq!(blocked_by("topbar", false, &[(RUST_EXPLORER, true)]), None);
        // the prerequisite itself and unrelated steps are never blocked by the pair
        assert_eq!(blocked_by("topbar", true, &[(RUST_EXPLORER, true)]), None);
        assert_eq!(blocked_by(RUST_EXPLORER, false, &[("topbar", false)]), None);
    }

    #[test]
    fn explicit_cleanup_updates_never_apply_cleanup() {
        use UpdateAction::*;
        for (name, action) in [("purge", RefreshPurge), ("debloat", RefreshDebloat)] {
            assert_eq!(update_action(name, false, false), Confirm);
            assert_eq!(update_action(name, false, true), action);
        }
        assert_eq!(update_action("topbar", true, false), Install);
        assert_eq!(update_action("extra", false, false), Confirm);
        assert_eq!(update_action("extra", false, true), Install);
    }

    #[test]
    fn cleanup_needs_extra_confirmation_and_is_never_recommended() {
        assert!(cleanup_needs_confirm("purge"));
        assert!(cleanup_needs_confirm("debloat"));
        assert!(!cleanup_needs_confirm("topbar"));
        assert!(!cleanup_needs_confirm("wiztree"));
        // Recommended adds only the tools that replace nothing, cleanup included in the input or not
        let names = ["debloat", "purge", "wiztree", "photoview", "rust-settings"];
        let (add, _) = safe_plan(names.into_iter().enumerate().map(|(i, n)| (i, n, false)));
        assert_eq!(add, vec![2, 3, 4]);
    }

    #[test]
    fn update_all_skips_non_bulk_extras_and_single_extra_needs_yes() {
        // (index, has_actions, bulk, installed)
        let plugins = [
            (0, true, true, true),    // bulk installed -> updated
            (1, true, true, false),   // bulk not installed -> skipped
            (2, false, true, true),   // stub -> skipped
            (3, true, false, true),   // debloat / purge installed -> skipped by `update all`
        ];
        assert_eq!(updatable_all(plugins), vec![0]);
        assert!(!update_needs_yes(true));
        assert!(update_needs_yes(false));
    }
}
