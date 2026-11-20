//! Original text without copying a trajectory or a whole log into memory.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

use molviz_core::{SourceError, SourceLines, TextSource};
use molviz_vfs::ReadSeek;

/// Independent logical cursors over one owned file. Every read restores its cursor, so a source
/// page cannot disturb a trajectory reader (including a buffered trajectory reader).
#[derive(Clone)]
struct SharedFile {
    file: Arc<Mutex<Box<dyn ReadSeek>>>,
    position: u64,
}

impl SharedFile {
    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, Box<dyn ReadSeek>>> {
        self.file.lock().map_err(|_| io::Error::other("source file lock poisoned"))
    }
}

impl Read for SharedFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut file = self.lock()?;
        file.seek(SeekFrom::Start(self.position))?;
        let count = file.read(buffer)?;
        drop(file);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for SharedFile {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(position) => position,
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid source seek")
            })?,
            SeekFrom::End(offset) => self.lock()?.seek(SeekFrom::End(offset))?,
        };
        self.position = position;
        Ok(position)
    }
}

pub(crate) fn share(file: Box<dyn ReadSeek>) -> (Box<dyn ReadSeek>, Box<dyn TextSource>) {
    let file = SharedFile { file: Arc::new(Mutex::new(file)), position: 0 };
    let source = FileText {
        file: file.clone(),
        anchors: BTreeMap::from([(1, 0)]),
    };
    (Box::new(file), Box::new(source))
}

const MAX_PAGE_BYTES: usize = 1024 * 1024;
const ANCHOR_INTERVAL: u64 = 256;

struct FileText {
    file: SharedFile,
    /// Sparse and built only as source pages are requested, not while opening the trajectory.
    anchors: BTreeMap<u64, u64>,
}

impl TextSource for FileText {
    fn read_lines(&mut self, start_line: u64, max_lines: usize) -> Result<SourceLines, SourceError> {
        if start_line == 0 || max_lines == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "source lines start at 1; page size must be positive").into());
        }
        let (&anchor_line, &anchor_offset) = self.anchors.range(..=start_line).next_back().expect("line 1 anchor");
        let (mut line, mut offset) = (anchor_line, anchor_offset);
        let mut reader = BufReader::new(self.file.clone());
        reader.seek(SeekFrom::Start(offset))?;
        while line < start_line {
            // Skipping does not allocate even if a trajectory contains a very long comment.
            let count = reader.skip_until(b'\n')?;
            if count == 0 {
                return Ok(SourceLines { first_line: start_line, text: String::new(), eof: true });
            }
            offset += count as u64;
            line += 1;
            if line % ANCHOR_INTERVAL == 1 {
                self.anchors.insert(line, offset);
            }
        }
        let mut text = Vec::new();
        let mut buffer = Vec::new();
        for _ in 0..max_lines {
            buffer.clear();
            reader.by_ref().take((MAX_PAGE_BYTES + 1) as u64).read_until(b'\n', &mut buffer)?;
            if buffer.len() > MAX_PAGE_BYTES {
                if text.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "source line exceeds 1 MiB").into());
                }
                break;
            }
            if text.len() + buffer.len() > MAX_PAGE_BYTES {
                break;
            }
            if buffer.is_empty() {
                break;
            }
            offset += buffer.len() as u64;
            line += 1;
            text.extend_from_slice(&buffer);
            if line % ANCHOR_INTERVAL == 1 {
                self.anchors.insert(line, offset);
            }
        }
        // Resume the next page without rescanning. Check EOF at the end of the *returned* text,
        // not after a line read ahead when enforcing the page size.
        reader.seek(SeekFrom::Start(offset))?;
        let eof = reader.fill_buf()?.is_empty();
        self.anchors.insert(line, offset);
        Ok(SourceLines { first_line: start_line, text: String::from_utf8_lossy(&text).into_owned(), eof })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn original_text_and_independent_cursors() {
        let original = b"a\r\nb\nlast without newline";
        let (mut file, mut source) = share(Box::new(Cursor::new(original.to_vec())));
        file.seek(SeekFrom::Start(3)).unwrap();
        assert_eq!(source.read_lines(1, 2).unwrap().text, "a\r\nb\n");
        let mut rest = String::new();
        file.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "b\nlast without newline");
        let page = source.read_lines(3, 20).unwrap();
        assert_eq!(page.text, "last without newline");
        assert!(page.eof);
        assert_eq!(source.read_lines(1, 1).unwrap().text, "a\r\n");
        assert!(source.read_lines(20, 1).unwrap().eof);
        assert!(source.read_lines(0, 1).is_err());
    }

    #[test]
    fn creating_source_does_not_read_and_a_page_does_not_read_the_whole_file() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Counted {
            data: Cursor<Vec<u8>>,
            count: Arc<AtomicUsize>,
        }
        impl Read for Counted {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                let count = self.data.read(bytes)?;
                self.count.fetch_add(count, Ordering::Relaxed);
                Ok(count)
            }
        }
        impl Seek for Counted {
            fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
                self.data.seek(from)
            }
        }
        let count = Arc::new(AtomicUsize::new(0));
        let (_, mut source) = share(Box::new(Counted {
            data: Cursor::new(b"original\n".repeat(1_000_000)),
            count: count.clone(),
        }));
        assert_eq!(count.load(Ordering::Relaxed), 0);
        assert_eq!(source.read_lines(1, 1).unwrap().text, "original\n");
        assert!(count.load(Ordering::Relaxed) < 32_768);
    }

    #[test]
    fn pages_are_bounded_and_resume_at_the_next_line() {
        let line = format!("{}\n", "x".repeat(600_000));
        let (_, mut source) = share(Box::new(Cursor::new(format!("{line}{line}end"))));
        let page = source.read_lines(1, 100).unwrap();
        assert_eq!(page.text, line);
        assert!(!page.eof);
        assert_eq!(source.read_lines(2, 1).unwrap().text, line);
        assert_eq!(source.read_lines(3, 1).unwrap().text, "end");
    }
}
