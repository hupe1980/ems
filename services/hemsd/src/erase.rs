//! Erase a household from its box, before the box goes to another one.
//!
//! Offline, with the service stopped. Erasing under a running guard would drop
//! the § 14a session a network operator opened and the failsafe beside it, while
//! devices are being controlled; the exclusive locks on the configuration and on
//! either store are what refuse it.
//!
//! The record store goes **last**. It holds what says this box is somebody's —
//! and what says evidence is still owed — so a run that fails half way leaves a
//! box that still refuses for the same reasons, and running it again finishes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use time::OffsetDateTime;

use crate::Settings;
use crate::runtime::installation;
use crate::series::{Series, import};
use crate::store::Store;

/// What an erasure removed. Counts and paths, and nothing about the household.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Receipt {
    /// When it finished. `None` for a box that was only looked at.
    #[serde(with = "time::serde::rfc3339::option")]
    pub erased_at: Option<OffsetDateTime>,
    /// Entries per table of the record store.
    pub records: BTreeMap<String, u64>,
    /// Series per measurement of the measurement store.
    pub series: BTreeMap<String, u64>,
    /// Files removed beside the configuration.
    pub files: Vec<PathBuf>,
    /// Evidence the fleet had not taken. Once `erased_at` is set it exists
    /// nowhere.
    pub evidence_owed: u64,
    /// The configuration, which is the installer's and stays. It still
    /// describes the household.
    pub kept: PathBuf,
}

/// A stopped box, opened and held so that no gateway can start on it.
pub struct Household {
    store: Option<Store>,
    series: Option<Series>,
    files: Vec<PathBuf>,
    config: PathBuf,
    _exclusive: std::fs::File,
}

impl Household {
    /// Open everything the configuration names.
    ///
    /// Nothing is created: a store that is configured and not there has nothing
    /// in it to erase.
    ///
    /// # Errors
    /// Where the configuration or a store is held, which is what a running
    /// gateway looks like.
    pub fn open(config: &Path, settings: &Settings) -> anyhow::Result<Self> {
        let held = "stop the gateway first; its stores are in use or cannot be opened";
        // The gateway works on the file a link points to, and keeps what
        // belongs to it there.
        let config = config
            .canonicalize()
            .with_context(|| format!("cannot find {}", config.display()))?;
        let exclusive = installation::lock(&config).context(held)?;
        // A box whose Setup was never finished has a store and no line that
        // names it.
        let store = settings
            .store_path
            .clone()
            .or_else(|| Some(config.with_added_extension("redb")))
            .filter(|path| path.exists())
            .map(|path| Store::open(&path))
            .transpose()
            .context(held)?;
        let series = settings
            .series
            .as_ref()
            .filter(|series| import::exists(&series.path))
            .map(|series| Series::open(&series.path, series.keep_days))
            .transpose()
            .context(held)?;
        Ok(Self {
            store,
            series,
            files: installation::leftovers(&config)?,
            config,
            _exclusive: exclusive,
        })
    }

    /// What is there, without removing any of it.
    ///
    /// # Errors
    /// Where a store cannot be read.
    pub fn contents(&self) -> anyhow::Result<Receipt> {
        let (records, owed) = match &self.store {
            Some(store) => (store.contents()?, store.backlog()?),
            None => (BTreeMap::new(), crate::store::Backlog::default()),
        };
        Ok(Receipt {
            erased_at: None,
            records,
            series: match &self.series {
                Some(series) => series.contents()?,
                None => BTreeMap::new(),
            },
            files: self.files.clone(),
            evidence_owed: u64::try_from(owed.events + owed.quarter_hours + owed.outbound)
                .unwrap_or(u64::MAX),
            kept: self.config.clone(),
        })
    }

