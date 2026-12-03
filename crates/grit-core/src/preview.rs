//! What a changed file looks like, not only how its text changed: the two
//! versions of a file, read in full, and the system's thumbnail of a file.
//!
//! Versions are read with `git cat-file --filters`, so Git LFS files and
//! line-ending filters give the same bytes a checkout would.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use gix::ObjectId;
use sha2::{Digest as _, Sha256};

use crate::diff::FileChange;
use crate::status::{self, FileState, StatusEntry};

/// Versions bigger than this are not read for a preview.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// How grit can show a file besides its diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Markdown,
    Html,
    /// A picture GPUI can draw.
    Image,
    /// A file whose thumbnail says more than its diff: PDF, Office, design
    /// files, video, fonts. Some of these git still diffs as text.
    Document,
    /// Anything else. The system may have a thumbnail for it when it is binary.
    Other,
}

impl Kind {
    /// The kind of `path`, from its extension.
    pub fn of(path: &str) -> Kind {
        let ext = path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "md" | "markdown" | "mdown" | "mkd" => Kind::Markdown,
            "html" | "htm" | "xhtml" => Kind::Html,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff" | "ico" => {
                Kind::Image
            }
            "pdf" | "psd" | "ai" | "eps" | "sketch" | "fig" | "xd" | "doc" | "docx" | "xls"
            | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "key" | "pages" | "numbers"
            | "mp4" | "mov" | "avi" | "mkv" | "webm" | "wmv" | "mp3" | "wav" | "flac" | "ttf"
            | "otf" | "woff" | "woff2" | "heic" | "avif" | "raw" | "dng" | "cr2" | "nef" => {
                Kind::Document
            }
            _ => Kind::Other,
        }
    }

    /// A name for the settings file, where the Diff or Preview pick is kept.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Markdown => "markdown",
            Kind::Html => "html",
            Kind::Image => "image",
            Kind::Document => "document",
            Kind::Other => "other",
        }
    }
}

/// Where one version of a file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    /// The file in the work folder.
    WorkFolder(String),
    /// The staged file.
    Index(String),
    /// The file in the last commit.
    Head(String),
    /// A blob from a commit, with the path it had there.
    Blob { id: ObjectId, path: String },
}

impl Version {
    pub fn path(&self) -> &str {
        match self {
            Version::WorkFolder(p) | Version::Index(p) | Version::Head(p) => p,
            Version::Blob { path, .. } => path,
        }
    }
}

/// The version before a change and the one after. A new file has no
/// `before`, a deleted file no `after`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    pub before: Option<Version>,
    pub after: Option<Version>,
}

/// The two sides of a local change, the same two its diff compares: the last
/// commit and the staged file when `staged`, else the staged file and the
/// work folder.
pub fn local_versions(entry: &StatusEntry, staged: bool) -> Versions {
    let path = entry.path.clone();
    let old = entry.old_path.clone().unwrap_or_else(|| path.clone());
    let (before, after) = match (staged, entry.state) {
        (false, FileState::Untracked) => (None, Some(Version::WorkFolder(path))),
        (false, FileState::Deleted) => (Some(Version::Index(path)), None),
        // A conflict has no single staged version.
        (false, FileState::Conflicted) => (
            Some(Version::Head(path.clone())),
            Some(Version::WorkFolder(path)),
        ),
        (false, _) => (
            Some(Version::Index(path.clone())),
            Some(Version::WorkFolder(path)),
        ),
        (true, FileState::Added) => (None, Some(Version::Index(path))),
        (true, FileState::Deleted) => (Some(Version::Head(path)), None),
        (true, _) => (Some(Version::Head(old)), Some(Version::Index(path))),
    };
    Versions { before, after }
}

