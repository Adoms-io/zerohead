//! A run's event log: one JSON object per line in `companies/<id>/runs/<run-id>.ndjson`.

use std::fs::File;
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::path::Path;

use zerohead_core::{RunEvent, RunLogEntry, now_ms};

pub(crate) struct RunLog {
    file: File,
    seq: u64,
}

impl RunLog {
    pub(crate) fn create(path: &Path) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        Ok(Self {
            file: File::create(path)?,
            seq: 0,
        })
    }

    /// Writes the event as the next line and returns it as written.
    pub(crate) fn append(&mut self, event: RunEvent) -> io::Result<RunLogEntry> {
        self.seq += 1;
        let entry = RunLogEntry {
            seq: self.seq,
            at: now_ms(),
            event,
        };
        let mut line = serde_json::to_string(&entry)?;
        line.push('\n');
        self.file.write_all(line.as_bytes())?;
        Ok(entry)
    }
}

/// The entries after `after_seq`. A run that has not logged anything yet has no entries. A last
/// line that is still being written is left out.
pub(crate) fn read(path: &Path, after_seq: u64) -> io::Result<Vec<RunLogEntry>> {
    let mut entries = Vec::new();
    visit(path, after_seq, |entry| {
        entries.push(entry);
        true
    })?;
    Ok(entries)
}

/// Streams entries to the visitor until it returns false.
pub(crate) fn visit(
    path: &Path,
    after_seq: u64,
    mut visitor: impl FnMut(RunLogEntry) -> bool,
) -> io::Result<()> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for line in BufReader::new(file).lines() {
        if let Ok(entry) = serde_json::from_str::<RunLogEntry>(&line?)
            && entry.seq > after_seq
            && !visitor(entry)
        {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_numbered_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runs").join("r1.ndjson");
        assert!(read(&path, 0).unwrap().is_empty(), "no file yet");

        let mut log = RunLog::create(&path).unwrap();
        let first = log.append(RunEvent::Started { pid: 7 }).unwrap();
        let second = log
            .append(RunEvent::Text {
                text: "hi\nthere".into(),
            })
            .unwrap();
        assert_eq!((first.seq, second.seq), (1, 2));

        assert_eq!(read(&path, 0).unwrap(), vec![first, second.clone()]);
        assert_eq!(read(&path, 1).unwrap(), vec![second]);
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
    }

    #[test]
    fn a_half_written_last_line_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r1.ndjson");
        let mut log = RunLog::create(&path).unwrap();
        log.append(RunEvent::Started { pid: 7 }).unwrap();
        log.file
            .write_all(br#"{"seq":2,"at":1,"event":{"type":"te"#)
            .unwrap();
        assert_eq!(read(&path, 0).unwrap().len(), 1);
    }
}
