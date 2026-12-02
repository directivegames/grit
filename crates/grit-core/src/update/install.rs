//! Installing a downloaded release over the running copy.
//!
//! - Windows: the release's setup exe (Inno Setup,
//!   `platform/windows/installer.iss`). Only copies the installer put in
//!   place update themselves: the downloaded setup runs silently in the same
//!   mode (just me, or all users, which asks for administrator rights) after
//!   the app quits, and with `/RELAUNCH=yes` starts the app again.
//! - macOS: the release's disk image. It is mounted, `grit.app` is copied
//!   next to the running bundle with `ditto`, and the running bundle is
//!   renamed aside and replaced in one rename; the old bundle is deleted on
//!   the next start. Any failure puts it back.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The installed copy that an update replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    /// Windows: the folder the installer put `grit.exe` in, and whether it
    /// installed for all users.
    Setup { dir: PathBuf, all_users: bool },
    /// macOS: the `.app` bundle.
    Bundle(PathBuf),
}

/// What Inno Setup leaves next to the program: how an installed copy is told
/// from a bare exe.
const UNINSTALLER: &str = "unins000.exe";

/// Next to the bundle while it is being replaced (macOS).
const STAGING: &str = ".grit-update";
const OLD_BUNDLE: &str = ".grit-old.app";

/// Finds the installed copy this process runs from. An error says why it
/// cannot update itself (a development build, a bare exe).
pub fn locate() -> Result<Install, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the program: {e}"))?;
    let exe = dunce::canonicalize(&exe).unwrap_or(exe);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    locate_from(&exe, local.as_deref(), |dir| {
        dir.join(UNINSTALLER).is_file()
    })
}

/// `local_appdata`: the user's `%LOCALAPPDATA%` (Windows), under which a
/// just-me install lives. `installed(dir)`: the installer put the copy in `dir`.
fn locate_from(
    exe: &Path,
    local_appdata: Option<&Path>,
    installed: impl Fn(&Path) -> bool,
) -> Result<Install, String> {
    if cfg!(target_os = "macos") {
        // …/grit.app/Contents/MacOS/grit
        let bundle = exe
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .filter(|b| b.extension().is_some_and(|e| e == "app"))
            .ok_or(
                "this copy is not an app bundle; download the new version from the \
                 release page instead",
            )?;
        Ok(Install::Bundle(bundle.to_path_buf()))
    } else {
        let not_installed = "this copy was not installed with the installer; download the \
                             new version from the release page instead";
        let dir = exe.parent().filter(|d| installed(d)).ok_or(not_installed)?;
        let lower = |p: &Path| p.to_string_lossy().to_lowercase();
        let just_me = local_appdata.is_some_and(|l| lower(dir).starts_with(&lower(l)));
        Ok(Install::Setup {
            dir: dir.to_path_buf(),
            all_users: !just_me,
        })
    }
}

/// Checks the download against the SHA-256 from `SHA256SUMS.txt`.
pub fn verify(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    let actual: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(format!(
            "the download is damaged (SHA-256 {actual}, expected {expected_hex})"
        ))
    }
}

/// Where the downloaded setup for `version` waits for the restart.
fn setup_path(version: &str) -> PathBuf {
    std::env::temp_dir().join(format!("grit-{version}-setup.exe"))
}

/// Installs the release `version` from its downloaded installer: on
/// Windows, saves the setup for [`relaunch`] (or [`start_setup`]) to run;
/// on macOS, replaces the bundle from the disk image.
pub fn install(target: &Install, version: &str, download: &[u8]) -> Result<(), String> {
    match target {
        Install::Setup { .. } => {
            let path = setup_path(version);
            fs::write(&path, download).map_err(|e| format!("cannot save {}: {e}", path.display()))
        }
        Install::Bundle(bundle) => install_bundle(bundle, download),
    }
}

