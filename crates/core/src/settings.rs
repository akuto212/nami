//! Installation preferences, written on the storage worker. No session secrets.
use crate::jellyfin::{Account, Error, Result, new_id};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Default, Clone, Copy)]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}
#[derive(Serialize, Deserialize, Default, Clone, Copy)]
pub enum Accent {
    #[default]
    Violet,
    Blue,
    Green,
    Red,
    Orange,
    Gray,
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Tracks,
    Albums,
    Artists,
    Favorites,
    Playlists,
    Search,
    Lyrics,
    Queue,
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Settings {
    pub device: String,
    pub account: Option<Account>,
    pub theme: Theme,
    pub accent: Accent,
    pub enabled_libraries: Option<BTreeSet<String>>,
    pub hidden: BTreeSet<Section>,
    pub list_views: BTreeSet<Section>,
    pub geometry: Option<(i32, i32, u32, u32, bool)>,
}
pub struct Paths {
    pub data: PathBuf,
    pub cache: PathBuf,
    config: PathBuf,
}
impl Paths {
    pub fn local() -> Result<Self> {
        let root = std::env::var_os("LOCALAPPDATA").ok_or(Error::Storage)?;
        Self::from_app_data(Path::new(&root))
    }
    fn from_app_data(root: &Path) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Error::Storage);
        }
        let current = root.join(crate::APP_NAME);
        let previous = root.join(crate::LEGACY_NAME);
        if !current.try_exists().map_err(|_| Error::Storage)?
            && previous
                .join("config/settings.toml")
                .try_exists()
                .map_err(|_| Error::Storage)?
        {
            fs::rename(previous, &current).map_err(|_| Error::Storage)?;
        }
        Self::under(current)
    }
    pub fn under(root: PathBuf) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Error::Storage);
        }
        let paths = Self {
            data: root.join("data"),
            cache: root.join("cache"),
            config: root.join("config"),
        };
        for path in [&paths.data, &paths.cache, &paths.config] {
            fs::create_dir_all(path).map_err(|_| Error::Storage)?;
        }
        Ok(paths)
    }
    pub fn load(&self) -> Result<Settings> {
        let path = self.config.join("settings.toml");
        match fs::read_to_string(path) {
            Ok(text) => {
                let settings: Settings = toml::from_str(&text).map_err(|_| Error::Storage)?;
                if !crate::valid_id(&settings.device) {
                    return Err(Error::Storage);
                }
                Ok(settings)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let settings = Settings {
                    device: new_id()?,
                    ..Settings::default()
                };
                self.save(&settings)?;
                Ok(settings)
            }
            _ => Err(Error::Storage),
        }
    }
    pub fn save(&self, settings: &Settings) -> Result<()> {
        let text = toml::to_string(settings).map_err(|_| Error::Storage)?;
        atomic_write(&self.config.join("settings.toml"), text.as_bytes())
    }
    // Called after playback, DB and artwork workers have released their handles.
    pub fn forget(&self, settings: &mut Settings) -> Result<()> {
        if let Some(account) = &settings.account {
            for parent in [&self.cache, &self.data] {
                let target = parent.join(account.scope());
                if !target.exists() {
                    continue;
                }
                let resolved = target.canonicalize().map_err(|_| Error::Storage)?;
                if resolved.parent() != Some(&parent.canonicalize().map_err(|_| Error::Storage)?)
                    || resolved.file_name() != target.file_name()
                {
                    return Err(Error::Storage);
                }
                fs::remove_dir_all(&resolved).map_err(|_| Error::Storage)?;
            }
        }
        settings.account = None;
        settings.enabled_libraries = None;
        self.save(settings)
    }
}

#[test]
fn rename_preserves_device_and_data_without_replacing_a_new_profile() {
    let root = std::env::temp_dir().join(new_id().unwrap());
    let old = root.join(crate::LEGACY_NAME);
    let previous = Paths::under(old.clone()).unwrap();
    let device = previous.load().unwrap().device;
    fs::write(previous.data.join("marker"), b"data").unwrap();
    let current = Paths::from_app_data(&root).unwrap();
    assert!(!old.exists());
    assert_eq!(current.load().unwrap().device, device);
    assert_eq!(fs::read(current.data.join("marker")).unwrap(), b"data");
    let other = Paths::under(old.clone()).unwrap().load().unwrap();
    assert_ne!(other.device, device);
    assert_eq!(
        Paths::from_app_data(&root).unwrap().load().unwrap().device,
        device
    );
    assert!(old.is_dir());
    fs::remove_dir_all(root).unwrap();
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension(new_id()?);
    let mut file = fs::File::create_new(&temp).map_err(|_| Error::Storage)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if result.and_then(|_| fs::rename(&temp, path)).is_err() {
        let _ = fs::remove_file(temp);
        return Err(Error::Storage);
    }
    Ok(())
}
