// Added by Retro Fetcher. See SOURCE.md for the upstream source and delta.
use std::io;

use futures::future::BoxFuture;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::{Error, Result};

/// The validated identity and byte range of an outgoing BitTorrent piece block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UploadBlock {
    pub info_hash: [u8; 20],
    pub piece_index: u32,
    /// Byte offset within the piece.
    pub offset: u32,
    /// Number of payload bytes in the block.
    pub length: u32,
}

/// Optional, session-wide admission and accounting for outgoing piece blocks.
pub trait UploadHook: Send + Sync {
    /// Reserve the block after the engine reads it from storage, before any
    /// frame bytes reach the peer. Return `Ok(None)` to skip the frame or an
    /// error to close the connection. The future can be dropped before it
    /// returns, so it must take care of any reservation it still owns.
    fn reserve(
        &self,
        block: UploadBlock,
    ) -> BoxFuture<'_, anyhow::Result<Option<Box<dyn UploadReservation>>>>;
}

/// A granted upload block. The engine settles it once when the write ends or
/// the writer is dropped, including when the socket fails or times out.
pub trait UploadReservation: Send {
    /// Cancelling a reservation interrupts the writer and closes the peer
    /// connection. A pending socket write can still commit a prefix before
    /// cancellation takes effect. Wait for settlement to observe that prefix.
    fn cancellation_token(&self) -> Option<&CancellationToken> {
        None
    }

    /// Accept the exact prefix of block payload bytes reported written by the
    /// transport, and release the remainder of the reservation. Headers are
    /// excluded. This runs synchronously, including when the writer is dropped.
    fn settle(self: Box<Self>, written: u32);
}

pub(crate) struct UploadInProgress {
    reservation: Option<Box<dyn UploadReservation>>,
    written: u32,
}

impl UploadInProgress {
    pub(crate) fn new(reservation: Box<dyn UploadReservation>) -> Self {
        Self {
            reservation: Some(reservation),
            written: 0,
        }
    }

    pub(crate) async fn write_frame(
        &mut self,
        socket: &mut (impl AsyncWrite + Unpin),
        frame: &[u8],
        preamble_len: usize,
        mut on_uploaded_bytes: impl FnMut(u32),
    ) -> Result<()> {
        let cancellation = self
            .reservation
            .as_deref()
            .and_then(UploadReservation::cancellation_token);
        let mut cursor = 0;
        while cursor < frame.len() {
            let write = socket.write(&frame[cursor..]);
            let accepted = if let Some(cancellation) = cancellation {
                tokio::select! {
                    biased;
                    _ = cancellation.cancelled() => return Err(Error::Disconnect),
                    result = write => result,
                }
            } else {
                write.await
            }
            .map_err(Error::Write)?;
            if accepted == 0 {
                return Err(Error::Write(io::ErrorKind::WriteZero.into()));
            }

            cursor += accepted;
            let payload_prefix = u32::try_from(cursor.saturating_sub(preamble_len))
                .map_err(|error| Error::Write(io::Error::new(io::ErrorKind::InvalidData, error)))?;
            let payload_delta = payload_prefix - self.written;
            self.written = payload_prefix;
            if payload_delta != 0 {
                on_uploaded_bytes(payload_delta);
            }
        }
        Ok(())
    }
}

impl Drop for UploadInProgress {
    fn drop(&mut self) {
        if let Some(reservation) = self.reservation.take() {
            reservation.settle(self.written);
        }
    }
}
