use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn write(path: &Path, value: &impl serde::Serialize) -> Result<(), String> {
    let parent = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| "artifact path must name a file".to_string())?;
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{}.tmp-{}-{stamp}-{sequence}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(&temp)
        .map_err(|e| format!("creating temporary file for {}: {e}", path.display()))?;
    let result = (move || -> std::io::Result<()> {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, value)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        writer.get_ref().sync_all()
    })()
    .and_then(|()| fs::rename(&temp, path));
    result.map_err(|err| {
        let mut message = format!("persisting {}: {err}", path.display());
        if let Err(cleanup) = fs::remove_file(&temp) {
            message.push_str(&format!(", removing {}: {cleanup}", temp.display()));
        }
        message
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialization_failure_preserves_the_old_file_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!(
            "arazzo-write-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap_or_else(|e| panic!("{e}"));
        let path = dir.join("record.json");
        write(&path, &vec![1, 2]).unwrap_or_else(|e| panic!("{e}"));
        let unsupported = std::collections::BTreeMap::from([((1, 2), 3)]);
        assert!(write(&path, &unsupported).is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("{e}")),
            "[\n  1,\n  2\n]\n"
        );
        fs::remove_file(path).unwrap_or_else(|e| panic!("{e}"));
        fs::remove_dir(dir).unwrap_or_else(|e| panic!("{e}"));
    }
}
