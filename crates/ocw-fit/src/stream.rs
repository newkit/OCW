//! A FIT activity written while it is ridden (spec 3.2.4a *Every ride
//! writes a FIT file, to disk from the start*).
//!
//! [`FitStream`] builds the file in the order it goes to disk: at the
//! ride's start the header (its data size still 0), the `file_id`, the
//! recorder's `device_info` and the timer's start; then the records and
//! markers as they come, handed out in pieces ([`FitStream::take_unflushed`])
//! that the app appends to `<name>.fit.part` (every 60 s); at the end the
//! sensors' `device_info`s, the timer's stop, the laps, the session and the
//! activity, the header with the data size and the file CRC
//! ([`FitStream::finish`]).
//!
//! [`close_partial`] closes a `.fit.part` a crash left behind: it keeps the
//! messages up to the last complete one (a record cut in half is
//! dropped), reads them back and writes a complete activity of them.
//!
//! Pure (no file system): the desktop does the writing.

use crate::{
    Activity, DecodeError, Marker, Record, Writer, crc16, decode, encode, fit_time, header,
    write_devices, write_head, write_marker, write_record, write_tail, write_timer_start,
};

/// A FIT activity being written (see the module docs).
pub struct FitStream {
    start: u32,
    w: Writer,
    /// Bytes of header + data handed out so far.
    flushed: usize,
    /// Records and markers of the ride's lists written so far.
    records: usize,
    markers: usize,
}

/// What [`FitStream::finish`] leaves to write: `append` goes to the end of
/// the file (the rest of the data and the file CRC), `header` over its
/// first 14 bytes (now with the data size).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finish {
    pub append: Vec<u8>,
    pub header: [u8; 14],
}

impl FitStream {
    /// A ride started at `start_unix_s` (UTC) by this recorder.
    pub fn new(start_unix_s: i64, product_name: &str, software_version: u16) -> Self {
        let start = fit_time(start_unix_s);
        let mut w = Writer::default();
        write_head(&mut w, start, product_name, software_version);
        write_timer_start(&mut w, start);
        Self {
            start,
            w,
            flushed: 0,
            records: 0,
            markers: 0,
        }
    }

    /// Records written so far.
    pub fn records_written(&self) -> usize {
        self.records
    }

    /// Writes the new ends of the ride's `records` and `markers` (the
    /// whole lists so far: what was written before is skipped). A marker
    /// goes before the first new record at or after its time.
    pub fn append(&mut self, records: &[Record], markers: &[Marker]) {
        for r in records.iter().skip(self.records) {
            while let Some(m) = markers
                .get(self.markers)
                .filter(|m| m.elapsed_s <= r.elapsed_s)
            {
                write_marker(&mut self.w, self.start, *m);
                self.markers += 1;
            }
            write_record(&mut self.w, self.start, r);
            self.records += 1;
        }
    }

    /// The bytes since the last call (the first starts with the header,
    /// its data size still 0): to be appended to the file.
    pub fn take_unflushed(&mut self) -> Vec<u8> {
        let out = self.bytes_from(self.flushed);
        self.flushed = HEADER_LEN + self.w.data.len();
        out
    }

    /// Bytes waiting for [`Self::take_unflushed`].
    pub fn unflushed_len(&self) -> usize {
        HEADER_LEN + self.w.data.len() - self.flushed
    }

    /// Ends the file for `activity` – the same ride, all its records,
    /// markers, laps and sensors: the records and markers not written
    /// yet, the sensors, the timer's stop, the laps, the session and the
    /// activity, then the header's data size and the file CRC.
    pub fn finish(mut self, activity: &Activity) -> Finish {
        self.append(&activity.records, &activity.markers);
        for m in activity.markers.iter().skip(self.markers) {
            write_marker(&mut self.w, self.start, *m);
        }
        write_devices(&mut self.w, self.start, &activity.devices);
        write_tail(&mut self.w, activity);
        let header = header(self.w.data.len() as u32);
        let crc = crc16(crc16(0, &header), &self.w.data);
        let mut append = self.bytes_from(self.flushed);
        append.extend_from_slice(&crc.to_le_bytes());
        Finish { append, header }
    }

    /// Header (data size 0) + data from byte `from` on.
    fn bytes_from(&self, from: usize) -> Vec<u8> {
        let mut out = Vec::new();
        if from < HEADER_LEN {
            out.extend_from_slice(&header(0)[from..]);
        }
        out.extend_from_slice(&self.w.data[from.saturating_sub(HEADER_LEN)..]);
        out
    }
}

const HEADER_LEN: usize = 14;

/// A `.fit.part` closed by [`close_partial`].
#[derive(Debug, Clone, PartialEq)]
pub struct Partial {
    /// The complete FIT file.
    pub bytes: Vec<u8>,
    /// What it holds.
    pub activity: Activity,
    /// The file was complete already (only its rename was missing).
    pub complete: bool,
}

