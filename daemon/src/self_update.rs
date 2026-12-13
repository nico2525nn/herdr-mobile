//! Self-update for the daemon: `GET /v1/daemon/update` compares this build's
//! release tag with the project's GitHub releases, `POST /v1/daemon/update/run`
//! installs the newest one over the running binary and exits so systemd
//! restarts it (the installer's unit has `Restart=always`).
//!
//! A pre-release build follows pre-releases; a release build follows
//! releases only. The tarball is checked against the SHA-256 digest GitHub
//! publishes for each asset and must run `--help` before it replaces
//! anything.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::{info, warn};

const RELEASES_URL: &str = "https://api.github.com/repos/nico2525nn/herdr-mobile/releases?per_page=30";
const ASSET: &str = "herdr-mobile-daemon-linux-x86_64.tar.gz";
/// The GitHub API allows 60 unauthenticated calls an hour; Settings opens
/// often, so one answer serves for a while.
const CHECK_TTL: Duration = Duration::from_secs(10 * 60);

/// The release tag this binary was built from (`build.rs`), e.g. `v2.8.0-beta.6`.
pub const CURRENT: &str = env!("DAEMON_RELEASE");

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    /// Running as a systemd service that restarts it after an update.
    pub supervised: bool,
    pub error: Option<String>,
}

#[derive(Clone)]
struct Release {
    tag: String,
    url: String,
    digest: String,
}

/// The last release check: when, and the newer release (or the error).
type Checked = Option<(Instant, Result<Option<Release>, String>)>;

#[derive(Default)]
pub struct SelfUpdater {
    checked: Mutex<Checked>,
    running: AtomicBool,
}

impl SelfUpdater {
    pub async fn status(&self) -> Status {
        let latest = self.latest().await;
        let (latest, error) = match latest {
            Ok(release) => (release, None),
            Err(error) => (None, Some(error)),
        };
        Status {
            current: CURRENT.to_owned(),
            // Releases carry a linux-x86_64 daemon only: elsewhere an offer
            // could never install.
            update_available: installable() && latest.as_ref().is_some_and(|release| newer(CURRENT, &release.tag)),
            latest: latest.map(|release| release.tag),
            supervised: restart_exit_code().await.is_some(),
            error,
        }
    }

    /// Installs the newest release and schedules the exit; returns its tag.
    pub async fn run(&self) -> Result<String> {
        let Some(exit_code) = restart_exit_code().await else {
            bail!("the daemon is not a systemd service that restarts, so nothing would start the new one; update it with install.sh");
        };
        if !installable() {
            bail!("releases carry a linux-x86_64 daemon only; build this host's daemon from source");
        }
        if self.running.swap(true, AtomicOrdering::SeqCst) {
            bail!("an update is already running");
        }
        let result = self.install(exit_code).await;
        if result.is_err() {
            self.running.store(false, AtomicOrdering::SeqCst);
        }
        result
    }

    async fn install(&self, exit_code: i32) -> Result<String> {
        *self.checked.lock().await = None;
        let release = self.latest().await.map_err(|error| anyhow!(error))?.context("no release found")?;
        if !newer(CURRENT, &release.tag) {
            bail!("already on {CURRENT}");
        }
        let exe = std::env::current_exe().context("locating the running binary")?;
        let target = release.clone();
        // Download, check and swap off the runtime threads (blocking I/O).
        let installed = tokio::task::spawn_blocking(move || install_blocking(&target, &exe)).await.context("update task")?;
        installed?;
        info!(from = CURRENT, to = %release.tag, "daemon updated; restarting");
        tokio::spawn(async move {
            // Let the response reach the phone first.
            tokio::time::sleep(Duration::from_millis(800)).await;
            std::process::exit(exit_code);
        });
        Ok(release.tag)
    }

    async fn latest(&self) -> Result<Option<Release>, String> {
        let mut checked = self.checked.lock().await;
        if let Some((at, result)) = checked.as_ref() {
            if at.elapsed() < CHECK_TTL {
                return result.clone();
            }
        }
        let result = fetch_releases().await.map(|releases| pick(&releases, CURRENT)).map_err(|error| format!("{error:#}"));
        if let Err(error) = &result {
            warn!("daemon release check failed: {error}");
        }
        *checked = Some((Instant::now(), result.clone()));
        result
    }
}

