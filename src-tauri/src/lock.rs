//! Une seule application ouverte par dossier de données.
//!
//! Deux applications ouvertes sur le même dossier écraseraient chacune l'historique de l'autre.
//! Un fichier témoin est verrouillé tant que l'application tourne ; le système libère le verrou
//! tout seul à la fermeture, même après un plantage.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

const LOCK_FILE: &str = "app.lock";
/// Après une mise à jour ou une restauration, l'ancienne application peut mettre un instant à
/// se fermer.
const WAIT: Duration = Duration::from_secs(4);

pub enum DataLock {
    /// Verrou obtenu : le garder jusqu'à la fermeture. `None` si le dossier ne permet pas de
    /// verrouiller un fichier (certains partages réseau) : on ouvre quand même.
    Free(Option<File>),
    /// Une autre application est ouverte sur ce dossier.
    Taken,
}

pub fn acquire(data: &Path) -> DataLock {
    acquire_within(data, WAIT)
}

fn acquire_within(data: &Path, wait: Duration) -> DataLock {
    let Ok(file) = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join(LOCK_FILE))
    else {
        return DataLock::Free(None);
    };
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return DataLock::Free(Some(file)),
            Err(TryLockError::Error(_)) => return DataLock::Free(None),
            Err(TryLockError::WouldBlock) if start.elapsed() >= wait => return DataLock::Taken,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Message affiché quand l'application est déjà ouverte.
pub fn already_open(language: &str) -> &'static str {
    match language {
        "fr" => "Giveaway IG est déjà ouvert.",
        "es" => "Giveaway IG ya está abierto.",
        "de" => "Giveaway IG ist bereits geöffnet.",
        "pt" => "O Giveaway IG já está aberto.",
        "it" => "Giveaway IG è già aperto.",
        "pl" => "Giveaway IG jest już otwarty.",
        _ => "Giveaway IG is already open.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_application_per_data_folder() {
        let dir = std::env::temp_dir().join(format!("giveaway-ig-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let short = Duration::from_millis(50);
        let first = acquire_within(&dir, short);
        assert!(matches!(first, DataLock::Free(Some(_))));
        assert!(matches!(acquire_within(&dir, short), DataLock::Taken));
        // La première se ferme pendant que la seconde attend (redémarrage).
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(first);
        });
        assert!(matches!(
            acquire_within(&dir, Duration::from_secs(5)),
            DataLock::Free(Some(_))
        ));
        closing.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
