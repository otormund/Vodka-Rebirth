//! Locate possible shader containers before reading their bodies. An archive can
//! carry its SGD5 signature after the records, and packed shaders precede raw
//! ones in the preparation order regardless of their offsets.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;
use std::time::SystemTime;

use larp_game::sgd5;
use larp_shader::Container;
use memchr::memmem;

use super::MAX_FILE;

const BLOCK: usize = 1 << 20;
// Match larp-shader/src/dxbc.rs. Reject impossible tables before a large
// body can coalesce every other valid candidate into a single read.
const MAX_DXBC_PARTS: usize = 256;

fn reserve(buf: &mut Vec<u8>, size: usize) -> io::Result<()> {
    buf.try_reserve_exact(size)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))
}

// Cover a marker at the last byte of a block, including the preceding
// kind and size in an SGD5 record or the rest of a raw DXBC header.
const BEFORE: usize = 6;
const AFTER: usize = 31;

// Discovery has one scanner. Keep at most 4 MiB of speculative candidate
// bytes and their index, in addition to the existing scan/read buffer. A
// large or fragmented span is still read in full by the old second pass.
const CACHE_LIMIT: usize = 4 * BLOCK;
const CACHE_RANGES: usize = 128;
const CACHE_BYTES: usize = CACHE_LIMIT - CACHE_RANGES * size_of::<CachedRange>();

struct CachedRange {
    source: Range<usize>,
    offset: usize,
}

#[derive(Default)]
struct ReadCache {
    bytes: Vec<u8>,
    ranges: Vec<CachedRange>,
    stopped: bool,
}

impl ReadCache {
    // Calls arrive in scan order (with the small window overlap). Never
    // claim a missing prefix or gap as cached, even if later discovery merges
    // two spans. Such a span takes the normal second-pass read instead.
    fn remember(&mut self, start: usize, data: &[u8]) {
        if self.stopped {
            return;
        }
        let end = start + data.len();
        let next = self
            .ranges
            .last()
            .map_or(start, |r| r.source.end.max(start));
        if next >= end {
            return;
        }
        let end = end.min(next + CACHE_BYTES - self.bytes.len());
        if next >= end {
            self.stopped = true;
            return;
        }
        let adjacent = self.ranges.last().is_some_and(|r| r.source.end == next);
        let needed = self.bytes.len() + end - next;
        let capacity = needed
            .max(self.bytes.capacity().saturating_mul(2))
            .min(CACHE_BYTES);
        // The cache is optional. Allocation failure must not make an input
        // unreadable; the original fallible reserve/read still handles misses.
        if (!adjacent
            && (self.ranges.len() == CACHE_RANGES || self.ranges.try_reserve_exact(1).is_err()))
            || (needed > self.bytes.capacity()
                && self
                    .bytes
                    .try_reserve_exact(capacity - self.bytes.len())
                    .is_err())
        {
            self.stopped = true;
            return;
        }
        let offset = self.bytes.len();
        self.bytes
            .extend_from_slice(&data[next - start..end - start]);
        if adjacent {
            self.ranges
                .last_mut()
                .expect("adjacent cached range")
                .source
                .end = end;
        } else {
            self.ranges.push(CachedRange {
                source: next..end,
                offset,
            });
        }
    }

    fn get(&self, span: Range<usize>) -> Option<&[u8]> {
        let range = self
            .ranges
            .get(self.ranges.partition_point(|r| r.source.end <= span.start))?;
        if span.start < range.source.start || span.end > range.source.end {
            return None;
        }
        let offset = range.offset + span.start - range.source.start;
        self.bytes.get(offset..offset + span.len())
    }

