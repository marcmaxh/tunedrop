//! Saved settings and the user's own profiles, kept as one JSON file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::profile::{Destination, Profile};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Profiles the user saved (built-ins are not stored).
    pub custom_profiles: Vec<Profile>,
    pub default_profile: String,
    /// Where "Save to a folder" goes.
    pub save_folder: Option<PathBuf>,
    /// The "Automatically Add to iTunes" folder, chosen by the user.
    pub itunes_folder: Option<PathBuf>,
    /// Where YouTube downloads go (default: the save folder's "YouTube" subfolder).
    pub youtube_folder: Option<PathBuf>,
    /// Where "Choose songs…" / "Choose a folder…" always open (default: Downloads).
    pub pick_folder: Option<PathBuf>,
    /// "Add to iTunes" switched on/off for built-in profiles (which are not stored).
    pub destination_overrides: std::collections::BTreeMap<String, Option<Destination>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            custom_profiles: vec![],
            default_profile: "mp3-best".into(),
            save_folder: None,
            itunes_folder: None,
            youtube_folder: None,
            pick_folder: None,
            destination_overrides: Default::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("built-in profiles can't be changed")]
    BuiltIn,
    #[error("no such profile")]
    NotFound,
    #[error("the name is empty or already used")]
    BadName,
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Writes atomically: a crash never leaves a half-written settings file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).expect("settings serialize"))?;
        std::fs::rename(&tmp, path)
    }

    /// Built-ins first, then the user's own, default marked by id.
    pub fn profiles(&self) -> Vec<Profile> {
        let mut all = Profile::built_ins();
        for p in &mut all {
            if let Some(d) = self.destination_overrides.get(&p.id) {
                p.destination = d.clone();
            }
        }
        all.extend(self.custom_profiles.iter().cloned());
        all
    }

    /// Switches "Add to iTunes" on or off for a profile (`None` = save to the folder).
    pub fn set_destination(&mut self, id: &str, destination: Option<Destination>) -> Result<(), ProfileError> {
        if Profile::built_ins().iter().any(|p| p.id == id) {
            self.destination_overrides.insert(id.to_owned(), destination);
            return Ok(());
        }
        let p = self.custom_profiles.iter_mut().find(|p| p.id == id).ok_or(ProfileError::NotFound)?;
        p.destination = destination;
        Ok(())
    }

    pub fn profile(&self, id: &str) -> Option<Profile> {
        self.profiles().into_iter().find(|p| p.id == id)
    }

    /// The default profile; falls back to the first built-in if it was deleted.
    pub fn default_profile(&self) -> Profile {
        self.profile(&self.default_profile).unwrap_or_else(|| Profile::built_ins().remove(0))
    }

    fn name_free(&self, name: &str, except: Option<&str>) -> bool {
        let n = name.trim();
        !n.is_empty()
            && !self.profiles().iter().any(|p| Some(p.id.as_str()) != except && p.name.trim().eq_ignore_ascii_case(n))
    }

    /// Adds a new user profile; returns its id.
    pub fn add_profile(&mut self, mut p: Profile) -> Result<String, ProfileError> {
        if !self.name_free(&p.name, None) {
            return Err(ProfileError::BadName);
        }
        let mut n = self.custom_profiles.len() + 1;
        while self.profile(&format!("custom-{n}")).is_some() {
            n += 1;
        }
        p.id = format!("custom-{n}");
        p.name = p.name.trim().to_owned();
        p.built_in = false;
        let id = p.id.clone();
        self.custom_profiles.push(p);
        Ok(id)
    }

    pub fn rename_profile(&mut self, id: &str, name: &str) -> Result<(), ProfileError> {
        if Profile::built_ins().iter().any(|p| p.id == id) {
            return Err(ProfileError::BuiltIn);
        }
        if !self.name_free(name, Some(id)) {
            return Err(ProfileError::BadName);
        }
        let p = self.custom_profiles.iter_mut().find(|p| p.id == id).ok_or(ProfileError::NotFound)?;
        p.name = name.trim().to_owned();
        Ok(())
    }

    pub fn delete_profile(&mut self, id: &str) -> Result<(), ProfileError> {
        if Profile::built_ins().iter().any(|p| p.id == id) {
            return Err(ProfileError::BuiltIn);
        }
        let before = self.custom_profiles.len();
        self.custom_profiles.retain(|p| p.id != id);
        if self.custom_profiles.len() == before {
            return Err(ProfileError::NotFound);
        }
        if self.default_profile == id {
            self.default_profile = Profile::built_ins()[0].id.clone();
        }
        Ok(())
    }

    pub fn set_default(&mut self, id: &str) -> Result<(), ProfileError> {
        self.profile(id).ok_or(ProfileError::NotFound)?;
        self.default_profile = id.to_owned();
        Ok(())
    }

    /// Where a profile's files go: iTunes if chosen *and* its folder is set
    /// (and iTunes exists on this platform), otherwise the save folder.
    pub fn resolve_destination(&self, p: &Profile, itunes_available: bool, fallback: &Path) -> ResolvedDestination {
        let save = self.save_folder.clone().unwrap_or_else(|| fallback.to_path_buf());
        match &p.destination {
            Some(Destination::ITunes) if itunes_available && p.target.format.itunes_importable() => {
                match &self.itunes_folder {
                    Some(f) => ResolvedDestination::ITunes(f.clone()),
                    None => ResolvedDestination::ITunesNotSet { fallback: save },
                }
            }
            Some(Destination::Folder(f)) => ResolvedDestination::Folder(f.clone()),
            _ => ResolvedDestination::Folder(save),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "path")]