/// Closes a FIT file a crash left unfinished (spec 3.2.4a *After a
/// crash*): the messages up to the last complete one are kept (a message
/// cut in half, or one of an unknown layout, ends it), read back and
/// written as a complete activity with its session. A file that is
/// already complete is returned as it is. Fails for a file that is no FIT
/// file or holds no record.
pub fn close_partial(bytes: &[u8]) -> Result<Partial, DecodeError> {
    if let Ok(activity) = decode(bytes) {
        return Ok(Partial {
            bytes: bytes.to_vec(),
            activity,
            complete: true,
        });
    }
    let header_len = usize::from(*bytes.first().ok_or(DecodeError::NotFit)?);
    if !(header_len == 12 || header_len == 14)
        || bytes.len() < header_len
        || &bytes[8..12] != b".FIT"
    {
        return Err(DecodeError::NotFit);
    }
    let end = complete_messages(bytes, header_len);
    let data = &bytes[header_len..end];
    let mut closed = header(data.len() as u32).to_vec();
    closed.extend_from_slice(data);
    let crc = crc16(0, &closed);
    closed.extend_from_slice(&crc.to_le_bytes());
    let activity = decode(&closed)?;
    Ok(Partial {
        bytes: encode(&activity),
        activity,
        complete: false,
    })
}

