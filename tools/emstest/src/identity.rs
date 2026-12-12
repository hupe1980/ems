//! The box's certificate and key, kept so its SKI survives a run.
//!
//! A HEMS is configured once to trust a box's SKI; a box that made itself a
//! new identity every run would need that done again each time. The key is the
//! box's credential, so the file is created owner-only and atomically, refused
//! when anyone else may read it, and never printed.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::path::Path;

use eebus::cert::{self, CertParams, Identity};

/// Why an identity is not available.
#[derive(Debug)]
pub enum IdentityError {
    /// The file exists and is unfit: the test should change, not the HEMS.
    Unfit(String),
    /// The file system failed.
    Io(io::Error),
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unfit(why) => f.write_str(why),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// A fresh identity under `ship_id`.
///
/// # Errors
/// Certificate generation failed, which only a broken crypto provider does.
pub fn fresh(ship_id: &str) -> Result<Identity, IdentityError> {
    cert::self_signed(CertParams::new(ship_id))
        .map_err(|e| IdentityError::Unfit(format!("cannot make a certificate: {e}")))
}

/// The identity kept at `path`, made and stored there first if absent.
///
/// # Errors
/// [`IdentityError::Unfit`] for a file readable by group or others, or one
/// that holds no certificate and key; [`IdentityError::Io`] otherwise.
pub fn kept(path: &Path, ship_id: &str) -> Result<Identity, IdentityError> {
    if let Some(identity) = load(path)? {
        return Ok(identity);
    }
    let identity = fresh(ship_id)?;
    store(path, &identity)?;
    // Another process may have stored its own between our check and our
    // write; the file is the truth either way.
    load(path)?.ok_or_else(|| IdentityError::Unfit(format!("{} vanished", path.display())))
}

fn load(path: &Path) -> Result<Option<Identity>, IdentityError> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(IdentityError::Io(e)),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = file
            .metadata()
            .map_err(IdentityError::Io)?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(IdentityError::Unfit(format!(
                "{} holds the box's private key and is readable by others (mode {:o}); \
                 run `chmod 600 {}` or delete it to make a new one",
                path.display(),
                mode & 0o777,
                path.display()
            )));
        }
    }
    let mut pem = String::new();
    file.read_to_string(&mut pem).map_err(IdentityError::Io)?;
    let Some(split) = pem.find("-----BEGIN PRIVATE KEY-----") else {
        return Err(IdentityError::Unfit(format!(
            "{} holds no private key; delete it to make a new identity",
            path.display()
        )));
    };
    let (certificate, key) = pem.split_at(split);
    Identity::from_pem(certificate, key).map(Some).map_err(|e| {
        IdentityError::Unfit(format!(
            "{} is not a box identity ({e}); delete it to make a new one",
            path.display()
        ))
    })
}

/// Write to a fresh owner-only file beside `path`, then link it into place,
/// which fails rather than overwrites when `path` appeared meanwhile.
fn store(path: &Path, identity: &Identity) -> Result<(), IdentityError> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(IdentityError::Io)?;
    let pending = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map_or("steuerbox.pem".into(), |n| n.to_string_lossy()),
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&pending)?;
        write!(file, "{}{}", identity.certificate_pem(), identity.key_pem())?;
        file.sync_all()?;
        match fs::hard_link(&pending, path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
            // Some file systems have no hard links; a rename then still
            // never leaves a half-written file at `path`.
            Err(_) => fs::rename(&pending, path),
        }
    })();
    let _ = fs::remove_file(&pending);
    result.map_err(IdentityError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("emstest-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("steuerbox.pem")
    }

    #[test]
    fn a_kept_identity_keeps_its_ski() {
        let path = scratch("kept");
        let first = kept(&path, "n:test_Steuerbox-1").unwrap();
        let second = kept(&path, "n:test_Steuerbox-1").unwrap();
        assert_eq!(first.ski, second.ski);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(!format!("{first:?}").contains("PRIVATE"));
    }

    #[cfg(unix)]
    #[test]
    fn a_shared_identity_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let path = scratch("shared");
        kept(&path, "n:test_Steuerbox-1").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let Err(IdentityError::Unfit(why)) = kept(&path, "n:test_Steuerbox-1") else {
            panic!("a world-readable key has to be refused");
        };
        assert!(why.contains("chmod 600"), "{why}");
    }
}
