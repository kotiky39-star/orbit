//! Small durable history in the application's private directory.
//! TSV remains compatible with version 1.1.0; never replace the old file on write failure.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

pub const MAX_ROWS: usize = 200;
const MAX_FILE: u64 = 128 * 1024;
type Row = (String, String);

pub fn load(path: &Path) -> io::Result<Vec<Row>> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "слишком большой файл истории",
        ));
    }
    let text =
        std::str::from_utf8(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut rows = Vec::new();
    for line in text.lines().take(MAX_ROWS) {
        let (when, what) = line
            .split_once('\t')
            .filter(|(w, s)| !w.is_empty() && !s.is_empty())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "повреждённая строка истории")
            })?;
        rows.push((when.to_owned(), what.to_owned()));
    }
    Ok(rows)
}

pub fn save(path: &Path, rows: &[Row]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "нет каталога"))?;
    fs::create_dir_all(parent)?;
    let temp = path.with_extension("tsv.tmp");
    let mut out = String::new();
    for (when, summary) in rows.iter().take(MAX_ROWS) {
        if when.is_empty()
            || summary.is_empty()
            || out
                .len()
                .saturating_add(when.len())
                .saturating_add(summary.len())
                .saturating_add(2)
                > MAX_FILE as usize
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "недопустимый размер записи",
            ));
        }
        out.push_str(&when.replace(['\t', '\n', '\r'], " "));
        out.push('\t');
        out.push_str(&summary.replace(['\t', '\n', '\r'], " "));
        out.push('\n');
    }
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .truncate(true)
            .create(true)
            .open(&temp)?;
        f.write_all(out.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temp, path)?;
        File::open(parent)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Dir(std::path::PathBuf);
    impl Dir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "orbit-history-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> std::path::PathBuf {
            self.0.join("history.tsv")
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[test]
    fn missing_is_empty() {
        let d = Dir::new();
        assert!(load(&d.path()).unwrap().is_empty());
    }
    #[test]
    fn storage_round_trips_cyrillic_and_caps_rows() {
        let d = Dir::new();
        let rows = (0..210)
            .map(|i| (i.to_string(), "Чита: готово".to_string()))
            .collect::<Vec<_>>();
        save(&d.path(), &rows).unwrap();
        assert_eq!(load(&d.path()).unwrap(), rows[..200]);
    }
    #[test]
    fn failed_save_preserves_previous_data() {
        let d = Dir::new();
        let rows = vec![("1".into(), "целый".into())];
        save(&d.path(), &rows).unwrap();
        fs::create_dir(d.path().with_extension("tsv.tmp")).unwrap();
        assert!(save(&d.path(), &[("2".into(), "новый".into())]).is_err());
        assert_eq!(load(&d.path()).unwrap(), rows);
    }
    #[test]
    fn rejects_corruption_and_oversize() {
        let d = Dir::new();
        for data in [
            vec![0xff],
            b"bad line".to_vec(),
            vec![b'x'; MAX_FILE as usize + 1],
        ] {
            fs::write(d.path(), data).unwrap();
            assert!(load(&d.path()).is_err());
        }
    }
    #[test]
    fn sanitizes_field_separators() {
        let d = Dir::new();
        save(&d.path(), &[("a\rb".into(), "x\ny\tz".into())]).unwrap();
        assert_eq!(load(&d.path()).unwrap(), [("a b".into(), "x y z".into())]);
    }
}