/// The two sides of a file a commit changed.
pub fn commit_versions(change: &FileChange) -> Versions {
    let old_path = change
        .old_path
        .clone()
        .unwrap_or_else(|| change.path.clone());
    let blob = |id: ObjectId, path: String| (!id.is_null()).then_some(Version::Blob { id, path });
    Versions {
        before: blob(change.old_id, old_path),
        after: blob(change.new_id, change.path.clone()),
    }
}

/// The file at `path`, a git path with `/`, in the work folder `repo`, with
/// the system's own separators. Windows' shell does not take `/`.
pub fn work_file(repo: &Path, path: &str) -> PathBuf {
    path.split('/')
        .filter(|part| !part.is_empty())
        .fold(repo.to_path_buf(), |file, part| file.join(part))
}

/// Reads one version in full.
pub fn read(repo: &Path, version: &Version) -> Result<Vec<u8>> {
    let data = match version {
        Version::WorkFolder(path) => {
            let file = work_file(repo, path);
            let len = std::fs::metadata(&file)
                .with_context(|| format!("cannot read {}", file.display()))?
                .len();
            if len > MAX_BYTES as u64 {
                bail!("{path} is too large to preview");
            }
            std::fs::read(&file).with_context(|| format!("cannot read {}", file.display()))?
        }
        Version::Index(path) => cat_file(repo, &[&format!(":0:{path}")])?,
        Version::Head(path) => cat_file(repo, &[&format!("HEAD:{path}")])?,
        Version::Blob { id, path } => {
            cat_file(repo, &[&format!("--path={path}"), &id.to_string()])?
        }
    };
    if data.len() > MAX_BYTES {
        bail!("{} is too large to preview", version.path());
    }
    Ok(data)
}

fn cat_file(repo: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut full = vec!["cat-file", "--filters"];
    full.extend_from_slice(args);
    status::git(repo, &full, None)
}

/// A file on disk that holds `version`: the work folder file itself, or a
/// copy in the temp folder with the same name, so the system knows its type.
pub fn on_disk(repo: &Path, version: &Version) -> Result<PathBuf> {
    if let Version::WorkFolder(path) = version {
        return Ok(work_file(repo, path));
    }
    let data = read(repo, version)?;
    write_temp(version.path(), &data)
}

/// Saves `data` as a file named like `path` in grit's temp folder. Equal
/// contents share a folder, so showing a version again writes nothing.
pub fn write_temp(path: &str, data: &[u8]) -> Result<PathBuf> {
    let hash = Sha256::digest(data);
    let folder: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let name = path.rsplit('/').next().unwrap_or(path);
    let dir = std::env::temp_dir()
        .join("grit")
        .join("preview")
        .join(folder);
    let file = dir.join(name);
    if !file.exists() {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        std::fs::write(&file, data).with_context(|| format!("cannot write {}", file.display()))?;
    }
    Ok(file)
}