    fn window(&mut self, left: usize, data: &[u8], raw: &[Range<usize>], packed: &[Range<usize>]) {
        let right = left + data.len();
        fn overlaps(
            spans: &[Range<usize>],
            left: usize,
            right: usize,
        ) -> impl Iterator<Item = &Range<usize>> {
            spans[spans.partition_point(|r| r.end <= left)..]
                .iter()
                .take_while(move |r| r.start < right)
        }
        let mut raw = overlaps(raw, left, right).peekable();
        let mut packed = overlaps(packed, left, right).peekable();
        while !self.stopped {
            let span = match (raw.peek(), packed.peek()) {
                (Some(a), Some(b)) if a.start <= b.start => raw.next(),
                (_, Some(_)) => packed.next(),
                (Some(_), None) => raw.next(),
                (None, None) => break,
            }
            .expect("nonempty iterator");
            let start = span.start.max(left);
            let end = span.end.min(right);
            self.remember(start, &data[start - left..end - left]);
        }
    }
}

fn open_for_scan(path: &Path) -> io::Result<(File, bool)> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ: no open data writer, writable mapping or DELETE
        // access may coexist with this handle. Retain the same handle across
        // both passes. If the file is busy, preserve the ordinary read path.
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
        {
            return Ok((file, true));
        }
    }
    // Other platforms have no portable mandatory deny-write/delete open.
    // A shared handle must not serve old first-pass bytes.
    File::open(path).map(|file| (file, false))
}

fn same_metadata(file: &File, len: u64, modified: Option<SystemTime>) -> bool {
    // Additional check for the deny-write/delete handle, never a substitute
    // for its sharing restriction. Inconclusive metadata takes the old read
    // path; length and timestamp alone don't detect every concurrent change.
    modified.is_some()
        && file
            .metadata()
            .is_ok_and(|m| m.len() == len && m.modified().ok() == modified)
}

// Nearby candidates share a read. Never split an overlapping pair:
// a nested marker must be visited only once, in its original order.
fn cover(spans: &mut Vec<Range<usize>>, bytes: Range<usize>) {
    if let Some(last) = spans.last_mut()
        && (bytes.start < last.end || bytes.end - last.start <= BLOCK)
    {
        last.end = last.end.max(bytes.end);
    } else {
        spans.push(bytes);
    }
}