/// The exit code that makes systemd start this daemon again, or `None`
/// when it is not the main process of a unit that restarts. An inherited
/// `INVOCATION_ID` or a systemd subreaper parent proved nothing: a daemon
/// started from a shell inside some other unit saw both (measured).
async fn restart_exit_code() -> Option<i32> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let unit = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?.rsplit('/').next()?.to_owned();
    if !unit.ends_with(".service") {
        return None;
    }
    for scope in [&["--user"][..], &[][..]] {
        let out = Command::new("systemctl").args(scope).args(["show", &unit, "-p", "MainPID", "-p", "Restart"]).output().await.ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let field = |key: &str| text.lines().find_map(|line| line.strip_prefix(key)).map(str::trim).map(str::to_owned);
        if field("MainPID=").and_then(|pid| pid.parse::<u32>().ok()) != Some(std::process::id()) {
            continue;
        }
        return match field("Restart=").as_deref() {
            Some("always" | "on-success") => Some(0),
            Some("on-failure" | "on-abnormal") => Some(75),
            _ => None,
        };
    }
    None
}

fn installable() -> bool {
    std::env::consts::ARCH == "x86_64" && std::env::consts::OS == "linux"
}

async fn fetch_releases() -> Result<Value> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "15", "-H", "Accept: application/vnd.github+json", RELEASES_URL])
        .output()
        .await
        .context("running curl")?;
    if !out.status.success() {
        bail!("GitHub releases request failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    serde_json::from_slice(&out.stdout).context("parsing GitHub releases")
}

/// The newest published release with a daemon tarball that `current` may
/// move to: pre-releases only for a pre-release build.
fn pick(releases: &Value, current: &str) -> Option<Release> {
    // An untagged build ("unknown", e.g. a source build) follows releases only.
    let follow_pre = parse(current).is_some_and(|(_, pre)| !pre.is_empty());
    releases
        .as_array()?
        .iter()
        .filter(|release| !release["draft"].as_bool().unwrap_or(false))
        .filter(|release| follow_pre || !release["prerelease"].as_bool().unwrap_or(false))
        .filter_map(|release| {
            let tag = release["tag_name"].as_str()?;
            parse(tag)?;
            let asset = release["assets"].as_array()?.iter().find(|asset| asset["name"].as_str() == Some(ASSET))?;
            Some(Release {
                tag: tag.to_owned(),
                url: asset["browser_download_url"].as_str()?.to_owned(),
                // No digest, no candidate: the download is never installed unchecked.
                digest: asset["digest"].as_str().and_then(|digest| digest.strip_prefix("sha256:")).map(str::to_owned)?,
            })
        })
        .max_by(|a, b| compare(&a.tag, &b.tag))
}

fn install_blocking(release: &Release, exe: &Path) -> Result<()> {
    let dir = exe.parent().context("binary has no directory")?;
    // Same directory as the binary: the final rename never crosses filesystems.
    let work = dir.join(format!(".herdr-mobile-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).context("creating the download directory")?;
    let result = install_into(release, &work, exe);
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn install_into(release: &Release, work: &Path, exe: &Path) -> Result<()> {
    use std::process::Command;
    let tarball = work.join(ASSET);
    let status = Command::new("curl")
        .args(["-fsSL", "--retry", "2", "--connect-timeout", "10", "--max-time", "180", "-o"])
        .arg(&tarball)
        .arg(&release.url)
        .status()
        .context("running curl")?;
    if !status.success() {
        bail!("downloading {} failed", release.url);
    }
    let bytes = std::fs::read(&tarball).context("reading the download")?;
    {
        use sha2::{Digest, Sha256};
        let expected = &release.digest;
        let actual = hex::encode(Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("download digest mismatch: expected {expected}, got {actual}");
        }
    }
    let status = Command::new("tar").arg("-xzf").arg(&tarball).arg("-C").arg(work).status().context("running tar")?;
    if !status.success() {
        bail!("unpacking the release failed");
    }
    let fresh: PathBuf = work.join("herdr-mobile-daemon");
    let ok = Command::new(&fresh).arg("--help").output().map(|out| out.status.success()).unwrap_or(false);
    if !ok {
        bail!("the downloaded daemon does not run on this host");
    }
    let staged = exe.with_extension("new");
    std::fs::copy(&fresh, &staged).context("staging the new binary")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).context("marking it executable")?;
    }
    std::fs::rename(&staged, exe).context("replacing the running binary")?;
    Ok(())
}

/// `vX.Y.Z` or `vX.Y.Z-ident.N`: numbers, then pre-release identifiers.
fn parse(tag: &str) -> Option<(Vec<u64>, Vec<String>)> {
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    let (core, pre) = match tag.split_once('-') {
        Some((core, pre)) => (core, pre.split('.').map(str::to_owned).collect()),
        None => (tag, Vec::new()),
    };
    let numbers: Vec<u64> = core.split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    // `alpha.N`, `beta.N`, `rc.N` only: the `-pre1`/`-pre2` tags predate the
    // SemVer naming and would sort after every beta.
    let valid_pre = pre.is_empty()
        || (pre.len() == 2 && matches!(pre[0].as_str(), "alpha" | "beta" | "rc") && pre[1].parse::<u64>().is_ok());
    (numbers.len() == 3 && valid_pre).then_some((numbers, pre))
}

/// SemVer precedence: a pre-release sorts before its release; identifiers
/// compare numerically when both are numbers.
fn compare(a: &str, b: &str) -> Ordering {
    let (Some((a_core, a_pre)), Some((b_core, b_pre))) = (parse(a), parse(b)) else {
        return parse(a).is_some().cmp(&parse(b).is_some());
    };
    a_core.cmp(&b_core).then_with(|| match (a_pre.is_empty(), b_pre.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a_pre.iter().zip(&b_pre) {
                let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    _ => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
            a_pre.len().cmp(&b_pre.len())
        }
    })
}

fn newer(current: &str, candidate: &str) -> bool {
    parse(current).is_none() || compare(candidate, current) == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn semver_precedence_puts_betas_before_their_release() {
        assert!(newer("v2.8.0-beta.5", "v2.8.0-beta.6"));
        assert!(newer("v2.8.0-beta.10", "v2.8.0-rc.1"));
        assert!(newer("v2.8.0-rc.1", "v2.8.0"));
        assert!(!newer("v2.8.0", "v2.8.0-beta.9"));
        assert!(!newer("v2.8.0-beta.10", "v2.8.0-beta.9"), "numeric, not lexical");
        assert!(newer("unknown", "v2.8.0"), "an untagged build may always update");
        assert!(parse("v2.8.0-pre2").is_none(), "pre-SemVer tags are never candidates");
    }

    #[test]
    fn a_release_build_ignores_pre_releases_and_assetless_releases() {
        let asset = |tag: &str| json!({"name": ASSET, "browser_download_url": format!("https://x/{tag}"), "digest": "sha256:ab"});
        let releases = json!([
            {"tag_name": "v2.9.0-beta.1", "prerelease": true, "assets": [asset("b")]},
            {"tag_name": "v2.8.1", "prerelease": false, "assets": []},
            {"tag_name": "v2.8.0", "prerelease": false, "assets": [asset("a")]},
            {"tag_name": "v3.0.0", "draft": true, "assets": [asset("d")]},
        ]);
        assert_eq!(pick(&releases, "v2.7.0").map(|r| r.tag), Some("v2.8.0".into()));
        let beta = pick(&releases, "v2.8.0-beta.5").unwrap();
        assert_eq!((beta.tag.as_str(), beta.digest.as_str()), ("v2.9.0-beta.1", "ab"));
        assert_eq!(pick(&releases, "unknown").map(|r| r.tag), Some("v2.8.0".into()), "an untagged build skips pre-releases");
        let undigested = json!([{"tag_name": "v9.0.0", "assets": [{"name": ASSET, "browser_download_url": "https://x/9"}]}]);
        assert!(pick(&undigested, "v2.8.0").is_none(), "no digest, no install");
    }
}