    /// Remove all of it.
    ///
    /// # Errors
    /// [`crate::store::StoreError::EvidenceNotForwarded`] where the fleet is
    /// owed evidence and `discard_owed_evidence` does not say to destroy it, with
    /// nothing removed; or the first store or file that could not be removed, in
    /// which case running it again continues.
    pub fn erase(
        self,
        discard_owed_evidence: bool,
        now: OffsetDateTime,
    ) -> anyhow::Result<Receipt> {
        if let Some(store) = &self.store
            && !discard_owed_evidence
        {
            store.nothing_owed()?;
        }
        let receipt = self.contents()?;
        let again = "the erasure is not complete; run it again";
        if let Some(series) = self.series {
            series.erase().context(again)?;
        }
        for file in &self.files {
            std::fs::remove_file(file)
                .with_context(|| format!("cannot remove {}", file.display()))
                .context(again)?;
        }
        if let Some(mut store) = self.store {
            store.factory_reset_discarding_evidence().context(again)?;
        }
        Ok(Receipt {
            erased_at: Some(now),
            ..receipt
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SeriesSettings;
    use crate::store::StoreError;
    use ems_core::prelude::Power;

    const NOW: OffsetDateTime = time::macros::datetime!(2026-12-10 12:00 UTC);
    /// Nothing else on the disk would contain this by chance.
    const MARK: &str = "familie-mustermann-wallbox";

    struct LivedIn {
        directory: PathBuf,
        config: PathBuf,
        settings: Settings,
    }

    impl LivedIn {
        /// A box with a credential, a goal, an installation journal and more
        /// than a day of seconds, so the quarter-hour tier has something in it.
        fn for_a_day() -> Self {
            let directory =
                std::env::temp_dir().join(format!("ems-erase-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&directory).unwrap();
            let config = directory.join("house.toml");
            std::fs::write(&config, "# the installer's").unwrap();
            for beside in ["apply.json", "ems-previous", "apply.json.1f.tmp"] {
                std::fs::write(config.with_added_extension(beside), MARK).unwrap();
            }
            let settings = Settings {
                store_path: Some(directory.join("house.redb")),
                series: Some(SeriesSettings {
                    path: directory.join("series"),
                    keep_days: 7,
                }),
                ..Settings::default()
            };
            let made = Self {
                directory,
                config,
                settings,
            };
            let store = made.store();
            store.put_api_token(MARK).unwrap();
            store.put_manager(MARK, MARK).unwrap();
            drop(store);
            let series = made.series();
            for minute in (0..(26 * 60_i32)).rev() {
                series
                    .record(
                        OffsetDateTime::now_utc() - time::Duration::minutes(minute.into()),
                        &[(MARK, Power::new(f64::from(minute)))],
                    )
                    .unwrap();
            }
            series.close().unwrap();
            made
        }

        fn store(&self) -> Store {
            Store::open(self.settings.store_path.as_deref().unwrap()).unwrap()
        }

        fn series(&self) -> Series {
            Series::open(&self.settings.series.as_ref().unwrap().path, 7).unwrap()
        }

        fn open(&self) -> anyhow::Result<Household> {
            Household::open(&self.config, &self.settings)
        }

        /// Every file whose bytes still name the household.
        fn files_naming_the_household(&self) -> Vec<PathBuf> {
            fn walk(directory: &Path, found: &mut Vec<PathBuf>) {
                for entry in std::fs::read_dir(directory).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        walk(&path, found);
                    } else if std::fs::read(&path)
                        .unwrap()
                        .windows(MARK.len())
                        .any(|bytes| bytes == MARK.as_bytes())
                    {
                        found.push(path);
                    }
                }
            }
            let mut found = Vec::new();
            walk(&self.directory, &mut found);
            found
        }
    }

    impl Drop for LivedIn {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn nothing_of_the_household_is_left_on_the_disk() {
        let lived_in = LivedIn::for_a_day();
        assert_ne!(lived_in.files_naming_the_household(), [] as [PathBuf; 0]);

        let receipt = lived_in.open().unwrap().erase(false, NOW).unwrap();

        assert_eq!(receipt.erased_at, Some(NOW));
        assert_eq!(receipt.records.get("managers"), Some(&1));
        assert_eq!(receipt.series.get("power_observations"), Some(&1));
        assert_eq!(receipt.files.len(), 3);
        assert!(!serde_json::to_string(&receipt).unwrap().contains(MARK));

        assert_eq!(lived_in.files_naming_the_household(), [] as [PathBuf; 0]);
        assert!(lived_in.store().contents().unwrap().is_empty());
        assert!(lived_in.series().contents().unwrap().is_empty());
        assert!(
            lived_in.config.exists(),
            "the configuration is not the box's"
        );
    }

    #[test]
    fn an_erased_box_records_again_and_an_erasure_can_be_repeated() {
        let lived_in = LivedIn::for_a_day();
        lived_in.open().unwrap().erase(false, NOW).unwrap();
        lived_in.open().unwrap().erase(false, NOW).unwrap();

        let series = lived_in.series();
        series
            .record(OffsetDateTime::now_utc(), &[("grid", Power::new(1.0))])
            .unwrap();
        assert_eq!(
            series.contents().unwrap().get("power_observations"),
            Some(&1)
        );
    }

    #[test]
    fn an_erasure_interrupted_after_the_series_completes_when_repeated() {
        let lived_in = LivedIn::for_a_day();
        lived_in.series().erase().unwrap();

        let receipt = lived_in.open().unwrap().erase(false, NOW).unwrap();
        assert_eq!(receipt.records.get("managers"), Some(&1));
        assert_eq!(lived_in.files_naming_the_household(), [] as [PathBuf; 0]);
    }

    #[test]
    fn looking_removes_nothing_and_so_does_a_refusal() {
        let lived_in = LivedIn::for_a_day();
        lived_in
            .store()
            .queue_event("urn:uuid:1", "energy.hems.test", b"{}", NOW)
            .unwrap();
        let before = lived_in.open().unwrap().contents().unwrap();
        assert_eq!((before.erased_at, before.evidence_owed), (None, 1));

        let refused = lived_in.open().unwrap().erase(false, NOW).unwrap_err();
        assert!(
            matches!(
                refused.downcast_ref(),
                Some(StoreError::EvidenceNotForwarded { outbound: 1, .. })
            ),
            "{refused:#}"
        );
        assert_eq!(lived_in.open().unwrap().contents().unwrap(), before);

        let receipt = lived_in.open().unwrap().erase(true, NOW).unwrap();
        assert_eq!(
            receipt.evidence_owed, 1,
            "and the receipt says what it cost"
        );
    }

    #[test]
    fn a_running_gateway_is_not_erased() {
        let lived_in = LivedIn::for_a_day();
        let running = (lived_in.store(), lived_in.series());
        let refused = lived_in.open().err().expect("both stores are locked");
        assert!(
            refused.to_string().contains("stop the gateway"),
            "{refused:#}"
        );
        drop(running);
        assert!(!lived_in.store().contents().unwrap().is_empty());
    }

    #[test]
    fn a_gateway_without_a_store_is_not_erased_while_it_runs() {
        let lived_in = LivedIn::for_a_day();
        let running = installation::lock(&lived_in.config).unwrap();
        let refused = Household::open(&lived_in.config, &Settings::default()).err();
        assert!(refused.is_some_and(|e| e.to_string().contains("stop the gateway")));
        drop(running);
    }

    #[cfg(unix)]
    #[test]
    fn what_lies_beside_a_linked_configuration_is_found() {
        let lived_in = LivedIn::for_a_day();
        let link = lived_in.directory.join("link.toml");
        std::os::unix::fs::symlink(&lived_in.config, &link).unwrap();
        let box_ = Household::open(&link, &lived_in.settings).unwrap();
        assert_eq!(box_.contents().unwrap().files.len(), 3);
    }

    #[test]
    fn a_box_that_kept_nothing_has_nothing_to_erase() {
        let lived_in = LivedIn::for_a_day();
        let config = lived_in.directory.join("never.toml");
        std::fs::write(&config, "").unwrap();
        let settings = Settings {
            store_path: Some(lived_in.directory.join("never.redb")),
            ..Settings::default()
        };
        let receipt = Household::open(&config, &settings)
            .unwrap()
            .erase(false, NOW)
            .unwrap();
        assert!(receipt.records.is_empty() && receipt.series.is_empty());
        assert!(!lived_in.directory.join("never.redb").exists());
    }
}