/// The end of the last complete message after the header.
fn complete_messages(bytes: &[u8], header_len: usize) -> usize {
    // Per local type: the data message's size (fields + developer fields).
    let mut sizes: [Option<usize>; 16] = [None; 16];
    let mut at = header_len;
    let mut good = at;
    while let Some(&h) = bytes.get(at) {
        if h & 0x80 != 0 {
            // A compressed-timestamp data message.
            let Some(size) = sizes[usize::from((h >> 5) & 0x03)] else {
                break;
            };
            at += 1 + size;
        } else if h & 0x40 != 0 {
            // A definition: reserved, architecture, global (2), count, the
            // fields (3 each), then the developer fields.
            let Some(&n) = bytes.get(at + 5) else { break };
            let fields_at = at + 6;
            let fields_end = fields_at + 3 * usize::from(n);
            let Some(fields) = bytes.get(fields_at..fields_end) else {
                break;
            };
            let mut size: usize = fields.chunks(3).map(|f| usize::from(f[1])).sum();
            let mut next = fields_end;
            if h & 0x20 != 0 {
                let Some(&dn) = bytes.get(fields_end) else {
                    break;
                };
                let dev_end = fields_end + 1 + 3 * usize::from(dn);
                let Some(dev) = bytes.get(fields_end + 1..dev_end) else {
                    break;
                };
                size += dev.chunks(3).map(|f| usize::from(f[1])).sum::<usize>();
                next = dev_end;
            }
            sizes[usize::from(h & 0x0F)] = Some(size);
            at = next;
        } else {
            let Some(size) = sizes[usize::from(h & 0x0F)] else {
                break;
            };
            at += 1 + size;
        }
        if at > bytes.len() {
            break;
        }
        good = at;
    }
    good
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MarkerKind, Summary};

    fn record(i: usize) -> Record {
        let t = i as f64;
        Record {
            elapsed_s: t,
            distance_m: 8.0 * t,
            speed_mps: 8.0,
            power_w: Some(200.0 + (i % 40) as f64),
            cadence_rpm: Some(88.0),
            heart_rate_bpm: Some(130.0),
            altitude_m: Some(400.0 + t * 0.1),
            position: Some((47.0 + t * 1e-5, 8.0 + t * 1e-5)),
        }
    }

    fn activity(n: usize) -> Activity {
        Activity {
            start_unix_s: 1_796_810_700, // 2026-12-09 10:05 UTC
            records: (0..n).map(record).collect(),
            product_name: "Open Cycling World".into(),
            software_version: 904,
            laps: vec![60.0],
            markers: vec![
                Marker {
                    elapsed_s: 30.0,
                    kind: MarkerKind::Crash,
                },
                Marker {
                    elapsed_s: 90.0,
                    kind: MarkerKind::GodModeStart,
                },
            ],
            devices: Vec::new(),
        }
    }

    /// The stream as the app writes it: appended pieces every `every`
    /// records, then the finish; the file's bytes.
    fn streamed(a: &Activity, every: usize) -> (Vec<u8>, Vec<usize>) {
        let mut s = FitStream::new(a.start_unix_s, &a.product_name, a.software_version);
        let mut file = Vec::new();
        let mut flushes = Vec::new();
        for n in (every..a.records.len()).step_by(every) {
            s.append(&a.records[..n], &a.markers);
            file.extend(s.take_unflushed());
            flushes.push(file.len());
        }
        let f = s.finish(a);
        file.extend(f.append);
        file[..14].copy_from_slice(&f.header);
        (file, flushes)
    }

    #[test]
    fn a_streamed_file_is_a_valid_fit_activity() {
        let a = activity(150);
        let (bytes, _) = streamed(&a, 60);
        // Header size and both CRCs.
        let data_len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        assert_eq!(bytes.len(), 14 + data_len + 2);
        assert_eq!(crc16(0, &bytes[..14]), 0);
        assert_eq!(crc16(0, &bytes), 0);
        // An independent reader takes it.
        let msgs = fitparser::from_bytes(&bytes).expect("valid FIT");
        let n = |k| msgs.iter().filter(|m| m.kind() == k).count();
        use fitparser::profile::MesgNum;
        assert_eq!(n(MesgNum::Record), 150);
        assert_eq!(n(MesgNum::Session), 1);
        assert_eq!(n(MesgNum::Lap), 2);
        assert_eq!(n(MesgNum::Activity), 1);
        // Read back: the same ride.
        let back = decode(&bytes).unwrap();
        assert_eq!(back.records.len(), 150);
        assert_eq!(back.markers, a.markers);
        assert_eq!(back.laps, vec![60.0]);
        assert_eq!(
            Summary::of(&back.records).distance_m,
            Summary::of(&a.records).distance_m
        );
    }

    #[test]
    fn markers_seen_late_and_a_finish_without_flushes() {
        let a = activity(100);
        // No piece taken before the finish: the header comes in `append`.
        let s = FitStream::new(a.start_unix_s, &a.product_name, a.software_version);
        let f = s.finish(&a);
        let mut bytes = f.append.clone();
        bytes[..14].copy_from_slice(&f.header);
        assert_eq!(decode(&bytes).unwrap().records.len(), 100);
        // A marker noted after its records were written still goes in.
        let mut s = FitStream::new(a.start_unix_s, &a.product_name, a.software_version);
        s.append(&a.records[..95], &[]);
        let f = s.finish(&a);
        let mut bytes = f.append;
        bytes[..14].copy_from_slice(&f.header);
        assert_eq!(decode(&bytes).unwrap().markers.len(), 2);
    }

    #[test]
    fn the_pieces_add_up_and_the_first_has_the_header() {
        let a = activity(10);
        let mut s = FitStream::new(a.start_unix_s, &a.product_name, a.software_version);
        let first = s.take_unflushed();
        assert_eq!(&first[8..12], b".FIT");
        assert_eq!(&first[4..8], &[0, 0, 0, 0], "data size not known yet");
        assert_eq!(s.unflushed_len(), 0);
        s.append(&a.records[..5], &a.markers);
        assert!(s.unflushed_len() > 0);
        assert_eq!(s.records_written(), 5);
        s.append(&a.records[..5], &a.markers);
        assert_eq!(s.records_written(), 5, "nothing written twice");
    }

    /// A crash at any byte of the flushed file (also in the middle of a
    /// record or of a definition) leaves a file that closes as a valid
    /// FIT with the records complete up to there.
    #[test]
    fn a_crash_anywhere_closes_up_to_the_last_complete_record() {
        let a = activity(130);
        let (bytes, flushes) = streamed(&a, 60);
        let last_flush = *flushes.last().unwrap();
        let mut seen_counts = std::collections::BTreeSet::new();
        for cut in 14..=last_flush {
            let part = &bytes[..cut];
            match close_partial(part) {
                Ok(p) => {
                    assert!(!p.complete);
                    assert_eq!(crc16(0, &p.bytes), 0, "cut at {cut}");
                    fitparser::from_bytes(&p.bytes).unwrap_or_else(|e| panic!("cut at {cut}: {e}"));
                    let back = decode(&p.bytes).unwrap();
                    assert_eq!(back.records.len(), p.activity.records.len());
                    // The records kept are the ride's first ones.
                    for (x, y) in back.records.iter().zip(&a.records) {
                        assert_eq!(x.elapsed_s, y.elapsed_s);
                    }
                    seen_counts.insert(back.records.len());
                }
                // Before the first record there is no ride.
                Err(e) => assert_eq!(e, DecodeError::NoRecords, "cut at {cut}"),
            }
        }
        // Cut exactly at the flushes: every record of the flush is kept.
        for (i, &f) in flushes.iter().enumerate() {
            let p = close_partial(&bytes[..f]).unwrap();
            assert_eq!(p.activity.records.len(), 60 * (i + 1));
        }
        assert!(seen_counts.contains(&1) && seen_counts.contains(&120));
    }

    #[test]
    fn a_finished_file_left_as_part_is_kept_as_it_is() {
        let a = activity(70);
        let (bytes, _) = streamed(&a, 60);
        let p = close_partial(&bytes).unwrap();
        assert!(p.complete);
        assert_eq!(p.bytes, bytes);
        assert_eq!(close_partial(b"not a fit file"), Err(DecodeError::NotFit));
    }
}