/// `1234567` → `1.2 MB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut size = bytes as f64 / 1024.;
    let mut unit = 0;
    while size >= 1024. && unit < UNITS.len() - 1 {
        size /= 1024.;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

/// The system's picture of a file, as PNG bytes.
#[derive(Debug, Clone)]
pub struct Thumbnail {
    pub png: Vec<u8>,
    /// The file type's icon: the system has no thumbnail for the file itself.
    pub icon: bool,
}

/// Asks the system for a thumbnail of `file`, about `size` pixels on its long
/// side: Windows' shell (what Explorer shows) or macOS Quick Look. `None`
/// when there is none.
pub fn thumbnail(file: &Path, size: u32) -> Result<Option<Thumbnail>> {
    platform::thumbnail(file, size)
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    use anyhow::{Result, bail};
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
    };
    use windows::core::HSTRING;

    use super::Thumbnail;

    pub fn thumbnail(file: &Path, size: u32) -> Result<Option<Thumbnail>> {
        // SAFETY: COM is set up for this thread and taken down again only if
        // this call set it up. Every handle made here is freed here.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let result = shell_image(file, size);
            if com.is_ok() {
                CoUninitialize();
            }
            result
        }
    }

    unsafe fn shell_image(file: &Path, size: u32) -> Result<Option<Thumbnail>> {
        let path = HSTRING::from(file.as_os_str());
        let factory: IShellItemImageFactory = unsafe { SHCreateItemFromParsingName(&path, None)? };
        let side = size as i32;
        for (flags, icon) in [(SIIGBF_THUMBNAILONLY, false), (SIIGBF_ICONONLY, true)] {
            let Ok(bitmap) = (unsafe { factory.GetImage(SIZE { cx: side, cy: side }, flags) })
            else {
                continue;
            };
            let pixels = unsafe { read_bitmap(bitmap) };
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            let (width, height, rgba) = pixels?;
            return Ok(Some(Thumbnail {
                png: super::encode_png(width, height, &rgba)?,
                icon,
            }));
        }
        Ok(None)
    }

    /// The bitmap's pixels as straight RGBA, top row first.
    unsafe fn read_bitmap(bitmap: HBITMAP) -> Result<(u32, u32, Vec<u8>)> {
        let mut info = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ(bitmap.0),
                size_of::<BITMAP>() as i32,
                Some(&mut info as *mut BITMAP as *mut _),
            )
        };
        if got == 0 || info.bmWidth <= 0 || info.bmHeight <= 0 {
            bail!("the thumbnail has no pixels");
        }
        let (width, height) = (info.bmWidth, info.bmHeight);
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        let rows = unsafe {
            let dc = CreateCompatibleDC(None);
            let rows = GetDIBits(
                dc,
                bitmap,
                0,
                height as u32,
                Some(bgra.as_mut_ptr() as *mut _),
                &mut header,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            rows
        };
        if rows == 0 {
            bail!("cannot read the thumbnail's pixels");
        }
        // Photos often come back with no alpha at all: treat them as opaque.
        let opaque = bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 0);
        for px in bgra.as_chunks_mut::<4>().0 {
            let a = if opaque { 255 } else { px[3] };
            let unmultiply = |c: u8| {
                if a == 0 || a == 255 {
                    c
                } else {
                    ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8
                }
            };
            let (b, g, r) = (unmultiply(px[0]), unmultiply(px[1]), unmultiply(px[2]));
            px.copy_from_slice(&[r, g, b, a]);
        }
        Ok((width as u32, height as u32, bgra))
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;
    use std::process::{Command, Stdio};

    use anyhow::{Context as _, Result};

    use super::Thumbnail;

    /// Quick Look's command line tool writes `<name>.png` into a folder.
    pub fn thumbnail(file: &Path, size: u32) -> Result<Option<Thumbnail>> {
        let out = tempfile_dir()?;
        let status = Command::new("qlmanage")
            .arg("-t")
            .arg("-s")
            .arg(size.to_string())
            .arg("-o")
            .arg(&out)
            .arg(file)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("cannot run qlmanage")?;
        let name = format!(
            "{}.png",
            file.file_name().unwrap_or_default().to_string_lossy()
        );
        let png = out.join(name);
        let result = if status.success() && png.exists() {
            Some(Thumbnail {
                png: std::fs::read(&png)?,
                icon: false,
            })
        } else {
            None
        };
        let _ = std::fs::remove_dir_all(&out);
        Ok(result)
    }

    fn tempfile_dir() -> Result<std::path::PathBuf> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join("grit").join(format!(
            "ql-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use std::path::Path;

    use anyhow::Result;

    use super::Thumbnail;

    pub fn thumbnail(_file: &Path, _size: u32) -> Result<Option<Thumbnail>> {
        Ok(None)
    }
}

#[cfg(windows)]
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "-q", "-b", "main"]);
        git(path, &["config", "user.name", "Test"]);
        git(path, &["config", "user.email", "test@example.com"]);
        git(path, &["config", "commit.gpgsign", "false"]);
        git(path, &["config", "core.autocrlf", "false"]);
        dir
    }

    #[test]
    fn thumbnails_are_png_when_the_system_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "hello\n").unwrap();
        // A build machine may have no shell to ask; then there is no thumbnail.
        if let Ok(Some(thumb)) = thumbnail(&file, 64) {
            assert!(thumb.png.starts_with(b"\x89PNG"));
        }
    }

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(human_size(12), "12 bytes");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(1_300_000), "1.2 MB");
    }

    #[test]
    fn work_files_use_the_system_separator() {
        let file = work_file(Path::new("repo"), "docs/img/a.png");
        assert_eq!(
            file,
            Path::new("repo").join("docs").join("img").join("a.png")
        );
    }

    #[test]
    fn kinds_come_from_the_extension() {
        assert_eq!(Kind::of("docs/README.md"), Kind::Markdown);
        assert_eq!(Kind::of("site/Index.HTML"), Kind::Html);
        assert_eq!(Kind::of("art/logo.svg"), Kind::Image);
        assert_eq!(Kind::of("art/logo.PNG"), Kind::Image);
        assert_eq!(Kind::of("design.psd"), Kind::Document);
        assert_eq!(Kind::of("docs/Spec.PDF"), Kind::Document);
        assert_eq!(Kind::of("tool.exe"), Kind::Other);
        assert_eq!(Kind::of("Makefile"), Kind::Other);
    }

    #[test]
    fn local_versions_read_the_commit_the_index_and_the_work_folder() {
        let dir = repo();
        let path = dir.path();
        std::fs::write(path.join("a.md"), "one\n").unwrap();
        git(path, &["add", "a.md"]);
        git(path, &["commit", "-q", "-m", "first"]);
        std::fs::write(path.join("a.md"), "two\n").unwrap();
        git(path, &["add", "a.md"]);
        std::fs::write(path.join("a.md"), "three\n").unwrap();

        let entry = StatusEntry {
            path: "a.md".into(),
            old_path: None,
            state: FileState::Modified,
        };
        let staged = local_versions(&entry, true);
        assert_eq!(
            read(path, staged.before.as_ref().unwrap()).unwrap(),
            b"one\n"
        );
        assert_eq!(
            read(path, staged.after.as_ref().unwrap()).unwrap(),
            b"two\n"
        );
        let unstaged = local_versions(&entry, false);
        assert_eq!(
            read(path, unstaged.before.as_ref().unwrap()).unwrap(),
            b"two\n"
        );
        assert_eq!(
            read(path, unstaged.after.as_ref().unwrap()).unwrap(),
            b"three\n"
        );

        let untracked = StatusEntry {
            path: "new.png".into(),
            old_path: None,
            state: FileState::Untracked,
        };
        assert_eq!(local_versions(&untracked, false).before, None);
    }

    #[test]
    fn commit_versions_read_blobs_and_land_on_disk_with_their_name() {
        let dir = repo();
        let path = dir.path();
        std::fs::write(path.join("page.html"), "<h1>Hi</h1>\n").unwrap();
        git(path, &["add", "page.html"]);
        git(path, &["commit", "-q", "-m", "first"]);
        let head = crate::diff::commit_details(
            path,
            ObjectId::from_hex(
                String::from_utf8(status::git(path, &["rev-parse", "HEAD"], None).unwrap())
                    .unwrap()
                    .trim()
                    .as_bytes(),
            )
            .unwrap(),
        )
        .unwrap();
        let versions = commit_versions(&head.files[0]);
        assert_eq!(versions.before, None);
        let after = versions.after.unwrap();
        assert_eq!(read(path, &after).unwrap(), b"<h1>Hi</h1>\n");
        let file = on_disk(path, &after).unwrap();
        assert_eq!(file.file_name().unwrap(), "page.html");
        assert_eq!(std::fs::read(&file).unwrap(), b"<h1>Hi</h1>\n");
    }
}