// A small file and a candidate window use the same streaming paths. Stop
// before parsing the next container if the queue closes.
fn visit_slice(data: &[u8], packed: bool, emit: &mut impl FnMut(Cow<'_, [u8]>) -> bool) -> bool {
    if packed {
        return sgd5::unpacked(data).all(|bytes| emit(Cow::Owned(bytes)));
    }
    for at in memmem::find_iter(data, b"DXBC") {
        if let Ok(shader) = Container::parse(&data[at..])
            && !emit(Cow::Borrowed(shader.raw))
        {
            return false;
        }
    }
    true
}

/// Stop reading candidates as soon as the downstream queue declines a record.
pub(super) fn visit(path: &Path, mut emit: impl FnMut(Cow<'_, [u8]>) -> bool) -> io::Result<()> {
    let (mut file, stable) = open_for_scan(path)?;
    let metadata = file.metadata()?;
    let original_len = metadata.len();
    let modified = metadata.modified().ok();
    let len = original_len;
    if len > MAX_FILE {
        return Ok(());
    }
    let len = len as usize;
    if len <= BLOCK {
        let mut data = Vec::new();
        reserve(&mut data, len)?;
        file.take(len as u64).read_to_end(&mut data)?;
        if sgd5::is_sgd5(&data) && !visit_slice(&data, true, &mut emit) {
            return Ok(());
        }
        visit_slice(&data, false, &mut emit);
        return Ok(());
    }
    scan(
        &mut file,
        len,
        emit,
        stable && modified.is_some(),
        |file, len| Ok(original_len == len as u64 && same_metadata(file, original_len, modified)),
    )
}

fn scan<R: Read + Seek>(
    input: &mut R,
    mut len: usize,
    mut emit: impl FnMut(Cow<'_, [u8]>) -> bool,
    cache_allowed: bool,
    mut unchanged: impl FnMut(&mut R, usize) -> io::Result<bool>,
) -> io::Result<()> {
    let mut raw = Vec::new();
    let mut packed = Vec::new();
    let mut archive = false;
    let mut buf = Vec::new();
    let mut cache = ReadCache::default();
    reserve(&mut buf, len.min(BLOCK + BEFORE + AFTER))?;
    let mut previous = 0;
    let mut start = 0usize;
    while start < len {
        let left = start.saturating_sub(BEFORE);
        let right = (start + BLOCK + AFTER).min(len);
        buf.drain(..left - previous);
        previous = left;
        // A file can shrink between metadata and either read. Only inspect
        // the bytes we received, including any complete records before EOF.
        let need = right - left - buf.len();
        if input.by_ref().take(need as u64).read_to_end(&mut buf)? < need {
            len = left + buf.len();
        }
        let until = (start + BLOCK).min(len);
        let data = &buf[..];
        archive = archive || sgd5::is_sgd5(data);
        let from = start - left;
        let markers = &data[from..(until - left + 3).min(data.len())];
        for pos in memmem::find_iter(markers, b"DXBC") {
            // Size is only a read hint. Container::parse still validates
            // the complete header, offsets and parts below.
            let at = start + pos;
            if len - at >= 32 {
                let word = from + pos + 24;
                let size = u32::from_le_bytes(data[word..word + 4].try_into().unwrap()) as usize;
                let parts =
                    u32::from_le_bytes(data[word + 4..word + 8].try_into().unwrap()) as usize;
                if (32..=len - at).contains(&size)
                    && parts <= MAX_DXBC_PARTS
                    && parts <= (size - 32) / 4
                {
                    cover(&mut raw, at..at + size);
                }
            }
        }
        for (offset, size) in sgd5::record_headers(data) {
            let at = left + offset;
            if (start..until).contains(&at) && size <= len - at {
                cover(&mut packed, at - BEFORE..at + size);
            }
        }
        if cache_allowed && !cache.stopped {
            cache.window(left, data, &raw, &packed);
        }
        start = until;
    }

    let mut reuse = cache_allowed;
    for (spans, is_packed) in [(&packed, true), (&raw, false)] {
        if is_packed && !archive {
            continue;
        }
        for range in spans {
            if range.start >= len {
                break;
            }
            let end = range.end.min(len);
            if reuse && let Some(data) = cache.get(range.start..end) {
                if unchanged(input, len)? {
                    // Keep the same input position a complete read would
                    // leave. No container is parsed without its old span.
                    input.seek(SeekFrom::Start(end as u64))?;
                    if !visit_slice(data, is_packed, &mut emit) {
                        return Ok(());
                    }
                    continue;
                }
                // Once a change is seen, don't trust any older cached bytes.
                reuse = false;
            }
            input.seek(SeekFrom::Start(range.start as u64))?;
            let size = end - range.start;
            buf.clear();
            reserve(&mut buf, size)?;
            if input.by_ref().take(size as u64).read_to_end(&mut buf)? < size {
                len = range.start + buf.len();
                reuse = false;
            }
            if !visit_slice(&buf, is_packed, &mut emit) {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::sources;
    use super::*;
    use std::io::Cursor;

    fn scan(
        input: &mut (impl Read + Seek),
        len: usize,
        mut emit: impl FnMut(Cow<'_, [u8]>),
    ) -> io::Result<()> {
        super::scan(
            input,
            len,
            |bytes| {
                emit(bytes);
                true
            },
            true,
            |input, len| Ok(input.seek(SeekFrom::End(0))? == len as u64),
        )
    }

    // Raw deflate containing the same empty DXBC as the small-file scan fixture.
    const PACKED: &[u8] = b"\x00\x32\x17\0\0\0\xe7\xdc\x0d\0\x17\0\0\0\x20\0\0\0\x73\x89\x70\x72\x66\xc0\x02\x14\xa0\x34\x00";

    fn raw(id: u8, size: usize) -> Vec<u8> {
        let mut data = vec![0; size];
        data[..4].copy_from_slice(b"DXBC");
        data[4] = id;
        data[24..28].copy_from_slice(&(size as u32).to_le_bytes());
        data
    }

    fn compare(data: &[u8]) -> Vec<Vec<u8>> {
        let expected: Vec<_> = sources(data)
            .into_iter()
            .filter_map(|source| source.bytes().map(Cow::into_owned))
            .collect();
        let mut got = Vec::new();
        scan(&mut Cursor::new(data), data.len(), |s| {
            got.push(s.into_owned())
        })
        .unwrap();
        assert_eq!(got, expected);
        got
    }

    #[test]
    fn packed_records_precede_raw_and_can_stop_both_scan_paths() -> io::Result<()> {
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("vodka-mixed-{}-{nonce}", std::process::id()));
        for padding in [0, BLOCK] {
            let mut data = raw(1, 32);
            data.extend_from_slice(PACKED);
            data.extend_from_slice(PACKED);
            data.resize(data.len() + padding, 0);
            data.extend_from_slice(b"SGD5");
            std::fs::write(&path, data)?;
            let mut ids = Vec::new();
            visit(&path, |bytes| {
                ids.push(bytes[4]);
                false
            })?;
            assert_eq!(ids, [0]);
            ids.clear();
            visit(&path, |bytes| {
                ids.push(bytes[4]);
                true
            })?;
            std::fs::remove_file(&path)?;
            assert_eq!(ids, [0, 0, 1]);
        }
        Ok(())
    }

    #[test]
    fn split_headers_and_late_archive_magic_keep_packed_then_raw_order() {
        for offset in [
            BLOCK - 31,
            BLOCK - 3,
            BLOCK - 1,
            BLOCK,
            BLOCK + 1,
            BLOCK + 5,
        ] {
            let mut data = vec![0; 3 * BLOCK + 2];
            data[..32].copy_from_slice(&raw(1, 32));
            data[offset..offset + 32].copy_from_slice(&raw(2, 32));
            let start = BLOCK + offset - BEFORE;
            data[start..start + PACKED.len()].copy_from_slice(PACKED);
            data[3 * BLOCK - 2..].copy_from_slice(b"SGD5");
            let got = compare(&data);
            assert_eq!(got, [raw(0, 32), raw(1, 32), raw(2, 32)]);
            data[3 * BLOCK - 2] = 0;
            assert_eq!(compare(&data).len(), 2);
        }
    }

    #[test]
    fn nested_and_repeated_raw_containers_are_emitted_once_per_offset() {
        let mut data = raw(1, 2 * BLOCK + 32);
        for at in [BLOCK - 1, BLOCK + 31, 2 * BLOCK] {
            data[at..at + 32].copy_from_slice(&raw(2, 32));
        }
        assert_eq!(compare(&data).len(), 4);
    }

    #[test]
    fn invalid_lengths_corrupt_bodies_and_incomplete_tails_do_not_hide_valid_records() {
        let mut data = vec![0; BLOCK + 512];
        data[..4].copy_from_slice(b"SGD5");
        data[16..48].copy_from_slice(&raw(1, 32));
        data[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        data[64..96].copy_from_slice(&raw(2, 32));
        data[92..96].copy_from_slice(&1u32.to_le_bytes());
        data[128..128 + PACKED.len()].copy_from_slice(PACKED);
        data[146] = 0xff;
        data[BLOCK..BLOCK + 32].copy_from_slice(&raw(3, 32));
        data.extend_from_slice(&PACKED[..PACKED.len() - 1]);
        assert_eq!(compare(&data), [raw(3, 32)]);
        data.extend_from_slice(b"DXBC");
        compare(&data);
    }

    struct CountReads<R> {
        input: R,
        bytes: usize,
        reads: usize,
    }

    impl<R: Read> Read for CountReads<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.input.read(buf)?;
            self.bytes += n;
            self.reads += usize::from(n != 0);
            Ok(n)
        }
    }

    impl<R: Seek> Seek for CountReads<R> {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.input.seek(pos)
        }
    }

    #[cfg(windows)]
    #[test]
    fn dense_candidate_windows_reuse_bytes_already_read_from_a_real_file() -> io::Result<()> {
        let data = raw(7, 16384).repeat(192);
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("vodka-count-{}-{nonce}", std::process::id()));
        std::fs::write(&path, &data)?;
        let (file, stable) = open_for_scan(&path)?;
        assert!(stable, "fixture requires a deny-write/delete handle");
        let mut input = CountReads {
            input: file,
            bytes: 0,
            reads: 0,
        };
        let mut count = 0;
        let modified = input.input.metadata()?.modified().ok();
        assert!(
            modified.is_some(),
            "fixture filesystem must report modified time"
        );
        let result = super::scan(
            &mut input,
            data.len(),
            |s| {
                assert_eq!(s.as_ref(), &data[..16384]);
                count += 1;
                true
            },
            true,
            |input, len| Ok(same_metadata(&input.input, len as u64, modified)),
        );
        let (bytes, reads) = (input.bytes, input.reads);
        drop(input);
        std::fs::remove_file(&path)?;
        result?;
        assert_eq!(count, 192);
        assert_eq!(bytes, data.len(), "{reads} nonempty reads of {bytes} bytes");
        eprintln!("dense fixture: {count} containers, {reads} nonempty reads, {bytes} bytes");
        Ok(())
    }

    #[test]
    fn overlapping_packed_and_raw_spans_share_the_first_pass_in_file_order() {
        let mut data = raw(1, BLOCK + 128);
        data[BLOCK - 10..BLOCK - 10 + PACKED.len()].copy_from_slice(PACKED);
        data[BLOCK + 40..BLOCK + 72].copy_from_slice(&raw(2, 32));
        data.extend_from_slice(b"SGD5");
        let mut input = CountReads {
            input: Cursor::new(&data),
            bytes: 0,
            reads: 0,
        };
        let expected: Vec<_> = sources(&data)
            .into_iter()
            .filter_map(|s| s.bytes().map(Cow::into_owned))
            .collect();
        let mut got = Vec::new();
        scan(&mut input, data.len(), |s| got.push(s.into_owned())).unwrap();
        assert_eq!(got, expected);
        assert_eq!(got.iter().map(|s| s[4]).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(input.bytes, data.len());
    }

    #[test]
    fn oversized_span_is_reread_in_full_and_keeps_nested_containers() {
        let mut data = raw(1, CACHE_LIMIT + 64);
        data[BLOCK..BLOCK + 32].copy_from_slice(&raw(2, 32));
        let mut input = CountReads {
            input: Cursor::new(&data),
            bytes: 0,
            reads: 0,
        };
        let mut ids = Vec::new();
        scan(&mut input, data.len(), |s| ids.push((s[4], s.len()))).unwrap();
        assert_eq!(ids, [(1, data.len()), (2, 32)]);
        assert_eq!(
            input.bytes,
            2 * data.len(),
            "partial span must not be served from cache"
        );
    }

    #[test]
    fn the_cache_never_claims_uncopied_gaps_or_exceeds_its_budget() {
        let mut cache = ReadCache::default();
        cache.remember(5, b"123");
        cache.remember(10, b"456");
        // A later discovery can overlap both cached spans without having the
        // earlier gap. Only its new suffix is retained; the gap stays absent.
        cache.remember(7, b"3xy45678");
        assert_eq!(cache.get(5..8), Some(&b"123"[..]));
        assert_eq!(cache.get(10..15), Some(&b"45678"[..]));
        assert!(cache.get(5..15).is_none());
        let large = vec![0u8; CACHE_LIMIT + 64];
        cache.remember(BLOCK, &large);
        assert_eq!(cache.bytes.len(), CACHE_BYTES);
        assert!(cache.get(BLOCK..BLOCK + large.len()).is_none());
        assert!(
            cache.bytes.capacity() + cache.ranges.capacity() * size_of::<CachedRange>()
                <= CACHE_LIMIT
        );

        let mut sparse = ReadCache::default();
        for i in 0..=CACHE_RANGES {
            sparse.remember(i * BLOCK, b"abcd");
        }
        assert_eq!(sparse.ranges.len(), CACHE_RANGES);
        assert!(
            sparse
                .get(CACHE_RANGES * BLOCK..CACHE_RANGES * BLOCK + 4)
                .is_none()
        );
    }

    #[test]
    fn changed_file_metadata_discards_the_old_candidate_bytes() -> io::Result<()> {
        use std::io::Write;

        let mut data = raw(1, 32);
        data.resize(2 * BLOCK, 0);
        data.extend(raw(2, 32));
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let path =
            std::env::temp_dir().join(format!("vodka-change-{}-{nonce}", std::process::id()));
        std::fs::write(&path, &data)?;
        let mut input = CountReads {
            input: File::open(&path)?,
            bytes: 0,
            reads: 0,
        };
        let modified = input.input.metadata()?.modified().ok();
        assert!(modified.is_some());
        let mut ids = Vec::new();
        let mut checks = 0;
        let result = super::scan(
            &mut input,
            data.len(),
            |s| {
                ids.push(s[4]);
                true
            },
            true,
            |input, len| {
                checks += 1;
                // Mutate this fixture between discovery and the read of the
                // first candidate. The changed size guarantees no mtime race.
                let mut writer = std::fs::OpenOptions::new().write(true).open(&path)?;
                writer.seek(SeekFrom::Start(4))?;
                writer.write_all(&[9])?;
                writer.set_len(len as u64 + 1)?;
                drop(writer);
                Ok(same_metadata(&input.input, len as u64, modified))
            },
        );
        let bytes = input.bytes;
        drop(input);
        std::fs::remove_file(&path)?;
        result?;
        assert_eq!(checks, 1, "reuse stays disabled after a detected change");
        assert_eq!(ids, [9, 2], "changed data was not reread");
        assert_eq!(bytes, data.len() + 64);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn cached_visit_holds_a_handle_that_denies_new_write_and_delete_access() -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;

        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("vodka-share-{}-{nonce}", std::process::id()));
        std::fs::write(&path, raw(1, BLOCK + 32))?;
        let mut attempts = None;
        let result = visit(&path, |_| {
            let write = std::fs::OpenOptions::new().write(true).open(&path);
            // Request the DELETE right without actually deleting or renaming.
            let delete = std::fs::OpenOptions::new()
                .access_mode(0x0001_0000)
                .open(&path);
            attempts = Some((
                write.err().and_then(|e| e.raw_os_error()),
                delete.err().and_then(|e| e.raw_os_error()),
            ));
            false
        });
        // The access restriction is scoped to the scanner, not the file.
        let writable_after_visit = std::fs::OpenOptions::new().write(true).open(&path);
        drop(writable_after_visit?);
        std::fs::remove_file(&path)?;
        result?;
        assert_eq!(
            attempts,
            Some((Some(32), Some(32))),
            "expected ERROR_SHARING_VIOLATION for WRITE/DELETE"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn existing_shared_writer_forces_reread_even_with_same_length_and_modified_time()
    -> io::Result<()> {
        use std::io::Write;

        let mut data = raw(1, 32);
        data.resize(2 * BLOCK, 0);
        data.extend(raw(2, 32));
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let path =
            std::env::temp_dir().join(format!("vodka-writer-{}-{nonce}", std::process::id()));
        std::fs::write(&path, &data)?;
        let mut writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)?;
        let metadata = writer.metadata()?;
        let modified = metadata.modified()?;
        let mut ids = Vec::new();
        let mut mutation = Ok(());
        let result = visit(&path, |s| {
            ids.push(s[4]);
            if ids.len() == 1 {
                mutation = (|| -> io::Result<()> {
                    writer.seek(SeekFrom::Start((2 * BLOCK + 4) as u64))?;
                    writer.write_all(&[9])?;
                    writer.flush()?;
                    writer.set_times(std::fs::FileTimes::new().set_modified(modified))?;
                    let after = writer.metadata()?;
                    assert_eq!(metadata.len(), after.len());
                    assert_eq!(modified, after.modified()?);
                    Ok(())
                })();
            }
            mutation.is_ok()
        });
        drop(writer);
        std::fs::remove_file(&path)?;
        result?;
        mutation?;
        assert_eq!(ids, [1, 9], "shared writer's new body was not reread");
        Ok(())
    }

    #[test]
    fn fallback_read_and_cached_seek_errors_remain_errors() {
        struct FailingRead {
            input: Cursor<Vec<u8>>,
            sought: bool,
        }
        impl Read for FailingRead {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.sought {
                    return Err(io::Error::from(io::ErrorKind::PermissionDenied));
                }
                self.input.read(buf)
            }
        }
        impl Seek for FailingRead {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                self.sought = true;
                self.input.seek(pos)
            }
        }
        let data = raw(1, CACHE_LIMIT + 64);
        let len = data.len();
        let mut input = FailingRead {
            input: Cursor::new(data),
            sought: false,
        };
        let error = super::scan(
            &mut input,
            len,
            |_| panic!("body read failed"),
            true,
            |_, _| panic!("too large for the cache"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

        struct FailingSeek(Cursor<Vec<u8>>);
        impl Read for FailingSeek {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.read(buf)
            }
        }
        impl Seek for FailingSeek {
            fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
                Err(io::Error::from(io::ErrorKind::InvalidInput))
            }
        }
        let len = BLOCK + 32;
        let mut input = FailingSeek(Cursor::new(raw(3, len)));
        let error = super::scan(
            &mut input,
            len,
            |_| panic!("seek failed"),
            true,
            |_, _| Ok(true),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn dense_input_handles_short_reads_without_requesting_the_whole_file() {
        struct ShortReads(Cursor<Vec<u8>>);
        impl Read for ShortReads {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert!(buf.len() <= BLOCK + BEFORE + AFTER);
                let len = buf.len().min(8191);
                self.0.read(&mut buf[..len])
            }
        }
        impl Seek for ShortReads {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                self.0.seek(pos)
            }
        }

        let data = raw(7, 16384).repeat(192);
        let len = data.len();
        let mut input = ShortReads(Cursor::new(data));
        let mut count = 0;
        scan(&mut input, len, |s| {
            assert_eq!(s.len(), 16384);
            count += 1;
        })
        .unwrap();
        assert_eq!(count, 192);
    }

    #[test]
    fn invalid_part_count_does_not_force_a_whole_file_reread() {
        let mut data = vec![0; 3 * BLOCK];
        data[..4].copy_from_slice(b"DXBC");
        data[24..28].copy_from_slice(&(3 * BLOCK as u32).to_le_bytes());
        data[BLOCK..BLOCK + 32].copy_from_slice(&raw(1, 32));
        data[2 * BLOCK..2 * BLOCK + 32].copy_from_slice(&raw(2, 32));
        // 257 offsets fit in the declared body but exceed the parser's limit.
        for count in [257u32, u32::MAX] {
            data[28..32].copy_from_slice(&count.to_le_bytes());
            assert!(Container::parse(&data).is_err());
            let mut input = Cursor::new(&data);
            let mut ids = Vec::new();
            scan(&mut input, data.len(), |bytes| ids.push(bytes[4])).unwrap();
            assert_eq!(ids, [1, 2]);
            assert_eq!(input.position(), (2 * BLOCK + 32) as u64);
        }
    }

    #[test]
    fn failed_buffer_growth_is_reported_as_out_of_memory() {
        let err = reserve(&mut Vec::new(), usize::MAX).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::OutOfMemory);
    }

    #[test]
    fn truncation_on_either_pass_preserves_complete_records() {
        struct Shrinking(Cursor<Vec<u8>>);
        impl Read for Shrinking {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.read(buf)
            }
        }
        impl Seek for Shrinking {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                self.0.get_mut().truncate(BLOCK + 63);
                self.0.seek(pos)
            }
        }

        let mut data = vec![0; BLOCK];
        data.extend(raw(1, 32));
        data.extend(raw(2, 32));
        let mut prefix = Cursor::new(&data[..data.len() - 1]);
        let mut first = Vec::new();
        scan(&mut prefix, data.len(), |s| first.push(s.into_owned())).unwrap();
        assert_eq!(first, [raw(1, 32)]);
        let len = data.len();
        let mut second = Vec::new();
        scan(&mut Shrinking(Cursor::new(data)), len, |s| {
            second.push(s.into_owned())
        })
        .unwrap();
        assert_eq!(second, first);
    }
}
