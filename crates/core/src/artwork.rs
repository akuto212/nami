//! Primary images only. Each cache belongs to one signed-in account.
use crate::{
    jellyfin::{Error, Result, Session},
    settings::{Paths, atomic_write},
    storage::Database,
};
use image::{ImageReader, RgbaImage};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::Cursor,
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::{Mutex, Semaphore};

const DECODED: usize = 32 * 1024 * 1024;
const DISK: i64 = 256 * 1024 * 1024;
#[derive(Default)]
struct Memory {
    entries: HashMap<String, Arc<RgbaImage>>,
    order: VecDeque<String>,
    bytes: usize,
}
impl Memory {
    fn get(&mut self, key: &str) -> Option<Arc<RgbaImage>> {
        let hit = self.entries.get(key)?.clone();
        self.order.retain(|v| v != key);
        self.order.push_back(key.to_owned());
        Some(hit)
    }
    fn put(&mut self, key: String, image: Arc<RgbaImage>, limit: usize) {
        if let Some(old) = self.entries.insert(key.clone(), image.clone()) {
            self.bytes -= old.as_raw().len();
            self.order.retain(|v| v != &key);
        }
        self.bytes += image.as_raw().len();
        self.order.push_back(key);
        while self.bytes > limit || self.entries.len() > 2048 {
            let oldest = self.order.pop_front().unwrap();
            self.bytes -= self.entries.remove(&oldest).unwrap().as_raw().len();
        }
    }
}

pub struct Artwork {
    db: Database,
    session: Session,
    directory: PathBuf,
    memory: Mutex<Memory>,
    parallel: Semaphore,
    buckets: [Mutex<()>; 32],
}

fn decode(data: &[u8], size: u32) -> Result<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| Error::Protocol)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(size);
    limits.max_image_height = Some(size);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map(|img| img.into_rgba8())
        .map_err(|_| Error::Protocol)
}

impl Artwork {
    pub fn new(paths: &Paths, db: Database, session: Session) -> Result<Self> {
        if db.scope() != session.account().scope() {
            return Err(Error::Denied);
        }
        Ok(Self {
            directory: paths.cache.join(db.scope()),
            db,
            session,
            memory: Mutex::default(),
            parallel: Semaphore::new(4),
            buckets: std::array::from_fn(|_| Mutex::new(())),
        })
    }
    pub async fn get(&self, id: &str, tag: &str, size: u32) -> Result<Arc<RgbaImage>> {
        if !(1..=2048).contains(&size) || tag.is_empty() || tag.len() > 256 || !crate::valid_id(id)
        {
            return Err(Error::Protocol);
        }
        let digest = Sha256::digest(format!("{}:{id}:Primary:{tag}:{size}", self.db.scope()));
        let key = format!("{digest:x}");
        let _lock = self.buckets[(digest[0] % 32) as usize].lock().await;
        if let Some(hit) = self.memory.lock().await.get(&key) {
            return Ok(hit);
        }
        let _permit = self
            .parallel
            .acquire()
            .await
            .map_err(|_| Error::Cancelled)?;
        let file = self.directory.join(&key);
        let path = file.clone();
        let disk = tokio::task::spawn_blocking(move || {
            if fs::metadata(&path).ok()?.len() > 8 * 1024 * 1024 {
                return None;
            }
            let bytes = fs::read(path).ok()?;
            Some((decode(&bytes, size).ok()?, bytes.len()))
        })
        .await
        .map_err(|_| Error::Storage)?;
        let (image, len) = if let Some(cached) = disk {
            cached
        } else {
            let bytes = self.session.primary(id, tag, size).await?;
            tokio::task::spawn_blocking(move || {
                let decoded = decode(&bytes, size)?;
                fs::create_dir_all(file.parent().ok_or(Error::Storage)?)
                    .map_err(|_| Error::Storage)?;
                atomic_write(&file, &bytes)?;
                Ok::<_, Error>((decoded, bytes.len()))
            })
            .await
            .map_err(|_| Error::Storage)??
        };
        let dir = self.directory.clone();
        let name = key.clone();
        self.db
            .call(move |db| {
                let tx = db.transaction()?;
                tx.execute(
                    "INSERT OR REPLACE INTO artwork VALUES(?,?,unixepoch('subsec'))",
                    (&name, len as i64),
                )?;
                let mut used: i64 =
                    tx.query_row("SELECT COALESCE(sum(size),0) FROM artwork", [], |row| {
                        row.get(0)
                    })?;
                while used > DISK {
                    let (old, size): (String, i64) = tx.query_row(
                        "SELECT key,size FROM artwork ORDER BY accessed LIMIT 1",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )?;
                    if old.len() != 64 || !old.bytes().all(|v| v.is_ascii_hexdigit()) || size <= 0 {
                        return Err(Error::Storage);
                    }
                    match fs::remove_file(dir.join(&old)) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                            return Err(Error::Storage);
                        }
                        _ => {}
                    }
                    tx.execute("DELETE FROM artwork WHERE key=?", [old])?;
                    used -= size;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        let image = Arc::new(image);
        self.memory.lock().await.put(key, image.clone(), DECODED);
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn least_recently_used_is_evicted_under_byte_pressure() {
        let mut cache = Memory::default();
        for key in ["a", "b"] {
            cache.put(key.into(), Arc::new(RgbaImage::new(2, 2)), 32)
        }
        assert!(cache.get("a").is_some());
        cache.put("c".into(), Arc::new(RgbaImage::new(2, 2)), 32);
        assert!(cache.get("b").is_none());
        assert_eq!(cache.bytes, 32);
    }
}
