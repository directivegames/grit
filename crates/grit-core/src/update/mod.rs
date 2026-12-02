//! Updates from the project's GitHub releases.
//!
//! [`check_now`] asks GitHub for the latest release. If it is newer,
//! [`download_and_install`] downloads the installer for this platform
//! (Windows setup exe, macOS disk image), checks it against the release's
//! `SHA256SUMS.txt`, and installs it (see [`install`]). The new version runs
//! after a restart ([`install::relaunch`]).
//!
//! Only copies installed from a release update themselves; a development
//! build only checks. Everything here blocks, so callers run it off the UI
//! thread.

pub mod github;
pub mod install;

use std::io::Read;
use std::time::Duration;

use semver::Version;

use github::Release;
use install::Install;

/// Largest download accepted (the installers are about 15 MB).
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

/// `owner/name` of the GitHub repository, from the crate's `repository`.
pub fn repo() -> &'static str {
    env!("CARGO_PKG_REPOSITORY")
        .trim_start_matches("https://github.com/")
        .trim_end_matches('/')
}

/// The running version. `GRIT_FAKE_VERSION` overrides it, to test updating
/// against a real release.
pub fn current_version() -> Version {
    std::env::var("GRIT_FAKE_VERSION")
        .ok()
        .and_then(|v| Version::parse(&v).ok())
        .unwrap_or_else(|| Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version"))
}

fn agent() -> ureq::Agent {
    // The operating system's certificate store, so that company proxies with
    // their own certificate authority work.
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(300)))
        .user_agent(concat!("grit/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Asks GitHub for the latest release; `Some` if it is newer than `current`.
pub fn check_now(current: &Version) -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", repo());
    let mut response = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            // Also what a private repository answers without a token.
            ureq::Error::StatusCode(404) => "no release has been published yet".to_string(),
            ureq::Error::StatusCode(403 | 429) => {
                "GitHub refused the request (rate limit); try again later".to_string()
            }
            e => format!("cannot reach GitHub: {e}"),
        })?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("cannot read GitHub's reply: {e}"))?;
    github::parse_latest(&body, current, github::asset_suffixes())
}

/// Downloads `release`'s installer and checksums, verifies, and installs
/// over `target`. `progress(done, total)` reports the download.
pub fn download_and_install(
    release: &Release,
    target: &Install,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), String> {
    let agent = agent();
    let sums = agent
        .get(&release.sums_url)
        .call()
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| format!("cannot download SHA256SUMS.txt: {e}"))?;
    let expected = github::checksum_for(&sums, &release.asset.name)
        .ok_or_else(|| format!("SHA256SUMS.txt does not list {}", release.asset.name))?;

    let mut response = agent
        .get(&release.asset.url)
        .call()
        .map_err(|e| format!("cannot download {}: {e}", release.asset.name))?;
    let total = response
        .body()
        .content_length()
        .unwrap_or(release.asset.size);
    if total > MAX_DOWNLOAD {
        return Err(format!(
            "{} is too large ({total} bytes)",
            release.asset.name
        ));
    }
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .reader();
    let mut bytes = Vec::with_capacity(total as usize);
    let mut buf = vec![0u8; 256 * 1024];
    let mut last = 0;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("download of {} failed: {e}", release.asset.name))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        // Report about every 2% (or 1 MB) rather than every read.
        let step = (total / 50).max(1 << 20);
        if bytes.len() as u64 - last >= step {
            last = bytes.len() as u64;
            progress(last, total);
        }
    }
    progress(bytes.len() as u64, total);

    install::verify(&bytes, &expected)?;
    install::install(target, &release.version.to_string(), &bytes)
}

/// `--update` on the command line: check, and install if newer.
pub fn update_cli() -> Result<(), String> {
    let current = current_version();
    println!("grit {current}: checking {} …", repo());
    let Some(release) = check_now(&current)? else {
        println!("Up to date.");
        return Ok(());
    };
    println!(
        "Version {} is available: {}",
        release.version, release.page_url
    );
    let target = install::locate()?;
    install::cleanup(&target);
    let mut shown = 0;
    download_and_install(&release, &target, |done, total| {
        let pct = (done * 100).checked_div(total).unwrap_or(0);
        if pct >= shown + 10 || done == total {
            shown = pct;
            println!("  downloaded {:.1} MB ({pct}%)", done as f64 / 1e6);
        }
    })?;
    if let Install::Setup { all_users, .. } = target {
        // The setup replaces this program, so it runs after we exit.
        install::start_setup(&release.version.to_string(), all_users, false)?;
        println!("The installer is installing {}.", release.version);
    } else {
        println!("Installed {}. Start grit again to use it.", release.version);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_comes_from_the_manifest() {
        assert_eq!(repo(), "directivegames/grit");
    }
}
