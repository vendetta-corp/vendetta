//! The volumes of a runtime with no root (`NO_ROOT_ENV`): a sandbox's all on
//! one disk, which has the size and holds a folder for each. A record on the
//! disk says which folder is which volume's: each made is a new, empty one,
//! and one removed is deleted by the sandbox's next start. The disk goes with
//! its last volume.

use crate::{Fake, read_json, remove_tree, safe, write_json};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};
use vendetta_provision::{ImageUser, VolumeInfo};

/// What a disk is made with when no size is asked for.
const SIZE: u64 = 10 << 30;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Kept {
    /// Its folder on the disk.
    folder: String,
    labels: BTreeMap<String, String>,
    user: ImageUser,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Disk {
    size: u64,
    /// How many folders were ever made on it.
    made: u64,
    volumes: BTreeMap<String, Kept>,
    /// The folders of the volumes removed since the last start.
    removed: Vec<String>,
}

impl Fake {
    fn disk(&self, group: &str) -> PathBuf {
        self.root.join("disks").join(safe(group))
    }

    fn read_disk(&self, group: &str) -> Result<Option<Disk>> {
        read_json(&self.disk(group).join("disk.json"))
    }

    fn write_disk(&self, group: &str, disk: &Disk) -> Result<()> {
        write_json(&self.disk(group).join("disk.json"), disk)
    }

    /// The disk volume `name` is on, by its group.
    fn disk_of(&self, name: &str) -> Result<Option<(String, Disk)>> {
        let Ok(disks) = fs::read_dir(self.root.join("disks")) else {
            return Ok(None);
        };
        for entry in disks {
            let group = entry?.file_name().to_string_lossy().into_owned();
            if let Some(disk) = self.read_disk(&group)?
                && disk.volumes.contains_key(name)
            {
                return Ok(Some((group, disk)));
            }
        }
        Ok(None)
    }

    pub fn disk_volume_create(
        &self,
        name: &str,
        labels: Vec<(String, String)>,
        group: &str,
        size: Option<u64>,
        user: ImageUser,
    ) -> Result<()> {
        ensure!(!group.is_empty(), "{name}: a volume's group is not named");
        ensure!(user.uid != 0, "{name}: whose the volume is was not said");
        ensure!(
            self.disk_of(name)?.is_none(),
            "{name}: there is a volume of that name, and what it holds would be handed over"
        );
        let mut disk = self.read_disk(group)?.unwrap_or_default();
        disk.size = disk.size.max(size.unwrap_or(SIZE));
        disk.made += 1;
        let folder = format!("{}-{}", safe(name), disk.made);
        fs::create_dir_all(self.disk(group).join("data").join(&folder))?;
        let kept = Kept {
            folder,
            labels: labels.into_iter().collect(),
            user,
        };
        disk.volumes.insert(name.to_owned(), kept);
        self.write_disk(group, &disk)
    }

    pub fn disk_volume(&self, name: &str) -> Result<Option<VolumeInfo>> {
        let Some((_, mut disk)) = self.disk_of(name)? else {
            return Ok(None);
        };
        let kept = disk.volumes.remove(name).context("No such volume")?;
        Ok(Some(VolumeInfo {
            labels: kept.labels,
            user: Some(kept.user),
        }))
    }

    pub fn disk_volume_grow(&self, name: &str, size: u64) -> Result<()> {
        let (group, mut disk) = self
            .disk_of(name)?
            .with_context(|| format!("no such volume: {name}"))?;
        ensure!(
            size >= disk.size,
            "{name}: its disk is {} bytes, and a disk never shrinks",
            disk.size
        );
        disk.size = size;
        self.write_disk(&group, &disk)
    }

    pub fn disk_volume_remove(&self, name: &str) -> Result<()> {
        let (group, mut disk) = self
            .disk_of(name)?
            .with_context(|| format!("no such volume: {name}"))?;
        let kept = disk.volumes.remove(name).context("No such volume")?;
        disk.removed.push(kept.folder);
        if disk.volumes.is_empty() {
            return remove_tree(&self.disk(&group));
        }
        self.write_disk(&group, &disk)
    }

    /// The folder volume `name` is, which was made: a run makes none.
    pub fn disk_folder(&self, name: &str) -> Result<PathBuf> {
        let (group, disk) = self
            .disk_of(name)?
            .with_context(|| format!("no such volume: {name}"))?;
        Ok(self
            .disk(&group)
            .join("data")
            .join(&disk.volumes[name].folder))
    }

    /// Refuses `volumes` a sandbox of an image of `user` cannot be made with:
    /// nobody here can give one user's files to another.
    pub fn disk_check<'a>(
        &self,
        volumes: impl Iterator<Item = &'a str>,
        user: ImageUser,
    ) -> Result<()> {
        let mut on = None;
        for name in volumes {
            let (group, disk) = self
                .disk_of(name)?
                .with_context(|| format!("no such volume: {name}"))?;
            let whose = disk.volumes[name].user;
            ensure!(whose == user, "{name} is {whose}'s, and the image {user}'s");
            ensure!(
                on.get_or_insert_with(|| group.clone()) == &group,
                "{name} is on another disk than the sandbox's others"
            );
        }
        Ok(())
    }

    /// Deletes what the removed volumes of the disk that volume `name` is on
    /// held; what cannot be stays, and stops nothing.
    pub fn disk_clean(&self, name: &str) -> Result<()> {
        let Some((group, mut disk)) = self.disk_of(name)? else {
            return Ok(());
        };
        let data = self.disk(&group).join("data");
        disk.removed
            .retain(|folder| remove_tree(&data.join(folder)).is_err());
        self.write_disk(&group, &disk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: ImageUser = ImageUser {
        uid: 1000,
        gid: 1000,
    };

    fn make(fake: &Fake, name: &str, size: Option<u64>) -> Result<()> {
        let labels = vec![("a".to_owned(), "b".to_owned())];
        fake.disk_volume_create(name, labels, "box", size, USER)
    }

    #[test]
    fn a_volume_made_again_is_empty_and_the_old_one_goes_at_the_next_start() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::at(root.path());
        make(&fake, "one", None).unwrap();
        make(&fake, "two", None).unwrap();
        let first = fake.disk_folder("one").unwrap();
        fs::write(first.join("kept"), "").unwrap();
        let again = make(&fake, "one", None).unwrap_err().to_string();
        assert!(again.contains("handed over"), "{again}");
        fake.disk_volume_remove("one").unwrap();
        assert_eq!(fake.disk_volume("one").unwrap(), None);
        make(&fake, "one", None).unwrap();
        let second = fake.disk_folder("one").unwrap();
        assert_eq!(fs::read_dir(&second).unwrap().count(), 0);
        assert!(first.exists(), "only a start deletes it");
        fake.disk_clean("one").unwrap();
        assert!(!first.exists() && second.exists());
        fake.disk_volume_remove("one").unwrap();
        fake.disk_volume_remove("two").unwrap();
        assert!(!root.path().join("disks/box").exists());
    }

    #[test]
    fn a_disk_grows_never_shrinks_and_keeps_whose_it_is() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::at(root.path());
        make(&fake, "one", Some(4 << 30)).unwrap();
        make(&fake, "two", Some(4 << 30)).unwrap();
        for (name, size, fine) in [
            ("one", 8 << 30, true),
            ("two", 8 << 30, true),
            ("two", 4 << 30, false),
            ("gone", 9 << 30, false),
        ] {
            assert_eq!(
                fake.disk_volume_grow(name, size).is_ok(),
                fine,
                "{name} {size}"
            );
        }
        let volumes = || ["one", "two"].into_iter();
        assert_eq!(fake.disk_volume("one").unwrap().unwrap().user, Some(USER));
        fake.disk_check(volumes(), USER).unwrap();
        let other = ImageUser { uid: 1001, ..USER };
        let refused = fake.disk_check(volumes(), other).unwrap_err().to_string();
        assert!(refused.contains("1000:1000"), "{refused}");
        assert!(fake.disk_check(["three"].into_iter(), USER).is_err());
    }
}
