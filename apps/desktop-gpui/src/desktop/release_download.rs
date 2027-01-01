//! Download only the installer selected from the project's release inventory.
use super::{Installer, RELEASE_PAGE, Result};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use tokio::sync::watch;

const MAX_INSTALLER: u64 = 2 * 1024 * 1024 * 1024;
const FAILED: &str = "Could not download the update from GitHub. Try again.";
const SAVE_FAILED: &str = "Could not save the update. Check your Downloads folder and free space.";
const INVALID: &str = "Update size or SHA-256 did not match GitHub. The download was discarded.";

impl Installer {
    fn url(&self) -> String {
        // The tag was parsed as a numbered beta, and the name matched a local
        // platform template. Never use a URL supplied by the release.
        format!("{RELEASE_PAGE}/download/{}/{}", self.tag, self.name)
    }

    pub(super) fn checksum(&self) -> Option<&str> {
        let hash = self.digest.as_deref()?.strip_prefix("sha256:")?;
        ((1..=MAX_INSTALLER).contains(&self.size)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(hash)
    }
}

fn asset_host(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
}

pub(super) async fn save(installer: Installer, progress: watch::Sender<u64>) -> Result<PathBuf> {
    let dir = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|dir| dir.join("Downloads")))
        .ok_or(SAVE_FAILED)?;
    std::fs::create_dir_all(&dir).map_err(|_| SAVE_FAILED)?;
    let http = super::release_client().map_err(|_| FAILED)?;
    save_from(&http, &installer.url(), &installer, &dir, progress).await
}

