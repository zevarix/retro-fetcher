# librqbit 9.1.0 source

Retro Fetcher builds this library from the checked-in source. Cargo resolves the
remaining dependency graph through the workspace lockfile.

- [Published librqbit 9.1.0 crate](https://crates.io/crates/librqbit/9.1.0)
- Crate SHA-256 is 4e35a06e481e854f69141928d067406397b3ad7a47bfdc095bc31325f44f5d13.
- [Upstream revision](https://github.com/ikatson/rqbit/tree/4309d38769ef93f6ee4f01a1ab147009a197fa8f/crates/librqbit) matches the registry crate's .cargo_vcs_info.json.
- [Upstream copyright and license](https://github.com/ikatson/rqbit/blob/4309d38769ef93f6ee4f01a1ab147009a197fa8f/LICENSE) is preserved in LICENSE. LICENSE-APACHE contains the full Apache-2.0 terms.

The local writer hook authorizes each piece frame and reports the payload bytes
actually accepted by the writer, including partial writes. When the hook is
enabled, a peer writer holds up to 256 pending messages and one frame in progress.
The writer applies the torrent and session rate limits before reading the piece.
A full queue closes the peer connection and discards its pending work. Sessions
without a hook and sessions with upload disabled keep the upstream queues.

The listener consumes rejected incoming handshake results inside its select
branch. This keeps other accepted handshakes progressing when no new connection
arrives; the upstream success-only pattern could stop polling them after a
rejection. An owned loopback regression in the repository's
`src/torrent/tests.rs` exercises that ordering.

This copy includes the library Rust source and registry manifest. The manifest
omits the optional web UI build and examples. The upstream metadata round-trip
test uses a synthetic tracker and torrent in place of the distributed torrent
file. Retro Fetcher enables the rust-tls and disable-upload features.

To inspect the local changes, download the published crate, verify its checksum,
and compare its extracted source with this directory. The registry-normalized
Cargo.toml is also available in that archive.

    curl -fsSLo librqbit-9.1.0.crate https://static.crates.io/crates/librqbit/librqbit-9.1.0.crate
    echo '4e35a06e481e854f69141928d067406397b3ad7a47bfdc095bc31325f44f5d13  librqbit-9.1.0.crate' | sha256sum -c -
    tar -xf librqbit-9.1.0.crate
    git diff --no-index librqbit-9.1.0/src third_party/librqbit/src
    git diff --no-index librqbit-9.1.0/Cargo.toml third_party/librqbit/Cargo.toml
