use std::io::{Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;

mod admission;

const OWNED_DAT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<datafile>
  <header><name>Owned test catalog</name><version>inside-dat-7</version></header>
  <game name="Owned parent">
    <rom name="owned.rom" size="3" md5="900150983cd24fb0d6963f7d28e17f72"
      sha256="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"/>
  </game>
  <game name="Owned clone" cloneof="Owned parent" romof="Owned parent">
    <rom name="child.rom" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d" merge="owned.rom"/>
    <disk name="unsupported-disc"/>
  </game>
</datafile>"#;

fn raw_offer(bytes: &[u8]) -> Value {
    json!({
        "provider": "owned_publisher",
        "system": "Owned System",
        "series": "fixture",
        "version": "feed-9",
        "sha256": hex::encode(Sha256::digest(bytes)),
        "bytes": bytes.len(),
        "upstream": "https://example.invalid/provenance-only"
    })
}

fn offer(bytes: &[u8]) -> CatalogOffer {
    parse_index(
        &serde_json::to_vec(&json!({"catalogs": [raw_offer(bytes)]})).unwrap(),
        CatalogIndexVersion::V2,
    )
    .unwrap()
    .offers
    .remove(0)
}

fn index(rows: Vec<Value>, version: CatalogIndexVersion) -> CatalogIndex {
    parse_index(
        &serde_json::to_vec(&json!({"catalogs": rows})).unwrap(),
        version,
    )
    .unwrap()
}

fn response(status: u16, body: &[u8], headers: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = format!(
        "HTTP/1.1 {status} Fixture\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    )
    .into_bytes();
    for (name, value) in headers {
        write!(&mut bytes, "{name}: {value}\r\n").unwrap();
    }
    bytes.extend_from_slice(b"\r\n");
    bytes.extend_from_slice(body);
    bytes
}

fn client_at(listener: &TcpListener) -> CatalogFeed {
    CatalogFeed {
        agent: build_agent(false),
        origin: format!("http://{}", listener.local_addr().unwrap()),
    }
}

/// A test owns both its listener and all returned metadata. Deadlines make a
/// missing expected request fail instead of leaving a blocked test thread.
fn server(responses: Vec<Vec<u8>>) -> (CatalogFeed, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = client_at(&listener);
    listener.set_nonblocking(true).unwrap();
    let worker = thread::spawn(move || {
        let mut paths = Vec::new();
        for response in responses {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "expected fixture request");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            // Windows accepted sockets inherit the listener mode. Header reads
            // must wait for the request, bounded by the existing timeout.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            paths.push(request_path(&mut stream));
            // Cancellation and rejection may close the client while this owned
            // fixture is still writing its body.
            let _ = stream.write_all(&response);
        }
        paths
    });
    (client, worker)
}

fn request_path(stream: &mut TcpStream) -> String {
    let mut buffer = [0; 8_192];
    let mut used = 0;
    while !buffer[..used]
        .windows(4)
        .any(|window| window == b"\r\n\r\n")
    {
        assert!(used < buffer.len(), "fixture request headers too large");
        let read = stream.read(&mut buffer[used..]).unwrap();
        assert_ne!(read, 0, "fixture request ended early");
        used += read;
    }
    std::str::from_utf8(&buffer[..used])
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned()
}

#[test]
fn v2_preserves_catalog_identity_and_metadata_without_inventing_compatibility() {
    let first = raw_offer(OWNED_DAT.as_bytes());
    let mut second = first.clone();
    second["series"] = json!("another-series");
    let mut third = first.clone();
    third["provider"] = json!("another-publisher");
    third.as_object_mut().unwrap().remove("series");
    third["sha256"] = json!(third["sha256"].as_str().unwrap().to_ascii_uppercase());
    let document = serde_json::to_vec(&json!({
        "catalogs": [first, second, third],
        "future_display_metadata": {"ignored": true}
    }))
    .unwrap();
    let (feed, worker) = server(vec![response(200, &document, &[])]);
    let mut events = Vec::new();
    let listing = feed
        .fetch_index(&AtomicBool::new(false), &mut |event| events.push(event))
        .unwrap();
    assert_eq!(listing.version(), CatalogIndexVersion::V2);
    assert_eq!(listing.offers().len(), 3);
    let selected = &listing.offers()[0];
    assert_eq!(selected.identity().provider(), "owned_publisher");
    assert_eq!(selected.identity().system(), "Owned System");
    assert_eq!(selected.identity().series(), Some("fixture"));
    assert_eq!(selected.version(), "feed-9");
    assert_eq!(selected.bytes(), OWNED_DAT.len() as u64);
    assert_eq!(selected.compatibility(), CatalogCompatibility::Unchecked);
    assert_eq!(
        selected.upstream(),
        Some("https://example.invalid/provenance-only")
    );
    assert_eq!(listing.offers()[2].identity().series(), None);
    assert_eq!(listing.offers()[2].sha256(), selected.sha256());
    assert_eq!(worker.join().unwrap(), ["/v2/catalogs"]);
    assert_eq!(
        events.first(),
        Some(&CatalogFeedProgress::FetchingIndex(CatalogIndexVersion::V2))
    );
    assert!(events.contains(&CatalogFeedProgress::ReadingIndex {
        version: CatalogIndexVersion::V2,
        received_bytes: document.len() as u64,
    }));
}

#[test]
fn only_v2_http_404_permits_the_reduced_v1_inventory() {
    let (feed, worker) = server(vec![
        response(404, b"not available", &[]),
        response(200, br#"{"catalogs":[]}"#, &[]),
    ]);
    let listing = feed
        .fetch_index(&AtomicBool::new(false), &mut |_| {})
        .unwrap();
    assert_eq!(listing.version(), CatalogIndexVersion::V1Compatibility);
    assert!(listing.offers().is_empty());
    assert_eq!(worker.join().unwrap(), ["/v2/catalogs", "/v1/catalogs"]);

    for status in [301, 302, 401, 403, 408, 410, 429, 500, 503] {
        let (feed, worker) = server(vec![response(
            status,
            b"failure",
            &[("Location", "https://example.invalid/untrusted")],
        )]);
        assert!(
            matches!(
                feed.fetch_index(&AtomicBool::new(false), &mut |_| {}),
                Err(CatalogFeedError::Http {
                    resource: CatalogResource::Index(CatalogIndexVersion::V2),
                    status: actual,
                }) if actual == status
            ),
            "unexpected downgrade or redirect after HTTP {status}"
        );
        assert_eq!(worker.join().unwrap(), ["/v2/catalogs"]);
    }

    let (feed, worker) = server(vec![response(200, b"invalid json", &[])]);
    assert!(matches!(
        feed.fetch_index(&AtomicBool::new(false), &mut |_| {}),
        Err(CatalogFeedError::InvalidIndex(_))
    ));
    assert_eq!(worker.join().unwrap(), ["/v2/catalogs"]);
}

#[test]
fn invalid_or_ambiguous_index_rows_never_return_a_partial_inventory() {
    for (field, value) in [
        ("provider", json!("")),
        ("system", json!("\u{1}hidden")),
        ("system", json!("x".repeat(MAX_LABEL_BYTES + 1))),
        ("series", json!("")),
        ("version", json!(null)),
        ("sha256", json!("../not-a-digest")),
        ("sha256", json!("f".repeat(63))),
        ("bytes", json!(-1)),
        ("bytes", json!("120")),
        ("upstream", json!("x".repeat(MAX_UPSTREAM_BYTES + 1))),
    ] {
        let mut invalid = raw_offer(b"owned bytes");
        invalid["system"] = json!("Another system");
        invalid[field] = value;
        let bytes = serde_json::to_vec(&json!({
            "catalogs": [raw_offer(b"owned bytes"), invalid]
        }))
        .unwrap();
        assert!(
            matches!(
                parse_index(&bytes, CatalogIndexVersion::V2),
                Err(CatalogFeedError::InvalidIndex(_))
            ),
            "accepted invalid {field}"
        );
    }
    for bytes in [
        br#"{}"#.as_slice(),
        br#"{"catalogs":null}"#,
        br#"{"catalogs":[{}]}"#,
        br#"{"catalogs":[]"#,
        br#"{"catalogs":[]}[]"#,
        br#"{"catalogs":[],"catalogs":[]}"#,
    ] {
        assert!(parse_index(bytes, CatalogIndexVersion::V2).is_err());
    }
    let same = raw_offer(b"owned bytes");
    let mut replacement = same.clone();
    replacement["version"] = json!("replacement");
    let duplicate = serde_json::to_vec(&json!({"catalogs":[same, replacement]})).unwrap();
    let error = parse_index(&duplicate, CatalogIndexVersion::V2).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("duplicates a provider/system/series")
    );

    let too_many = serde_json::to_vec(&json!({
        "catalogs": vec![raw_offer(b"owned"); MAX_CATALOG_OFFERS + 1]
    }))
    .unwrap();
    assert!(too_many.len() < MAX_INDEX_BYTES);
    let error = parse_index(&too_many, CatalogIndexVersion::V2).unwrap_err();
    assert!(error.to_string().contains("at most 20000 offers"));
}

#[test]
fn index_limits_apply_to_actual_body_bytes() {
    let body = vec![b' '; MAX_INDEX_BYTES + 1];
    let (feed, worker) = server(vec![response(200, &body, &[])]);
    assert!(matches!(
        feed.fetch_index(&AtomicBool::new(false), &mut |_| {}),
        Err(CatalogFeedError::IndexTooLarge)
    ));
    assert_eq!(worker.join().unwrap(), ["/v2/catalogs"]);
}

#[test]
fn a_verified_dat_preserves_catalog_and_rom_evidence_separately() {
    let selected = offer(OWNED_DAT.as_bytes());
    let (feed, worker) = server(vec![response(200, OWNED_DAT.as_bytes(), &[])]);
    let mut events = Vec::new();
    let verified = feed
        .download(&selected, &AtomicBool::new(false), &mut |event| {
            events.push(event)
        })
        .unwrap();
    assert_eq!(verified.offer(), &selected);
    assert_eq!(verified.name(), Some("Owned test catalog"));
    assert_eq!(verified.dat_version(), Some("inside-dat-7"));
    assert_eq!(
        verified.counts(),
        CatalogCounts {
            sets: 2,
            roms: 2,
            unsupported_components: 1
        }
    );
    assert_eq!(verified.plan.catalog().sha256, selected.sha256());
    let sets = verified.plan.sets();
    assert_eq!(sets[1].clone_of.as_deref(), Some("Owned parent"));
    assert_eq!(sets[1].rom_of.as_deref(), Some("Owned parent"));
    assert_eq!(sets[1].roms[0].merge.as_deref(), Some("owned.rom"));
    assert_eq!(sets[0].roms[0].size, Some(3));
    assert_eq!(
        sets[0].roms[0].hashes.md5.as_deref(),
        Some("900150983cd24fb0d6963f7d28e17f72")
    );
    assert_eq!(
        sets[0].roms[0].hashes.sha256.as_deref(),
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    assert_ne!(
        sets[0].roms[0].hashes.sha256.as_deref(),
        Some(selected.sha256())
    );
    assert!(
        sets.iter()
            .flat_map(|set| &set.roms)
            .all(|rom| rom.source.is_none())
    );
    assert_eq!(
        worker.join().unwrap(),
        [format!("/v1/dat/{}", selected.sha256())]
    );
    assert_eq!(
        &events[events.len() - 2..],
        &[CatalogFeedProgress::Verifying, CatalogFeedProgress::Parsing]
    );
}

#[test]
fn downloaded_bytes_must_match_the_pin_before_parsing() {
    struct Case {
        name: &'static str,
        selected: CatalogOffer,
        body: Vec<u8>,
        length_error: bool,
    }
    let original = offer(OWNED_DAT.as_bytes());
    let mut short_pin = original.clone();
    short_pin.bytes -= 1;
    let mut long_pin = original.clone();
    long_pin.bytes += 1;
    let mut corrupt = OWNED_DAT.as_bytes().to_vec();
    corrupt[0] = b'!';
    for case in [
        Case {
            name: "extra actual bytes",
            selected: short_pin,
            body: OWNED_DAT.as_bytes().to_vec(),
            length_error: true,
        },
        Case {
            name: "missing actual bytes",
            selected: long_pin,
            body: OWNED_DAT.as_bytes().to_vec(),
            length_error: true,
        },
        Case {
            name: "same length changed contents",
            selected: original,
            body: corrupt,
            length_error: false,
        },
    ] {
        let (feed, worker) = server(vec![response(200, &case.body, &[])]);
        let mut events = Vec::new();
        let error = feed
            .download(&case.selected, &AtomicBool::new(false), &mut |event| {
                events.push(event)
            })
            .unwrap_err();
        assert_eq!(
            matches!(error, CatalogFeedError::LengthMismatch { .. }),
            case.length_error,
            "{}",
            case.name
        );
        assert_eq!(
            matches!(error, CatalogFeedError::DigestMismatch),
            !case.length_error,
            "{}",
            case.name
        );
        assert!(
            !events.contains(&CatalogFeedProgress::Parsing),
            "{}",
            case.name
        );
        assert_eq!(worker.join().unwrap().len(), 1);
    }
}

#[test]
fn partial_http_bodies_missing_digests_and_redirects_do_not_admit_catalogs() {
    let selected = offer(OWNED_DAT.as_bytes());
    let mut partial = response(200, OWNED_DAT.as_bytes(), &[]);
    partial.truncate(partial.len() - 10);
    let (feed, worker) = server(vec![partial]);
    assert!(matches!(
        feed.download(&selected, &AtomicBool::new(false), &mut |_| {}),
        Err(CatalogFeedError::Network {
            resource: CatalogResource::Dat,
            ..
        })
    ));
    worker.join().unwrap();

    for status in [302, 404, 410, 503] {
        let (feed, worker) = server(vec![response(
            status,
            b"missing",
            &[("Location", "https://example.invalid/other-dat")],
        )]);
        assert!(matches!(
            feed.download(&selected, &AtomicBool::new(false), &mut |_| {}),
            Err(CatalogFeedError::Http { resource: CatalogResource::Dat, status: actual }) if actual == status
        ));
        assert_eq!(
            worker.join().unwrap(),
            [format!("/v1/dat/{}", selected.sha256())]
        );
    }
}

#[test]
fn format_and_parser_limits_are_checked_only_after_integrity() {
    struct Case {
        name: &'static str,
        bytes: &'static [u8],
        error: fn(&CatalogFeedError) -> bool,
    }
    for case in [
        Case {
            name: "MAME list XML",
            bytes: b"<mame><machine name='owned'/></mame>",
            error: |e| matches!(e, CatalogFeedError::UnsupportedFormat),
        },
        Case {
            name: "MAME software list",
            bytes: b"<softwarelist><software name='owned'/></softwarelist>",
            error: |e| matches!(e, CatalogFeedError::UnsupportedFormat),
        },
        Case {
            name: "ClrMamePro text",
            bytes: b"clrmamepro ( name \"Owned\" )",
            error: |e| matches!(e, CatalogFeedError::UnsupportedFormat),
        },
        Case {
            name: "non-UTF8",
            bytes: b"\xff\xfe<\0d\0a\0t\0a\0f\0i\0l\0e\0/\0>\0",
            error: |e| matches!(e, CatalogFeedError::UnsupportedEncoding),
        },
        Case {
            name: "wrong XML encoding declaration",
            bytes: b"<?xml version='1.0' encoding='UTF-16'?><datafile/>",
            error: |e| matches!(e, CatalogFeedError::InvalidDat(_)),
        },
        Case {
            name: "truncated Logiqx",
            bytes: b"<datafile><game name='owned'/>",
            error: |e| matches!(e, CatalogFeedError::InvalidDat(_)),
        },
        Case {
            name: "empty metadata",
            bytes: b"",
            error: |e| matches!(e, CatalogFeedError::UnsupportedFormat),
        },
    ] {
        let selected = offer(case.bytes);
        assert_eq!(
            selected.compatibility(),
            CatalogCompatibility::Unchecked,
            "{}",
            case.name
        );
        let (feed, worker) = server(vec![response(200, case.bytes, &[])]);
        let mut events = Vec::new();
        let error = feed
            .download(&selected, &AtomicBool::new(false), &mut |event| {
                events.push(event)
            })
            .unwrap_err();
        assert!((case.error)(&error), "{}: {error}", case.name);
        assert!(
            events.contains(&CatalogFeedProgress::Parsing),
            "{}",
            case.name
        );
        worker.join().unwrap();
    }

    let excessive = format!(
        "<datafile>{}</datafile>",
        "<game name='owned'/>".repeat(MAX_PLAN_RECORDS + 1)
    );
    assert!(excessive.len() < MAX_METADATA_BYTES);
    let selected = offer(excessive.as_bytes());
    let (feed, worker) = server(vec![response(200, excessive.as_bytes(), &[])]);
    let error = feed
        .download(&selected, &AtomicBool::new(false), &mut |_| {})
        .unwrap_err();
    assert!(matches!(error, CatalogFeedError::InvalidDat(_)));
    assert!(error.to_string().contains("DAT record limit"));
    worker.join().unwrap();
}

#[test]
fn advertised_oversize_and_prior_cancellation_do_not_contact_the_mirror() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let feed = client_at(&listener);
    let selected = offer(OWNED_DAT.as_bytes());
    let stopped = AtomicBool::new(true);
    assert!(matches!(
        feed.fetch_index(&stopped, &mut |_| {}),
        Err(CatalogFeedError::Cancelled)
    ));
    assert!(matches!(
        feed.download(&selected, &stopped, &mut |_| {}),
        Err(CatalogFeedError::Cancelled)
    ));

    let mut oversized = selected;
    oversized.bytes = MAX_METADATA_BYTES as u64 + 1;
    assert_eq!(
        oversized.compatibility(),
        CatalogCompatibility::TooLarge {
            advertised_bytes: MAX_METADATA_BYTES as u64 + 1,
            limit_bytes: MAX_METADATA_BYTES as u64,
        }
    );
    assert!(matches!(
        feed.download(&oversized, &AtomicBool::new(false), &mut |_| {}),
        Err(CatalogFeedError::CatalogTooLarge { .. })
    ));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn cancellation_discards_partial_or_verified_bytes_before_admission() {
    let body = vec![b' '; PROGRESS_BYTES * 2];
    let selected = offer(&body);
    let (feed, worker) = server(vec![response(200, &body, &[])]);
    let stopped = AtomicBool::new(false);
    let mut events = Vec::new();
    let error = feed.download(&selected, &stopped, &mut |event| {
        events.push(event);
        if matches!(event, CatalogFeedProgress::Downloading { received_bytes, .. } if received_bytes > 0) {
            stopped.store(true, Ordering::Relaxed);
        }
    }).unwrap_err();
    assert!(matches!(error, CatalogFeedError::Cancelled));
    assert!(!events.contains(&CatalogFeedProgress::Parsing));
    worker.join().unwrap();

    let selected = offer(OWNED_DAT.as_bytes());
    let (feed, worker) = server(vec![response(200, OWNED_DAT.as_bytes(), &[])]);
    let stopped = AtomicBool::new(false);
    assert!(matches!(
        feed.download(&selected, &stopped, &mut |event| {
            if event == CatalogFeedProgress::Parsing {
                stopped.store(true, Ordering::Relaxed);
            }
        }),
        Err(CatalogFeedError::Cancelled)
    ));
    worker.join().unwrap();
}

#[test]
fn reader_bounds_actual_work_and_checks_cancellation_after_read() {
    let stopped = AtomicBool::new(false);
    let mut accepted = 0;
    let result = read_bounded(
        Cursor::new(b"extra bytes"),
        4,
        &stopped,
        |chunk| accepted += chunk.len(),
        |_| {},
    );
    assert!(matches!(result, Err(ReadFailure::TooLarge { observed: 5 })));
    assert_eq!(
        accepted, 0,
        "over-budget bytes never reach the accepted-byte callback"
    );

    struct CancellingReader<'a>(&'a AtomicBool);
    impl Read for CancellingReader<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            bytes[0] = b'x';
            self.0.store(true, Ordering::Relaxed);
            Ok(1)
        }
    }
    assert!(matches!(
        read_bounded(
            CancellingReader(&stopped),
            4,
            &stopped,
            |_| panic!("cancelled bytes were accepted"),
            |_| {}
        ),
        Err(ReadFailure::Cancelled)
    ));
}