/// Deletes what a previous update left behind. Errors are ignored: the
/// setup that started this process may still be running.
pub fn cleanup(target: &Install) {
    match target {
        Install::Setup { .. } => {
            for entry in fs::read_dir(std::env::temp_dir())
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("grit-") && name.ends_with("-setup.exe") {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Install::Bundle(bundle) => {
            if let Some(parent) = bundle.parent() {
                let _ = fs::remove_dir_all(parent.join(OLD_BUNDLE));
                let _ = fs::remove_dir_all(parent.join(STAGING));
            }
        }
    }
}

/// Starts the new version `version` (after [`install`]); the caller then
/// quits. On Windows this runs the setup, which installs and then starts
/// the app.
pub fn relaunch(target: &Install, version: &str) -> Result<(), String> {
    match target {
        Install::Setup { all_users, .. } => start_setup(version, *all_users, true),
        Install::Bundle(bundle) => std::process::Command::new("open")
            .arg("-n")
            .arg(bundle)
            .spawn()
            .map(drop)
            .map_err(|e| format!("cannot start the new version: {e}")),
    }
}

/// Runs the downloaded setup for `version` without waiting for it (it
/// replaces this program, so the caller quits). `relaunch`: start the app
/// afterwards.
pub fn start_setup(version: &str, all_users: bool, relaunch: bool) -> Result<(), String> {
    std::process::Command::new(setup_path(version))
        .args(setup_args(all_users, relaunch))
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot start the installer: {e}"))
}

/// The setup's command line. It keeps the folder and tasks of the installed
/// copy (Inno Setup reads them from the uninstall entry).
fn setup_args(all_users: bool, relaunch: bool) -> Vec<&'static str> {
    let mut args = vec![
        "/SILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/SP-",
        if all_users {
            "/ALLUSERS"
        } else {
            "/CURRENTUSER"
        },
    ];
    if relaunch {
        args.push("/RELAUNCH=yes");
    }
    args
}

/// Mounts the disk image, copies its app next to `bundle` and swaps it in.
#[cfg(target_os = "macos")]
fn install_bundle(bundle: &Path, dmg: &[u8]) -> Result<(), String> {
    use std::process::Command;

    let parent = bundle.parent().ok_or("the app has no parent folder")?;
    let app_name = bundle.file_name().ok_or("the app has no name")?.to_owned();
    let staging = parent.join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot write to {}: {e}", parent.display()))?;
    let fail = |e: String| {
        let _ = fs::remove_dir_all(&staging);
        e
    };
    let scratch = std::env::temp_dir().join(format!("grit-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let mount = scratch.join("mount");
    fs::create_dir_all(&mount).map_err(|e| fail(format!("{}: {e}", scratch.display())))?;
    let image = scratch.join("update.dmg");
    let result = (|| {
        fs::write(&image, dmg).map_err(|e| format!("cannot save the disk image: {e}"))?;
        run(Command::new("hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-readonly",
                "-noautoopen",
                "-mountpoint",
            ])
            .arg(&mount)
            .arg(&image))?;
        // ditto keeps permissions, symbolic links and the code signature.
        let copied = run(Command::new("ditto")
            .arg(mount.join("grit.app"))
            .arg(staging.join("grit.app")));
        if run(Command::new("hdiutil").arg("detach").arg(&mount)).is_err() {
            let _ = run(Command::new("hdiutil")
                .args(["detach", "-force"])
                .arg(&mount));
        }
        copied
    })();
    let _ = fs::remove_dir_all(&scratch);
    result.map_err(fail)?;

    let new_app = staging.join("grit.app");
    if !new_app.join("Contents/Info.plist").is_file() {
        return Err(fail("the disk image has no grit.app".into()));
    }
    let old = parent.join(OLD_BUNDLE);
    let _ = fs::remove_dir_all(&old);
    fs::rename(bundle, &old)
        .map_err(|e| fail(format!("cannot replace {}: {e}", bundle.display())))?;
    if let Err(e) = fs::rename(&new_app, parent.join(&app_name)) {
        let _ = fs::rename(&old, bundle);
        return Err(fail(format!("cannot replace {}: {e}", bundle.display())));
    }
    let _ = fs::remove_dir_all(&staging);
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn install_bundle(_: &Path, _: &[u8]) -> Result<(), String> {
    Err("app bundles update only on macOS".into())
}

/// Runs a command; its error output becomes the error.
#[cfg(target_os = "macos")]
fn run(cmd: &mut std::process::Command) -> Result<(), String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_sha256() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert!(verify(b"", empty).is_ok());
        assert!(verify(b"", &empty.to_uppercase()).is_ok());
        assert!(verify(b"x", empty).unwrap_err().contains("damaged"));
    }

    #[test]
    fn setup_command_line() {
        assert_eq!(
            setup_args(false, false),
            [
                "/SILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/SP-",
                "/CURRENTUSER"
            ]
        );
        assert_eq!(setup_args(true, true)[4..], ["/ALLUSERS", "/RELAUNCH=yes"]);
    }

    #[test]
    fn locating() {
        if cfg!(target_os = "macos") {
            let exe = Path::new("/Applications/grit.app/Contents/MacOS/grit");
            assert_eq!(
                locate_from(exe, None, |_| false),
                Ok(Install::Bundle("/Applications/grit.app".into()))
            );
            assert!(locate_from(Path::new("/usr/local/bin/grit"), None, |_| false).is_err());
        } else if cfg!(windows) {
            let local = Path::new(r"C:\Users\me\AppData\Local");
            let mine = Path::new(r"C:\Users\Me\AppData\Local\Programs\grit\grit.exe");
            assert!(
                locate_from(mine, Some(local), |_| false)
                    .unwrap_err()
                    .contains("not installed with the installer")
            );
            assert_eq!(
                locate_from(mine, Some(local), |_| true),
                Ok(Install::Setup {
                    dir: r"C:\Users\Me\AppData\Local\Programs\grit".into(),
                    all_users: false
                })
            );
            let everyone = Path::new(r"C:\Program Files\grit\grit.exe");
            assert_eq!(
                locate_from(everyone, Some(local), |_| true),
                Ok(Install::Setup {
                    dir: r"C:\Program Files\grit".into(),
                    all_users: true
                })
            );
        }
    }

    #[test]
    fn saves_the_setup_and_cleans_up() {
        let target = Install::Setup {
            dir: std::env::temp_dir(),
            all_users: false,
        };
        let version = format!("0.0.0-test.{}", std::process::id());
        install(&target, &version, b"setup").unwrap();
        assert_eq!(fs::read(setup_path(&version)).unwrap(), b"setup");
        cleanup(&target);
        assert!(!setup_path(&version).exists());
    }

    /// A disk image like the release's, made with hdiutil.
    #[cfg(target_os = "macos")]
    #[test]
    fn replaces_bundle_from_disk_image() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let bundle = dir.join("grit.app");
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        fs::write(bundle.join("Contents/Info.plist"), b"old").unwrap();
        fs::write(bundle.join("Contents/MacOS/grit"), b"old bin").unwrap();

        let content = dir.join("image");
        let new_app = content.join("grit.app/Contents/MacOS");
        fs::create_dir_all(&new_app).unwrap();
        fs::write(content.join("grit.app/Contents/Info.plist"), b"new").unwrap();
        fs::write(new_app.join("grit"), b"new bin").unwrap();
        fs::set_permissions(new_app.join("grit"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(content.join("README.txt"), b"readme").unwrap();
        let dmg = dir.join("test.dmg");
        run(Command::new("hdiutil")
            .args([
                "create",
                "-volname",
                "grit test",
                "-fs",
                "HFS+",
                "-format",
                "UDZO",
                "-srcfolder",
            ])
            .arg(&content)
            .arg(&dmg))
        .unwrap();

        let target = Install::Bundle(bundle.clone());
        assert!(install(&target, "9.9.9", b"not a disk image").is_err());
        assert_eq!(
            fs::read(bundle.join("Contents/Info.plist")).unwrap(),
            b"old"
        );

        install(&target, "9.9.9", &fs::read(&dmg).unwrap()).unwrap();
        let bin = bundle.join("Contents/MacOS/grit");
        assert_eq!(fs::read(&bin).unwrap(), b"new bin");
        let mode = fs::metadata(&bin).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "executable bit");
        assert!(dir.join(OLD_BUNDLE).is_dir());
        assert!(!dir.join(STAGING).exists());
        cleanup(&target);
        assert!(!dir.join(OLD_BUNDLE).exists());
    }
}
