//! At-most-once execution: a post id is written to an append-only file (and synced) before
//! anything is executed for it, so a crash or a restart never trades the same post twice.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

pub struct ClaimLog {
    file: File,
    seen: HashSet<String>,
}

impl ClaimLog {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let mut seen = HashSet::new();
        if let Ok(f) = File::open(path) {
            for line in BufReader::new(f).lines() {
                let line = line?;
                let id = line.trim();
                if !id.is_empty() {
                    seen.insert(id.to_string());
                }
            }
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self { file, seen })
    }

    /// True the first time `id` is claimed (and it is now on disk); false ever after.
    pub fn claim(&mut self, id: &str) -> std::io::Result<bool> {
        if self.seen.contains(id) {
            return Ok(false);
        }
        writeln!(self.file, "{id}")?;
        self.file.sync_data()?;
        self.seen.insert(id.to_string());
        Ok(true)
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("redart-claims-{}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        let mut log = ClaimLog::open(&dir).unwrap();
        assert!(log.claim("190").unwrap());
        assert!(!log.claim("190").unwrap());
        drop(log);
        let mut again = ClaimLog::open(&dir).unwrap();
        assert!(!again.claim("190").unwrap(), "still claimed after a restart");
        assert!(again.claim("191").unwrap());
        assert_eq!(again.len(), 2);
        let _ = std::fs::remove_file(&dir);
    }
}