#[test]
fn refresh_reports_replacements_and_absence_without_replacing_retained_picks() {
    let raw = raw_offer(OWNED_DAT.as_bytes());
    let selected = offer(OWNED_DAT.as_bytes());
    let retained = selected.clone();
    assert_eq!(
        index(vec![raw.clone()], CatalogIndexVersion::V2).selection_status(&selected),
        CatalogSelectionStatus::Current
    );
    let mut provenance = raw.clone();
    provenance["upstream"] = json!("https://example.invalid/updated-provenance");
    assert_eq!(
        index(vec![provenance], CatalogIndexVersion::V2).selection_status(&selected),
        CatalogSelectionStatus::Current
    );
    for (field, value) in [
        ("version", json!("new-version")),
        ("sha256", json!("0".repeat(64))),
        ("bytes", json!(OWNED_DAT.len() + 1)),
    ] {
        let mut changed = raw.clone();
        changed[field] = value;
        let refreshed = index(vec![changed], CatalogIndexVersion::V2);
        assert!(
            matches!(
                refreshed.selection_status(&selected),
                CatalogSelectionStatus::Replaced(_)
            ),
            "changed {field}"
        );
        assert_eq!(selected, retained);
    }
    let mut other_series = raw;
    other_series["series"] = json!("other-series");
    assert_eq!(
        index(vec![other_series], CatalogIndexVersion::V2).selection_status(&selected),
        CatalogSelectionStatus::NotListed
    );
    assert_eq!(
        index(vec![], CatalogIndexVersion::V1Compatibility).selection_status(&selected),
        CatalogSelectionStatus::NotListedInCompatibilityIndex
    );
    assert_eq!(selected, retained);
}