async fn save_from(
    http: &nuvio_net::HttpClient,
    start: &str,
    installer: &Installer,
    dir: &Path,
    progress: watch::Sender<u64>,
) -> Result<PathBuf> {
    let expected = installer.checksum().ok_or(INVALID)?;
    // It was downloaded before, and not run.
    let kept = dir.join(&installer.name);
    let size = kept.metadata().ok().map(|file| file.len());
    if size == Some(installer.size)
        && let Ok(mut file) = std::fs::File::open(&kept)
    {
        let mut hash = Sha256::new();
        let same = std::io::copy(&mut file, &mut hash).is_ok();
        if same && format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected) {
            return Ok(kept);
        }
    }
    let mut response = http
        .download_response(start, |url| url.as_str() == start || asset_host(url))
        .await
        .map_err(|_| FAILED)?;
    if response.content_length().is_some_and(|len| len != installer.size) {
        return Err(INVALID.into());
    }
    // A cancelled or failed transfer drops the temporary file. Publish the
    // verified bytes in the same directory without replacing an existing file.
    let mut file = tempfile::Builder::new()
        .prefix(".nuvio-")
        .suffix(".part")
        .tempfile_in(dir)
        .map_err(|_| SAVE_FAILED)?;
    let mut hash = Sha256::new();
    let mut bytes = 0;
    while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
        bytes += chunk.len() as u64;
        if bytes > installer.size {
            return Err(INVALID.into());
        }
        file.write_all(&chunk).map_err(|_| SAVE_FAILED)?;
        hash.update(&chunk);
        let percent = 100 * bytes / installer.size;
        if percent != *progress.borrow() {
            progress.send_replace(percent);
        }
    }
    if bytes != installer.size || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected) {
        return Err(INVALID.into());
    }
    file.as_file().sync_all().map_err(|_| SAVE_FAILED)?;
    let path = dir.join(&installer.name);
    file.persist_noclobber(&path).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            "A file with this name already exists in Downloads. Move it before retrying."
        } else {
            SAVE_FAILED
        }
    })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::super::{BetaVersion, Status, compare_releases};
    use super::*;
    use std::{io::Read, net::TcpListener};

    fn fixture() -> Installer {
        let releases = serde_json::json!([{
            "tag_name":"v1.0.0-beta.2","draft":false,"prerelease":true,
            "assets":[
                {"name":"gpui-release.json","size":10,"state":"uploaded"},
                {"name":"Nuvio-rs-1.0.0-beta.2-x64-Setup.exe","size":5,"state":"uploaded",
                 "digest":format!("sha256:{:x}", Sha256::digest(b"hello")),
                 "browser_download_url":"https://wrong.invalid/file"}
            ]
        }]);
        let status = compare_releases(
            &releases.to_string(),
            BetaVersion(1, 0, 0, 1),
            "windows",
            "x86_64",
            None,
        )
        .unwrap();
        let Status::Available(installer) = status else {
            panic!("no installer")
        };
        installer
    }

    #[test]
    fn only_project_downloads_and_github_asset_hosts_are_allowed() {
        let mut installer = fixture();
        assert_eq!(
            installer.url(),
            format!("{RELEASE_PAGE}/download/v1.0.0-beta.2/Nuvio-rs-1.0.0-beta.2-x64-Setup.exe")
        );
        let allowed = |raw| asset_host(&url::Url::parse(raw).unwrap());
        assert!(allowed(
            "https://release-assets.githubusercontent.com/file?signature=value"
        ));
        for url in [
            "http://release-assets.githubusercontent.com/file",
            "https://objects.githubusercontent.com:8888/file",
            "https://objects.githubusercontent.com.bad.invalid/file",
            "https://user@objects.githubusercontent.com/file",
            "https://127.0.0.1/file",
        ] {
            assert!(!allowed(url));
        }
        installer.size = MAX_INSTALLER + 1;
        assert!(installer.checksum().is_none());
        installer.size = 5;
        installer.digest = Some("sha256:invalid".into());
        assert!(installer.checksum().is_none());
        installer.digest = None;
        assert!(installer.checksum().is_none());
    }

    fn loopback() -> (TcpListener, String, nuvio_net::HttpClient) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let start = format!("http://{}/asset", server.local_addr().unwrap());
        let origin = start.clone();
        let guard = nuvio_net::target_guard::LocalTargetGuard::with_source(std::sync::Arc::new(move || {
            vec![origin.clone()]
        }));
        let http = nuvio_net::HttpClient::guarded_no_redirect(Default::default(), &guard).unwrap();
        (server, start, http)
    }

    #[tokio::test]
    async fn cancelling_an_incomplete_transfer_removes_the_partial_file() {
        let (server, start, http) = loopback();
        let (end, hold) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            let (mut client, _) = server.accept().unwrap();
            let mut request = [0; 1024];
            assert!(client.read(&mut request).unwrap() > 0);
            write!(client, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhe").unwrap();
            let _ = hold.recv_timeout(std::time::Duration::from_secs(8));
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let (progress, mut seen) = watch::channel(0);
        let work = tokio::spawn(async move { save_from(&http, &start, &fixture(), &path, progress).await });
        seen.changed().await.unwrap();
        assert_eq!(*seen.borrow(), 40);
        work.abort();
        assert!(work.await.unwrap_err().is_cancelled());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        drop(end);
        worker.join().unwrap();
    }

    #[tokio::test]
    async fn only_complete_verified_downloads_are_published_and_never_overwrite() {
        let (server, start, http) = loopback();
        let worker = std::thread::spawn(move || {
            for body in ["wrong", "tiny", "too long", "hello", "hello"] {
                let (mut client, _) = server.accept().unwrap();
                let mut request = [0; 1024];
                assert!(client.read(&mut request).unwrap() > 0);
                write!(client, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}").unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let item = fixture();
        let (progress, seen) = watch::channel(0);
        let run = || save_from(&http, &start, &item, dir.path(), progress.clone());
        for _ in 0..3 {
            assert_eq!(run().await.unwrap_err(), INVALID);
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
        let path = run().await.unwrap();
        assert_eq!(path, dir.path().join(item.name.as_str()));
        assert_eq!(std::fs::read(&path).unwrap(), b"hello");
        assert_eq!(*seen.borrow(), 100);
        // The same one is not fetched again: the server would not answer.
        assert_eq!(run().await.unwrap(), path);
        std::fs::write(&path, "original").unwrap();
        assert!(run().await.is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"original");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        worker.join().unwrap();
    }
}
