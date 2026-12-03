use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

const MAX_LINES: usize = 120;
const MAX_LINE_BYTES: usize = 1200;

#[derive(Clone, Default)]
pub(crate) struct ActivityWriter(Arc<Mutex<ActivityBuffer>>);

#[derive(Default)]
struct ActivityBuffer {
    completed: VecDeque<String>,
    pending: Vec<u8>,
    revision: u64,
}

impl ActivityWriter {
    pub(crate) fn snapshot(&self, last_revision: u64) -> Option<(u64, Vec<String>)> {
        let buffer = self.0.try_lock().ok()?;
        if buffer.revision == last_revision {
            return None;
        }
        let mut lines: Vec<String> = buffer.completed.iter().cloned().collect();
        if !buffer.pending.is_empty() {
            lines.push(String::from_utf8_lossy(&buffer.pending).into_owned());
        }
        Some((buffer.revision, lines))
    }
}

impl Write for ActivityWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut buffer = self
            .0
            .lock()
            .map_err(|_| io::Error::other("Could not update download activity"))?;
        for segment in bytes.split_inclusive(|&byte| byte == b'\n') {
            let line = segment.strip_suffix(b"\n");
            let portion = line.unwrap_or(segment);
            let available = MAX_LINE_BYTES - buffer.pending.len();
            buffer
                .pending
                .extend_from_slice(&portion[..available.min(portion.len())]);
            if line.is_some() {
                let line = String::from_utf8_lossy(&buffer.pending).into_owned();
                buffer.pending.clear();
                buffer.completed.push_back(line);
                if buffer.completed.len() > MAX_LINES {
                    buffer.completed.pop_front();
                }
            }
        }
        buffer.revision = buffer.revision.saturating_add(1);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
