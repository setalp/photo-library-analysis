use super::archive::{RangeRead, TileRef};
use super::cache::{self, Receipt};
use super::{Control, Limits, SourcePin, sha};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
struct Cached {
    offset: u64,
    bytes: Vec<u8>,
}
pub struct RemoteRange {
    pin: SourcePin,
    root: PathBuf,
    source_hash: String,
    cached: Vec<Cached>,
    limits: Limits,
    pub transferred: u64,
    pub reused: u64,
    unique: u64,
    _lease: File,
}
impl RemoteRange {
    pub fn open(pin: &SourcePin, cache: &Path, limits: &Limits, control: &Control) -> Result<Self> {
        let source_hash = sha(&serde_json::to_vec(pin)?);
        fs::create_dir_all(cache)?;
        ensure!(
            !fs::symlink_metadata(cache)?.file_type().is_symlink(),
            "Regional source cache must not be a symlink"
        );
        let root = cache.join(&source_hash);
        fs::create_dir_all(&root)?;
        ensure!(
            !fs::symlink_metadata(&root)?.file_type().is_symlink(),
            "Regional source cache must not be a symlink"
        );
        let lease = cache::lock(&root.join("source.lock"))?;
        cache::reserve(&root, 0, cache::CACHE_BYTES, control)?;
        File::open(cache)?.sync_all()?;
        Ok(Self {
            pin: pin.clone(),
            root,
            source_hash,
            cached: vec![],
            limits: limits.clone(),
            transferred: 0,
            reused: 0,
            unique: 0,
            _lease: lease,
        })
    }
    pub fn prefetch(&mut self, tiles: &[TileRef], control: &Control) -> Result<()> {
        let mut ranges: Vec<_> = tiles.iter().map(|t| (t.offset, t.length)).collect();
        ranges.sort_unstable();
        ranges.dedup();
        let mut groups: Vec<(u64, usize)> = vec![];
        for (offset, length) in ranges {
            if let Some(last) = groups.last_mut()
                && last.0 + last.1 as u64 == offset
                && last
                    .1
                    .checked_add(length)
                    .is_some_and(|n| n <= self.limits.range_bytes)
            {
                last.1 += length;
                continue;
            }
            groups.push((offset, length));
        }
        for (offset, length) in groups {
            self.read(offset, length, control)?;
        }
        Ok(())
    }
}
fn read_pipe(mut pipe: impl Read, cap: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    pipe.by_ref().take(cap as u64 + 1).read_to_end(&mut out)?;
    Ok(out)
}
fn validate_headers(bytes: &[u8], pin: &SourcePin, offset: u64, length: usize) -> Result<()> {
    ensure!(bytes.len() <= 65536, "Regional HTTP headers exceeded bound");
    let text = std::str::from_utf8(bytes)?;
    let last = text
        .split("\r\n\r\n")
        .filter(|part| part.starts_with("HTTP/"))
        .last()
        .context("Missing regional HTTP response")?;
    let mut lines = last.lines();
    let status = lines.next().context("Missing HTTP status")?;
    ensure!(
        status.split_whitespace().nth(1) == Some("206"),
        "Regional source did not return an exact byte range"
    );
    let mut headers = std::collections::BTreeMap::new();
    for line in lines {
        let (key, value) = line
            .split_once(':')
            .context("Invalid regional response header")?;
        let key = key.to_ascii_lowercase();
        ensure!(
            headers.insert(key, value.trim()).is_none(),
            "Duplicate regional response header"
        );
    }
    let range = format!(
        "bytes {}-{}/{}",
        offset,
        offset + length as u64 - 1,
        pin.bytes
    );
    ensure!(
        headers.get("content-range") == Some(&range.as_str())
            && headers
                .get("content-length")
                .and_then(|v| v.parse::<usize>().ok())
                == Some(length)
            && headers.get("etag") == Some(&pin.etag.as_str())
            && headers.get("x-amz-version-id") == Some(&pin.version_id.as_str()),
        "Immutable regional HTTP source pin mismatch"
    );
    ensure!(
        headers
            .get("content-encoding")
            .is_none_or(|v| *v == "identity"),
        "Regional transfer encoding changed source bytes"
    );
    Ok(())
}
impl RangeRead for RemoteRange {
    fn length(&self) -> u64 {
        self.pin.bytes
    }
    fn read(&mut self, offset: u64, length: usize, control: &Control) -> Result<Vec<u8>> {
        control.check()?;
        ensure!(
            length > 0
                && length <= self.limits.range_bytes
                && offset
                    .checked_add(length as u64)
                    .is_some_and(|end| end <= self.pin.bytes),
            "Regional HTTP range outside bound"
        );
        if let Some(cached) = self.cached.iter().find(|c| {
            offset >= c.offset && offset + length as u64 <= c.offset + c.bytes.len() as u64
        }) {
            let start = (offset - cached.offset) as usize;
            return Ok(cached.bytes[start..start + length].to_vec());
        }
        ensure!(
            self.cached.len() < 4096,
            "Regional range request ceiling exceeded"
        );
        ensure!(
            self.unique
                .checked_add(length as u64)
                .is_some_and(|n| n <= Limits::default().network_bytes),
            "Regional cumulative source byte ceiling exceeded"
        );
        self.unique += length as u64;
        let stem = format!("{offset}-{length}");
        let data = self.root.join(format!("{stem}.bin"));
        let receipt = self.root.join(format!("{stem}.json"));
        let bytes = if let Some(bytes) = cache::load(&self.root, &self.source_hash, offset, length)?
        {
            self.reused += length as u64;
            bytes
        } else {
            ensure!(
                self.transferred
                    .checked_add(length as u64)
                    .is_some_and(|n| n <= self.limits.network_bytes),
                "Regional download allowance exhausted"
            );
            cache::reserve(
                &self.root,
                length as u64 + 4096,
                cache::CACHE_BYTES,
                control,
            )?;
            let stage = tempfile::Builder::new()
                .prefix("atlas-range-stage-")
                .tempfile_in(&self.root)?;
            let seconds = control
                .deadline
                .saturating_duration_since(Instant::now())
                .as_secs()
                .clamp(1, 60);
            let mut command = Command::new("/usr/bin/curl");
            cache::file_size_limit(&mut command, length as u64);
            let mut child = command
                .args([
                    "--disable",
                    "--silent",
                    "--show-error",
                    "--fail",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--max-redirs",
                    "0",
                    "--connect-timeout",
                    "15",
                    "--max-time",
                    &seconds.to_string(),
                    "--max-filesize",
                    &length.to_string(),
                    "--header",
                    &format!("Range: bytes={offset}-{}", offset + length as u64 - 1),
                    "--header",
                    &format!("If-Match: {}", self.pin.etag),
                    "--header",
                    "Accept-Encoding: identity",
                    "--dump-header",
                    "-",
                    "--output",
                ])
                .arg(stage.path())
                .arg(&self.pin.url)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            let stdout = child.stdout.take().context("Missing curl header pipe")?;
            let stderr = child.stderr.take().context("Missing curl error pipe")?;
            let header_thread = thread::spawn(move || read_pipe(stdout, 65536));
            let error_thread = thread::spawn(move || read_pipe(stderr, 8192));
            let mut interrupted = None;
            let status = loop {
                if let Err(error) = control.check() {
                    interrupted = Some(error);
                    let _ = child.kill();
                    break child.wait()?;
                }
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                thread::sleep(Duration::from_millis(20));
            };
            let headers = header_thread
                .join()
                .map_err(|_| anyhow::anyhow!("Regional HTTP header reader failed"))??;
            let errors = error_thread
                .join()
                .map_err(|_| anyhow::anyhow!("Regional HTTP error reader failed"))??;
            self.transferred += length as u64;
            if let Some(error) = interrupted {
                return Err(error);
            }
            ensure!(
                status.success(),
                "Regional range download failed: {}",
                String::from_utf8_lossy(&errors)
            );
            validate_headers(&headers, &self.pin, offset, length)?;
            let bytes = cache::read(stage.path(), length)?;
            ensure!(bytes.len() == length, "Truncated regional range");
            let r = Receipt {
                source: self.source_hash.clone(),
                offset,
                bytes: length,
                sha256: sha(&bytes),
            };
            stage.as_file().sync_all()?;
            stage.persist(&data).map_err(|e| e.error)?;
            let temp = tempfile::Builder::new()
                .prefix("atlas-range-receipt-")
                .tempfile_in(&self.root)?;
            fs::write(temp.path(), serde_json::to_vec(&r)?)?;
            temp.as_file().sync_all()?;
            temp.persist(&receipt).map_err(|e| e.error)?;
            File::open(&self.root)?.sync_all()?;
            bytes
        };
        control.check()?;
        self.cached.push(Cached {
            offset,
            bytes: bytes.clone(),
        });
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn http_requires_exact_version_etag_length_and_range() {
        let pin = super::super::source_pin();
        let valid = format!(
            "HTTP/2 206\r\ncontent-range: bytes 0-126/{}\r\ncontent-length: 127\r\netag: {}\r\nx-amz-version-id: {}\r\n\r\n",
            pin.bytes, pin.etag, pin.version_id
        );
        assert!(validate_headers(valid.as_bytes(), &pin, 0, 127).is_ok());
        for wrong in [
            valid.replace("206", "200"),
            valid.replace("0-126", "1-127"),
            valid.replace("content-length: 127", "content-length: 128"),
            valid.replace(&pin.version_id, "other"),
            valid.replace(&pin.etag, "\"changed\""),
            valid.replace("\r\n\r\n", "\r\ncontent-length: 127\r\n\r\n"),
            valid.replace("\r\n\r\n", "\r\ncontent-encoding: gzip\r\n\r\n"),
        ] {
            assert!(validate_headers(wrong.as_bytes(), &pin, 0, 127).is_err());
        }
        assert!(validate_headers(&vec![0; 65537], &pin, 0, 127).is_err());
    }
}