#[test]
fn dat_integrity_uses_decoded_bytes_instead_of_http_content_length() {
    // A valid gzip stream containing a single uncompressed DEFLATE block.
    // This owned fixture distinguishes HTTP encoded length from DAT byte length.
    let input = OWNED_DAT.as_bytes();
    let length = u16::try_from(input.len()).unwrap();
    let mut gzip = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255, 1];
    gzip.extend_from_slice(&length.to_le_bytes());
    gzip.extend_from_slice(&(!length).to_le_bytes());
    gzip.extend_from_slice(input);
    gzip.extend_from_slice(&crc32fast::hash(input).to_le_bytes());
    gzip.extend_from_slice(&u32::try_from(input.len()).unwrap().to_le_bytes());
    let selected = offer(input);
    let (feed, worker) = server(vec![response(200, &gzip, &[("Content-Encoding", "gzip")])]);
    let verified = feed
        .download(&selected, &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    assert_eq!(verified.offer().bytes(), input.len() as u64);
    assert_eq!(verified.name(), Some("Owned test catalog"));
    worker.join().unwrap();
}

#[test]
fn an_offline_index_returns_its_network_failure_without_downgrade() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let feed = client_at(&listener);
    drop(listener);
    assert!(matches!(
        feed.fetch_index(&AtomicBool::new(false), &mut |_| {}),
        Err(CatalogFeedError::Network {
            resource: CatalogResource::Index(CatalogIndexVersion::V2),
            ..
        })
    ));
}

#[test]
fn cancellation_while_reading_the_index_returns_no_inventory() {
    let body = vec![b' '; PROGRESS_BYTES * 2];
    let (feed, worker) = server(vec![response(200, &body, &[])]);
    let stopped = AtomicBool::new(false);
    let error = feed
        .fetch_index(&stopped, &mut |event| {
            if matches!(event, CatalogFeedProgress::ReadingIndex { .. }) {
                stopped.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
    assert!(matches!(error, CatalogFeedError::Cancelled));
    assert_eq!(worker.join().unwrap(), ["/v2/catalogs"]);
}

#[test]
fn an_exact_body_budget_is_accepted_and_dat_byte_admission_cannot_bypass_the_limit() {
    let stopped = AtomicBool::new(false);
    for (bytes, limit) in [(b"".as_slice(), 0), (b"four".as_slice(), 4)] {
        let actual = read_bounded(Cursor::new(bytes), limit, &stopped, |_| {}, |_| {})
            .ok()
            .expect("an exact body budget is valid");
        assert_eq!(actual, bytes);
    }

    let oversized = vec![b' '; MAX_METADATA_BYTES + 1];
    let error = Plan::from_dat(&oversized).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("64 MiB"));
}
