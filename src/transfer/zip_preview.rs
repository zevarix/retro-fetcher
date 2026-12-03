//! Bounded ZIP directory reads for a reviewed HTTPS file.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ureq::http::{HeaderMap, Uri};

use super::{
    Payload, TransferIdentity, TransferReader, check_stopped, invalid_data, is_strong_etag,
    one_header, request_resource, response_status_error, transfer_agent,
};
use crate::plan::ProviderLocator;
use crate::sources::TransferCapability;
use crate::verification::ZipMembers;

const PAGE_BYTES: u64 = 64 * 1024;
const MAX_PAGES: usize = 16;
const TIME_LIMIT: Duration = Duration::from_secs(30);

pub(crate) fn preview_zip(
    source: &ProviderLocator,
    stopped: &AtomicBool,
) -> io::Result<ZipMembers> {
    let identity = TransferIdentity::from_source(source)?;
    let mut reader = RangeReader {
        identity,
        agent: transfer_agent(TIME_LIMIT),
        stopped,
        deadline: Instant::now() + TIME_LIMIT,
        version: None,
        failure: None,
        position: 0,
        pages: HashMap::new(),
    };
    let members = ZipMembers::read(&mut reader, stopped);
    check_stopped(stopped)?;
    if let Some(error) = reader.failure {
        return Err(error);
    }
    members
}

struct RangeReader<'a> {
    identity: TransferIdentity,
    agent: ureq::Agent,
    stopped: &'a AtomicBool,
    deadline: Instant,
    version: Option<ResourceVersion>,
    failure: Option<io::Error>,
    position: u64,
    pages: HashMap<u64, Vec<u8>>,
}

struct ResourceVersion {
    uri: Uri,
    etag: String,
}

impl RangeReader<'_> {
    fn fetch_page(&mut self, start: u64, end: u64) -> io::Result<Vec<u8>> {
        let previous = self.version.as_ref();
        let deadline = self.deadline;
        let (mut response, uri) =
            request_resource(&self.agent, &self.identity, self.stopped, |request, uri| {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "ZIP preview timed out",
                    ));
                }
                let mut request = request
                    .config()
                    .timeout_global(Some(remaining))
                    .build()
                    .header("Range", format!("bytes={start}-{}", end - 1));
                if let Some(previous) = previous.filter(|previous| &previous.uri == uri) {
                    request = request.header("If-Range", previous.etag.as_str());
                }
                Ok(request)
            })?;
        if previous.is_some_and(|previous| previous.uri != uri) {
            return Err(invalid_data(
                "ZIP preview redirected to a different file resource",
            ));
        }
        let provider = self.identity.provider;
        let etag = range_etag(
            provider,
            response.status().as_u16(),
            response.headers(),
            start,
            end,
            self.identity.size,
            previous.map(|version| version.etag.as_str()),
        )?;
        let etag = etag.to_owned();

        let body = TransferReader {
            body: response.body_mut().as_reader(),
            provider,
        };
        let mut page = Vec::new();
        Payload::new(&mut page).read_from(body, end - start, self.stopped, |_| Ok(()))?;
        self.version = Some(ResourceVersion { uri, etag });
        Ok(page)
    }
}

impl Read for RangeReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.stopped.load(Ordering::Relaxed) {
            // read_exact retries Interrupted; preview_zip restores it at the operation boundary.
            return Err(io::Error::other("ZIP preview stopped"));
        }
        if self.failure.is_some() {
            return Err(io::Error::other("A ZIP preview range read already failed"));
        }
        if self.position >= self.identity.size || output.is_empty() {
            return Ok(0);
        }
        // Start pages from the end, where ZIP stores the directory and its footer.
        let after_position = self.identity.size - self.position - 1;
        let end = self.identity.size - (after_position / PAGE_BYTES) * PAGE_BYTES;
        let start = end.saturating_sub(PAGE_BYTES);
        if !self.pages.contains_key(&start) {
            let fetched = if self.pages.len() < MAX_PAGES {
                self.fetch_page(start, end)
            } else {
                Err(invalid_data(
                    "The ZIP directory exceeds the preview read limit",
                ))
            };
            let page = match fetched {
                Ok(page) => page,
                Err(error) => {
                    // The ZIP parser can fall back from a failed optional metadata read.
                    self.failure = Some(error);
                    return Err(io::Error::other("Could not read the ZIP preview range"));
                }
            };
            self.pages.insert(start, page);
        }
        let offset = usize::try_from(self.position - start).map_err(io::Error::other)?;
        let read = (&self.pages[&start][offset..]).read(output)?;
        self.position += u64::try_from(read).map_err(io::Error::other)?;
        Ok(read)
    }
}

