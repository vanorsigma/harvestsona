use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
};

use anyhow::Result;
use tauri::{AppHandle, Manager as _};
use tauri_plugin_log::{
    fern::{self, Output},
    log::{info, LevelFilter},
};

const MAX_LOG_SIZE: u64 = 5 * 1024 * 1024;

struct RotatingFile {
    base: PathBuf,
    max_size: u64,
    file: File,
    size: u64,
    buffer: Vec<u8>,
    rotation_disabled: bool,
}

impl RotatingFile {
    fn open(base: PathBuf, max_size: u64) -> io::Result<Self> {
        if let Some(parent) = base.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&base)?;
        let size = file.metadata()?.len();
        Ok(Self {
            base,
            max_size,
            file,
            size,
            buffer: Vec::new(),
            rotation_disabled: false,
        })
    }

    fn numbered(&self, n: u8) -> PathBuf {
        let mut path = self.base.clone().into_os_string();
        path.push(format!(".{n}"));
        PathBuf::from(path)
    }

    fn rotate(&mut self) {
        let _ = fs::remove_file(self.numbered(2));
        match fs::rename(self.numbered(1), self.numbered(2)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                let _ = fs::remove_file(self.numbered(1));
            }
        }
        if let Err(e) = fs::rename(&self.base, self.numbered(1)) {
            let _ = writeln!(
                io::stderr(),
                "log rotation: could not rename {:?}: {e}; will retry",
                self.base
            );
            return;
        }
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.base)
        {
            Ok(file) => {
                self.size = file.metadata().map(|m| m.len()).unwrap_or(0);
                self.file = file;
            }
            Err(e) => {
                let _ = fs::rename(self.numbered(1), &self.base);
                let _ = writeln!(
                    io::stderr(),
                    "log rotation: could not reopen {:?}: {e}; rotation disabled",
                    self.base
                );
                self.rotation_disabled = true;
            }
        }
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // ponytail: only buffers; relies on fern flushing after every record.
        self.buffer.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return self.file.flush();
        }
        if !self.rotation_disabled
            && self.size > 0
            && self.size + self.buffer.len() as u64 > self.max_size
        {
            self.rotate();
        }
        let result = self.file.write_all(&self.buffer);
        if result.is_ok() {
            self.size += self.buffer.len() as u64;
        }
        self.buffer.clear();
        result?;
        self.file.flush()
    }
}

pub fn init(app: &AppHandle) -> Result<()> {
    let dispatch = fern::Dispatch::new()
        .format(|out, message, record| {
            let now = chrono::Utc::now();
            out.finish(format_args!(
                "[{}][{}][{}][{}] {}",
                now.format("%Y-%m-%d"),
                now.format("%H:%M:%S"),
                record.target(),
                record.level(),
                message
            ))
        })
        .level(LevelFilter::Debug)
        .chain(std::io::stdout());

    let dispatch = match app.path().app_log_dir() {
        Ok(log_dir) => match RotatingFile::open(log_dir.join("app.log"), MAX_LOG_SIZE) {
            Ok(file) => dispatch.chain(Output::writer(Box::new(file), "\n")),
            Err(e) => {
                let _ = writeln!(io::stderr(), "logging: file target unavailable: {e}");
                dispatch
            }
        },
        Err(e) => {
            let _ = writeln!(io::stderr(), "logging: log dir unavailable: {e}");
            dispatch
        }
    };

    dispatch.apply()?;
    info!("Logging initialized at debug level");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "harvestsona-log-test-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn rotates_into_three_files() {
        let dir = test_dir("three");
        let _ = fs::remove_dir_all(&dir);
        let base = dir.join("app.log");

        let mut file = RotatingFile::open(base.clone(), 16).unwrap();
        for _ in 0..100 {
            file.write_all(b"0123456789\n").unwrap();
            file.flush().unwrap();
        }
        drop(file);

        let current = fs::read_to_string(&base).unwrap();
        let first = fs::read_to_string(dir.join("app.log.1")).unwrap();
        assert_eq!(current.lines().count(), 1);
        assert_eq!(first.lines().count(), 1);
        assert!(current.ends_with("0123456789\n"));
        assert!(dir.join("app.log.2").exists());
        assert!(!dir.join("app.log.3").exists());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn keeps_newest_to_oldest_order() {
        let dir = test_dir("order");
        let _ = fs::remove_dir_all(&dir);
        let base = dir.join("app.log");

        let mut file = RotatingFile::open(base.clone(), 5).unwrap();
        for line in ["aaaa\n", "bbbb\n", "cccc\n"] {
            file.write_all(line.as_bytes()).unwrap();
            file.flush().unwrap();
        }
        drop(file);

        assert_eq!(fs::read_to_string(&base).unwrap(), "cccc\n");
        assert_eq!(fs::read_to_string(dir.join("app.log.1")).unwrap(), "bbbb\n");
        assert_eq!(fs::read_to_string(dir.join("app.log.2")).unwrap(), "aaaa\n");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rotates_oversized_file_on_first_record() {
        let dir = test_dir("oversized");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let base = dir.join("app.log");
        fs::write(&base, b"old content that is already too long\n").unwrap();

        let mut file = RotatingFile::open(base.clone(), 16).unwrap();
        file.write_all(b"new\n").unwrap();
        file.flush().unwrap();
        drop(file);

        assert_eq!(fs::read_to_string(&base).unwrap(), "new\n");
        assert_eq!(
            fs::read_to_string(dir.join("app.log.1")).unwrap(),
            "old content that is already too long\n"
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_failure_drops_oldest_and_keeps_rotating() {
        let dir = test_dir("rename-fail");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("app.log.2")).unwrap();
        let base = dir.join("app.log");

        let mut file = RotatingFile::open(base.clone(), 8).unwrap();
        for line in ["aaaa\n", "bbbb\n", "cccc\n"] {
            file.write_all(line.as_bytes()).unwrap();
            file.flush().unwrap();
        }
        drop(file);

        assert_eq!(fs::read_to_string(&base).unwrap(), "cccc\n");
        assert_eq!(fs::read_to_string(dir.join("app.log.1")).unwrap(), "bbbb\n");

        let _ = fs::remove_dir_all(dir);
    }
}
