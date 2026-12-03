use std::fs;
use std::io::Read;
use std::net::Ipv4Addr;
use std::num::NonZeroU32;

use librqbit::limits::LimitsConfig;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{CreateTorrentOptions, ListenerOptions, create_torrent};

use super::*;

#[test]
fn only_accepts_a_single_agreed_magnet_index() {
    let prefix = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";
    assert_eq!(
        reviewed_selection(&format!("{prefix}&%73o=4&tr=ignored"), Some(4))
            .unwrap()
            .1,
        4
    );
    assert_eq!(reviewed_selection(prefix, Some(4)).unwrap().1, 4);
    assert!(reviewed_selection(prefix, None).is_err());
    assert!(reviewed_selection(&format!("{prefix}&so=3"), Some(4)).is_err());
    for hint in ["1,2", "1-18446744073709551615", "1&so=1", "", "100000"] {
        assert!(reviewed_selection(&format!("{prefix}&so={hint}"), Some(1)).is_err());
    }
    assert!(
        reviewed_selection(
            &format!("{prefix}&xt=urn:btih:0123456789abcdef0123456789abcdef01234567&so=0"),
            None
        )
        .is_err()
    );
    assert!(
        reviewed_selection(
            &format!("magnet:?xt=urn:btmh:1220{}&so=0", "ff".repeat(32)),
            None
        )
        .is_err()
    );
}

#[test]
fn exact_member_resumes_from_verified_pieces_using_only_loopback() -> anyhow::Result<()> {
    let temporary = tempfile::tempdir()?;
    runtime()?.block_on(async {
        let input = temporary.path().join("input");
        let staging = temporary.path().join("staging");
        fs::create_dir_all(input.join("nested"))?;
        fs::create_dir(&staging)?;
        let cache = DirectoryAnchor::open(&staging)?;
        let selected_path = Path::new("nested").join("member.bin");
        let expected: Vec<u8> = (0..(2 * 1024 * 1024 + 927))
            .map(|n| (n % 251) as u8)
            .collect();
        fs::write(input.join("a-before.bin"), vec![13; 4017])?;
        fs::write(input.join(&selected_path), &expected)?;
        fs::write(input.join("z-after.bin"), vec![29; 5061])?;
        let torrent = create_torrent(
            &input,
            CreateTorrentOptions {
                piece_length: Some(16 * 1024),
                ..Default::default()
            },
            &BlockingSpawner::new(1),
        )
        .await?;
        let seed = Session::new_with_opts(
            input.clone(),
            SessionOptions {
                dht: None,
                listen: Some(ListenerOptions {
                    listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                    ipv4_only: true,
                    ..Default::default()
                }),
                ipv4_only: true,
                disable_trackers: true,
                disable_local_service_discovery: true,
                ratelimits: LimitsConfig {
                    upload_bps: NonZeroU32::new(512 * 1024),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await?;
        let peer = seed.listen_addr().unwrap();
        assert!(peer.ip().is_loopback());
        let seeded = seed
            .add_torrent(
                AddTorrent::from_bytes(torrent.as_bytes()?),
                Some(AddTorrentOptions {
                    output_folder: Some(input.to_str().unwrap().to_owned()),
                    overwrite: true,
                    disable_trackers: true,
                    ..Default::default()
                }),
            )
            .await?
            .into_handle()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(20), seeded.wait_until_completed()).await??;

        let stopped = AtomicBool::new(false);
        let session = start_session(cache.path(), false).await?;
        let hash = torrent.info_hash().as_string();
        let listing = resolve(&session, &hash, &[peer], &stopped).await?;
        let index = listing
            .info
            .iter_file_details()
            .position(|details| details.filename.to_pathbuf() == selected_path)
            .unwrap();
        let file = selected_file(&listing, index)?;
        assert_eq!(file.path, "nested/member.bin");
        assert_eq!(file.size, expected.len() as u64);
        assert!(selected_file(&listing, 99).is_err());
        assert!(fs::read_dir(cache.path())?.next().is_none());
        session.stop().await;
        drop(session);

        let mut partial = 0;
        let error = fetch_member(
            &file,
            &cache,
            &stopped,
            &mut |bytes, total| {
                if (1..total).contains(&bytes) {
                    partial = bytes;
                    stopped.store(true, Ordering::Relaxed);
                }
                Ok(())
            },
            false,
            &[peer],
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!((1..file.size).contains(&partial));

        stopped.store(false, Ordering::Relaxed);
        let mut reopened = None;
        let mut actual = Vec::new();
        fetch_member(
            &file,
            &cache,
            &stopped,
            &mut |bytes, _| {
                reopened.get_or_insert(bytes);
                Ok(())
            },
            false,
            &[peer],
        )
        .await?
        .read_to_end(&mut actual)?;
        assert!((1..file.size).contains(&reopened.unwrap()));
        assert_eq!(actual, expected);
        let job = staging.join(format!("torrent-{hash}-{index}"));
        let names: Vec<_> = fs::read_dir(&job)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<_, _>>()?;
        assert_eq!(names.len(), 2);
        assert!(names.iter().any(|name| name == "member.partial"));
        assert!(names.iter().any(|name| name == "boundary.partial"));
        assert!(fs::metadata(job.join("boundary.partial"))?.len() > 0);
        seed.stop().await;
        Ok(())
    })
}
