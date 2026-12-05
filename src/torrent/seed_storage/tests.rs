use std::{fs, io::Write};

use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse};
use sha2::Sha256;

use super::*;
use crate::download::TorrentReceipt;
use crate::plan::{Hashes, Rom};
use crate::torrent::{runtime, start_session, storage::batch::BatchStaging};

#[test]
fn shares_a_large_selection_while_download_storage_can_open() -> anyhow::Result<()> {
    const MEMBERS: usize = 1902;
    const PIECE: usize = 16 * 1024;

    let temporary = tempfile::tempdir()?;
    let downloads = temporary.path().join("downloads");
    fs::create_dir(&downloads)?;
    let bytes = |index: usize| {
        u16::try_from(index)
            .unwrap()
            .to_le_bytes()
            .repeat(PIECE / 2)
    };
    // One aligned piece per member, in a deterministic order.
    let mut metainfo = b"d4:infod5:filesl".to_vec();
    let mut hashes = Vec::new();
    for index in 0..=MEMBERS {
        write!(metainfo, "d6:lengthi{PIECE}e4:pathl8:{index:04}.binee")?;
        hashes.extend_from_slice(&Sha1::digest(bytes(index)));
    }
    write!(
        metainfo,
        "e4:name7:fixture12:piece lengthi{PIECE}e6:pieces{}:",
        hashes.len()
    )?;
    metainfo.extend(hashes);
    metainfo.extend(b"ee");

    let listing = runtime()?.block_on(async {
        let session = start_session(&downloads, None).await?;
        let result = session
            .add_torrent(
                AddTorrent::from_bytes(metainfo),
                Some(AddTorrentOptions {
                    list_only: true,
                    ..Default::default()
                }),
            )
            .await?;
        session.stop().await;
        let AddTorrentResponse::ListOnly(listing) = result else {
            anyhow::bail!("Expected fixture metadata");
        };
        Ok::<_, anyhow::Error>(listing)
    })?;

    let workspace = SeedWorkspace::open(temporary.path())?;
    let mut staging = BatchStaging::new(&workspace.cache, &listing)?;
    let mut reviewed = Vec::new();
    let mut offset = 0;
    for (index, length) in listing.info.iter_file_lengths().enumerate() {
        let source = selected_file(&listing, index)?;
        if index == MEMBERS {
            break;
        }
        staging.admit(&source)?;
        let name = source.path.rsplit('/').next().unwrap();
        let contents = bytes(index);
        let partial = downloads
            .join(format!("torrent-{}-{index}", source.info_hash))
            .join("member.partial");
        fs::write(&partial, &contents)?;
        let rom = Rom {
            name: name.to_owned(),
            size: Some(length),
            hashes: Hashes {
                sha256: Some(hex::encode(Sha256::digest(&contents))),
                ..Default::default()
            },
            merge: None,
            status: None,
            source: None,
            skipped: false,
            evidence: None,
        };
        let total = u64::try_from((MEMBERS + 1) * PIECE)?;
        let member =
            TorrentMemberVerification::from_range(&(offset..offset + length), PIECE as u64, total);
        reviewed.push((
            source,
            rom,
            TorrentReceipt {
                member,
                fresh: true,
            },
            partial,
            contents,
        ));
        offset += length;
    }
    let approved: Vec<_> = reviewed
        .iter()
        .map(|(source, rom, receipt, _, _)| ApprovedSeedMember {
            workspace: temporary.path(),
            source,
            receipt,
            rom,
        })
        .collect();
    let (storage, _) = SeedStorageFactory::open(&listing, &approved, workspace)?;
    let payload = &storage.0;
    let mut block = vec![0; PIECE];
    payload.read(MEMBERS - 1, 0, &mut block)?;
    assert_eq!(block, reviewed[MEMBERS - 1].4);
    storage.finish_initialization();
    payload.read(MEMBERS - 1, 0, &mut block)?;
    assert_eq!(block, reviewed[MEMBERS - 1].4);
    assert!(payload.read(MEMBERS, 0, &mut block).is_err());

    // A separate download can still reserve its member and boundary handles.
    staging.admit(&selected_file(&listing, MEMBERS)?)?;

    // Changed bytes in an evicted or reopened file must never be uploaded.
    fs::write(&reviewed[0].3, vec![0xff; PIECE])?;
    assert!(
        payload
            .read(0, 0, &mut block)
            .unwrap_err()
            .to_string()
            .contains("verified hash")
    );
    Ok(())
}