impl Seek for RangeReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.position = match position {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.identity.size.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .ok_or_else(|| invalid_data("Invalid ZIP preview seek position"))?;
        Ok(self.position)
    }
}

fn range_etag<'a>(
    provider: TransferCapability,
    status: u16,
    headers: &'a HeaderMap,
    start: u64,
    end: u64,
    size: u64,
    previous_etag: Option<&str>,
) -> io::Result<&'a str> {
    if matches!(status, 200 | 416) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("The ZIP preview request returned HTTP {status} instead of a partial response"),
        ));
    }
    if status != 206 {
        return Err(response_status_error(
            status,
            headers,
            format!("The ZIP preview request returned HTTP {status} for the selected file"),
        ));
    }
    if one_header(headers, "content-encoding", provider)?
        .is_some_and(|coding| !coding.eq_ignore_ascii_case("identity"))
    {
        return Err(invalid_data("Unsupported ZIP preview content encoding"));
    }
    let expected = format!("bytes {start}-{}/{size}", end - 1);
    if one_header(headers, "content-range", provider)? != Some(&expected) {
        return Err(invalid_data(
            "ZIP preview content range disagrees with the selected file",
        ));
    }
    // ureq strips both encoding and length headers when it decompresses a response.
    // Require an explicit range length to ensure the bytes are from the identity representation.
    if one_header(headers, "content-length", provider)?
        .and_then(|length| length.parse::<u64>().ok())
        != Some(end - start)
    {
        return Err(invalid_data(
            "ZIP preview content length disagrees with the requested range",
        ));
    }
    let etag = one_header(headers, "etag", provider)?
        .filter(|etag| is_strong_etag(etag))
        .ok_or_else(|| invalid_data("ZIP preview requires a strong ETag"))?;
    if previous_etag.is_some_and(|previous| previous != etag) {
        return Err(invalid_data(
            "The ZIP file's strong ETag changed during preview",
        ));
    }
    Ok(etag)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARCHIVE: TransferCapability = TransferCapability::InternetArchiveFile;

    #[test]
    fn preview_requires_exact_partial_bytes_and_the_same_strong_validator() {
        let mut headers = HeaderMap::new();
        headers.insert("content-range", "bytes 200-299/300".parse().unwrap());
        headers.insert("content-length", "100".parse().unwrap());
        headers.insert("etag", "\"revision\"".parse().unwrap());

        assert_eq!(
            range_etag(ARCHIVE, 206, &headers, 200, 300, 300, None).unwrap(),
            "\"revision\""
        );
        assert!(range_etag(ARCHIVE, 206, &headers, 200, 300, 300, Some("\"revision\"")).is_ok());
        assert!(
            range_etag(ARCHIVE, 206, &headers, 200, 300, 300, Some("\"earlier\""))
                .unwrap_err()
                .to_string()
                .contains("ETag changed")
        );
        assert!(
            range_etag(ARCHIVE, 206, &headers, 200, 300, 301, None)
                .unwrap_err()
                .to_string()
                .contains("content range")
        );
        assert!(
            range_etag(ARCHIVE, 200, &headers, 200, 300, 300, None)
                .unwrap_err()
                .to_string()
                .contains("HTTP 200")
        );

        headers.insert("etag", "W/\"revision\"".parse().unwrap());
        assert!(
            range_etag(ARCHIVE, 206, &headers, 200, 300, 300, None)
                .unwrap_err()
                .to_string()
                .contains("requires a strong ETag")
        );

        headers.insert("retry-after", "30".parse().unwrap());
        let throttled = range_etag(ARCHIVE, 429, &headers, 200, 300, 300, None).unwrap_err();
        assert_eq!(throttled.kind(), io::ErrorKind::WouldBlock);
        assert!(throttled.to_string().contains("Retry-After is 30 seconds"));

        headers.insert("etag", "\"revision\"".parse().unwrap());
        headers.remove("content-length");
        let no_length = range_etag(ARCHIVE, 206, &headers, 200, 300, 300, None).unwrap_err();
        assert!(no_length.to_string().contains("content length"));
    }
}