pub enum ResolvedDestination {
    #[serde(rename = "itunes")]
    ITunes(PathBuf),
    /// "Add to iTunes" is on but no folder was chosen yet.
    ITunesNotSet {
        fallback: PathBuf,
    },
    Folder(PathBuf),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{OutputFormat, Quality, Target};

    fn custom(name: &str) -> Profile {
        Profile {
            id: String::new(),
            name: name.into(),
            built_in: false,
            target: Target { format: OutputFormat::Aac, quality: Quality::Cbr(256), advanced: Default::default() },
            destination: None,
        }
    }

    #[test]
    fn first_start_default_is_mp3_best() {
        let s = Settings::default();
        assert_eq!(s.default_profile().name, "MP3 best (V0)");
        assert_eq!(s.profiles().len(), 4);
    }

    #[test]
    fn add_rename_default_delete() {
        let mut s = Settings::default();
        let id = s.add_profile(custom("For the car")).unwrap();
        assert_eq!(s.add_profile(custom("for the car ")), Err(ProfileError::BadName));
        assert_eq!(s.add_profile(custom("MP3 best (V0)")), Err(ProfileError::BadName));
        assert_eq!(s.add_profile(custom("  ")), Err(ProfileError::BadName));
        s.rename_profile(&id, "Car").unwrap();
        assert_eq!(s.profile(&id).unwrap().name, "Car");
        s.set_default(&id).unwrap();
        assert_eq!(s.default_profile().id, id);
        s.delete_profile(&id).unwrap();
        assert_eq!(s.default_profile().id, "mp3-best", "falls back after deleting the default");
    }

    #[test]
    fn built_ins_are_protected() {
        let mut s = Settings::default();
        assert_eq!(s.delete_profile("mp3-best"), Err(ProfileError::BuiltIn));
        assert_eq!(s.rename_profile("mp3-best", "x"), Err(ProfileError::BuiltIn));
        assert!(s.set_default("apple-lossless").is_ok());
        assert_eq!(s.set_default("nope"), Err(ProfileError::NotFound));
    }

    #[test]
    fn save_and_load_roundtrip_and_tolerate_garbage() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("sub/settings.json");
        let mut s = Settings::default();
        s.add_profile(custom("Mine")).unwrap();
        s.save_folder = Some("/music/ünï".into());
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        std::fs::write(&path, b"{ broken").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn add_to_itunes_can_be_switched_for_built_ins_and_own_profiles() {
        let mut s = Settings::default();
        assert_eq!(s.profile("mp3-best").unwrap().destination, Some(Destination::ITunes));
        s.set_destination("mp3-best", None).unwrap();
        assert_eq!(s.profile("mp3-best").unwrap().destination, None);
        let id = s.add_profile(custom("Mine")).unwrap();
        s.set_destination(&id, Some(Destination::ITunes)).unwrap();
        assert_eq!(s.profile(&id).unwrap().destination, Some(Destination::ITunes));
        assert_eq!(s.set_destination("nope", None), Err(ProfileError::NotFound));
        // Survives a save/load.
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("s.json");
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).profile("mp3-best").unwrap().destination, None);
    }

    #[test]
    fn destination_resolution() {
        let mut s = Settings::default();
        let mp3 = s.default_profile();
        let fb = Path::new("/home/u/Music/Tunedrop");
        assert_eq!(s.resolve_destination(&mp3, true, fb), ResolvedDestination::ITunesNotSet { fallback: fb.into() });
        assert_eq!(s.resolve_destination(&mp3, false, fb), ResolvedDestination::Folder(fb.into()), "Linux");
        s.itunes_folder = Some("/it".into());
        assert_eq!(s.resolve_destination(&mp3, true, fb), ResolvedDestination::ITunes("/it".into()));
        let mut flac = custom("F");
        flac.target.format = OutputFormat::Flac;
        flac.destination = Some(Destination::ITunes);
        assert_eq!(
            s.resolve_destination(&flac, true, fb),
            ResolvedDestination::Folder(fb.into()),
            "iTunes can't take FLAC"
        );
    }
}
