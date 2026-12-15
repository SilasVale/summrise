//! The record: one SQLite database per process, one row per event, one sequence.
//!
//! **ONE FILE, ONE WRITER, ONE TRANSACTION PER EVENT.** A row is `(seq, ts_ms, json)`; a publish
//! inserts it and prunes the oldest rows under a byte budget in the same transaction. A reader
//! asks by sequence or by moment; the record never guesses a row inline. WAL plus
//! `synchronous=FULL` is what makes a committed row survive a crash and a half-written one
//! impossible.
//!
//! The bus is this crate's first user: envelopes are JSON rows, and the change feed is the `seq`
//! column. A second process (the console's operator record) opens its own file with the same
//! interface; nothing here knows what a row means.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

use rusqlite::Connection;

/// The Record's database operations and their SQL helpers: `record/store.rs`.
mod store;

/// The name of the database inside the directory a record is opened on.
pub const FILE: &str = "record.db";

/// SQLite errors become the `io::Result` this API already returns.
trait Db<T> {
    fn db(self) -> io::Result<T>;
}

impl<T> Db<T> for rusqlite::Result<T> {
    fn db(self) -> io::Result<T> {
        self.map_err(io::Error::other)
    }
}

/// One recorded event: the sequence it was given, its moment, and its JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub seq: u64,
    pub ts_ms: i64,
    pub json: String,
}

/// One record's database and its sequence.
pub struct Record {
    dir: PathBuf,
    conn: Mutex<Connection>,
    max_bytes: u64,
    head: AtomicU64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "summrise-record-{}-{}-{}",
            std::process::id(),
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn row(seq: u64, ts_ms: i64, json: &str) -> Row {
        Row {
            seq,
            ts_ms,
            json: json.to_owned(),
        }
    }

    #[test]
    fn append_assigns_the_sequence_and_reopening_continues_it() {
        let dir = temp_dir("sequence");
        {
            let record = Record::open(&dir, 1_000_000).unwrap();
            assert_eq!(record.append(10, r#"{"i":1}"#.to_owned()).unwrap(), 1);
            assert_eq!(record.append(20, r#"{"i":2}"#.to_owned()).unwrap(), 2);
        }
        let record = Record::open(&dir, 1_000_000).unwrap();
        assert_eq!(record.last_seq(), 2);
        assert_eq!(record.append(30, r#"{"i":3}"#.to_owned()).unwrap(), 3);
    }

    #[test]
    fn newest_and_window_read_newest_first_with_more() {
        let dir = temp_dir("window");
        let record = Record::open(&dir, 1_000_000).unwrap();
        for index in 0..5 {
            record.append(index, format!(r#"{{"i":{index}}}"#)).unwrap();
        }
        let newest = record.newest(3).unwrap();
        assert_eq!(
            newest.iter().map(|row| row.seq).collect::<Vec<_>>(),
            [5, 4, 3]
        );
        let (page, more) = record.window(None, 2).unwrap();
        assert_eq!(page.iter().map(|row| row.seq).collect::<Vec<_>>(), [5, 4]);
        assert!(more);
        let (page, more) = record.window(Some(2), 2).unwrap();
        assert_eq!(page.iter().map(|row| row.seq).collect::<Vec<_>>(), [1]);
        assert!(!more);
        assert!(record.newest(0).unwrap().is_empty());
    }

    #[test]
    fn between_reads_by_the_rows_own_moment() {
        let dir = temp_dir("between");
        let record = Record::open(&dir, 1_000_000).unwrap();
        record.append(10, r#"{"i":1}"#.to_owned()).unwrap();
        record.append(20, r#"{"i":2}"#.to_owned()).unwrap();
        record.append(30, r#"{"i":3}"#.to_owned()).unwrap();
        let (rows, more) = record.between(10, 30, 10).unwrap();
        assert_eq!(rows.iter().map(|row| row.seq).collect::<Vec<_>>(), [2, 1]);
        assert!(!more);
        assert!(record.between(10, 10, 10).unwrap().0.is_empty());
    }

    #[test]
    fn retention_deletes_the_oldest_rows_and_keeps_the_newest() {
        let dir = temp_dir("retention");
        let record = Record::open(&dir, 400).unwrap();
        for index in 0..10 {
            record
                .append(
                    index,
                    format!(r#"{{"i":{index},"pad":"{}"}}"#, "x".repeat(40)),
                )
                .unwrap();
        }
        assert_eq!(record.last_seq(), 10);
        assert!(record.oldest_seq() > 1);
        assert!(record.oldest_seq() < 10);
        let newest = record.newest(1).unwrap();
        let newest = newest[0].json.len() as u64;
        assert!(
            record.stored_bytes() <= 400,
            "the budget caps the stored bytes: {}",
            record.stored_bytes()
        );
        assert!(
            record.stored_bytes() >= newest,
            "the newest row is retained and counted: {} < {newest}",
            record.stored_bytes()
        );
    }

    #[test]
    fn insert_keeps_an_existing_sequence_and_ignores_a_duplicate() {
        let dir = temp_dir("insert");
        let record = Record::open(&dir, 1_000_000).unwrap();
        record.insert(&row(5, 50, r#"{"i":5}"#)).unwrap();
        record.insert(&row(5, 50, r#"{"i":5}"#)).unwrap();
        assert_eq!(record.last_seq(), 5);
        assert_eq!(record.newest(10).unwrap().len(), 1);
    }

    #[test]
    fn meta_is_written_once_and_read_back() {
        let dir = temp_dir("meta");
        let record = Record::open(&dir, 1_000_000).unwrap();
        assert!(record.meta("import").unwrap().is_none());
        record.set_meta("import", "done").unwrap();
        record.set_meta("import", "done-again").unwrap();
        assert_eq!(
            record.meta("import").unwrap().as_deref(),
            Some("done-again")
        );
    }

    #[test]
    fn a_backup_is_a_readable_record() {
        let dir = temp_dir("backup");
        let record = Record::open(&dir, 1_000_000).unwrap();
        record.append(10, r#"{"i":1}"#.to_owned()).unwrap();
        let copy_dir = temp_dir("backup-copy");
        record.backup_to(copy_dir.join(FILE)).unwrap();
        let copy = Record::open(&copy_dir, 1_000_000).unwrap();
        assert_eq!(copy.last_seq(), 1);
        assert_eq!(copy.newest(1).unwrap()[0].json, r#"{"i":1}"#);
    }

    #[test]
    fn check_answers_ok() {
        let dir = temp_dir("check");
        let record = Record::open(&dir, 1_000_000).unwrap();
        record.append(10, r#"{"i":1}"#.to_owned()).unwrap();
        record.check().expect("a fresh record is intact");
    }
}
