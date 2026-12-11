// Grit as the updater (dg-update) and the packager (dg-dist) know it.
// Included by the app and by xtask. Installed copies look for these names:
// see "The contract with installed copies" in the dg-app-kit README before
// changing any of them.
dg_update::app_spec! {
    name: "grit",
    env: "GRIT",
    bundle: "grit.app",
    inno_app_id: "{351F3F1B-F46E-4422-96C7-53A0D42D3C03}",
    // Releases before Apple-silicon-only builds had one universal disk image.
    legacy_suffixes: &["-macos-universal.dmg"],
    // A newer release shows in the status bar within minutes.
    recheck: Some(std::time::Duration::from_secs(5 * 60)),
}
