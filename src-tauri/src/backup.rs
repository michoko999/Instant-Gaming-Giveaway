//! Sauvegardes des données (réglages, concours, historique, comptes).
//!
//! Au premier lancement d'une nouvelle version, avant que les données soient lues (et
//! éventuellement converties), une copie des fichiers est rangée dans `backups/`. Une autre est
//! faite chaque semaine. On peut les restaurer depuis les Paramètres, et un fichier abîmé est
//! repris tout seul de la plus récente (voir `store.rs`). Les profils de navigation (connexions) et les photos ne
//! sont pas copiés : ils ne changent pas d'une version à l'autre et peuvent être volumineux.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

/// Fichiers de données sauvegardés.
pub const FILES: [&str; 5] = [
    "settings.json",
    "giveaways.json",
    "history.json",
    "meta.json",
    "accounts.json",
];
const DIR: &str = "backups";
const INFO: &str = "backup.json";
/// Nombre de sauvegardes gardées (les plus anciennes sont supprimées). Celles de la semaine sont
/// comptées à part : elles ne chassent pas celles faites avant une nouvelle version.
pub const KEEP: usize = 5;
pub const KEEP_WEEKLY: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// Premier lancement d'une nouvelle version.
    Update,
    /// Juste avant de restaurer une autre sauvegarde.
    Restore,
    /// Copie de la semaine.
    Weekly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    /// Nom du dossier de la sauvegarde.
    #[serde(default)]
    pub id: String,
    pub created_at: DateTime<Utc>,
    /// Version qui utilisait ces données (inconnue avant la 2.2.0).
    pub from_version: Option<String>,
    /// Version lancée au moment de la sauvegarde.
    pub to_version: String,
    pub reason: Reason,
}

/// Version qui a écrit les données en dernier (`appVersion` de `meta.json`), si elles existent.
/// `Some(None)` : des données existent mais leur version est inconnue (ancienne version, ou
/// `meta.json` absent ou illisible).
fn stored_version(data: &Path) -> Option<Option<String>> {
    if !FILES.iter().any(|name| data.join(name).is_file()) {
        return None;
    }
    let value: serde_json::Value = fs::read(data.join("meta.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    Some(
        value
            .get("appVersion")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    )
}

/// À appeler au démarrage, avant de lire les données : sauvegarde si la version a changé.
pub fn before_upgrade(data: &Path, current: &str) -> Option<BackupInfo> {
    let previous = stored_version(data)?;
    if previous.as_deref() == Some(current) || already_saved(data) {
        return None;
    }
    create(data, previous, current, Reason::Update, Utc::now()).ok()
}

/// À appeler au démarrage, quand toutes les données ont été lues sans problème : sauvegarde si la
/// plus récente a plus d'une semaine.
pub fn weekly(data: &Path, current: &str, now: DateTime<Utc>) -> Option<BackupInfo> {
    // Rien à garder tant qu'aucun concours n'est suivi (première ouverture).
    if !data.join("giveaways.json").is_file() {
        return None;
    }
    // Une date dans le futur (horloge déréglée) ne doit pas bloquer les sauvegardes.
    let recent = |b: &BackupInfo| b.created_at <= now && now - b.created_at < TimeDelta::days(7);
    if list(data).iter().any(recent) || already_saved(data) {
        return None;
    }
    let version = stored_version(data).flatten();
    create(data, version, current, Reason::Weekly, now).ok()
}

/// Contenu d'un fichier dans chaque sauvegarde qui l'a, de la plus récente à la plus ancienne.
pub fn copies<'a>(data: &'a Path, name: &'a str) -> impl Iterator<Item = Vec<u8>> + 'a {
    list(data)
        .into_iter()
        .filter_map(move |b| fs::read(data.join(DIR).join(b.id).join(name)).ok())
}

/// Les données sont identiques à une sauvegarde existante (par exemple juste après une
/// restauration) : inutile d'en refaire une copie.
fn already_saved(data: &Path) -> bool {
    let current: Vec<Option<Vec<u8>>> = FILES.iter().map(|n| fs::read(data.join(n)).ok()).collect();
    list(data).into_iter().any(|backup| {
        let dir = data.join(DIR).join(backup.id);
        FILES
            .iter()
            .zip(&current)
            .all(|(name, mine)| fs::read(dir.join(name)).ok() == *mine)
    })
}

/// Copie les fichiers de données dans un nouveau dossier de `backups/`.
pub fn create(
    data: &Path,
    from_version: Option<String>,
    current: &str,
    reason: Reason,
    now: DateTime<Utc>,
) -> io::Result<BackupInfo> {
    let info = copy_to_backup(data, from_version, current, reason, now)?;
    prune(data, None);
    Ok(info)
}

/// Fait la copie, sans supprimer les anciennes sauvegardes.
fn copy_to_backup(
    data: &Path,
    from_version: Option<String>,
    current: &str,
    reason: Reason,
    now: DateTime<Utc>,
) -> io::Result<BackupInfo> {
    let root = data.join(DIR);
    let stamp = now.with_timezone(&Local).format("%Y-%m-%d_%H-%M-%S");
    let mut id = format!("{stamp}_v{current}");
    let mut n = 2;
    while root.join(&id).exists() {
        id = format!("{stamp}_v{current}-{n}");
        n += 1;
    }
    let dir = root.join(&id);
    let info = BackupInfo {
        id,
        created_at: now,
        from_version,
        to_version: current.to_string(),
        reason,
    };
    let copied = fs::create_dir_all(&dir).and_then(|()| {
        for name in FILES {
            let source = data.join(name);
            if source.is_file() {
                fs::copy(&source, dir.join(name))?;
            }
        }
        fs::write(
            dir.join(INFO),
            serde_json::to_vec_pretty(&info).unwrap_or_default(),
        )
    });
    if let Err(error) = copied {
        // Une copie incomplète (disque plein…) ne doit pas rester sur le disque.
        let _ = fs::remove_dir_all(&dir);
        return Err(error);
    }
    Ok(info)
}

/// Sauvegardes existantes, la plus récente d'abord.
pub fn list(data: &Path) -> Vec<BackupInfo> {
    let Ok(entries) = fs::read_dir(data.join(DIR)) else {
        return Vec::new();
    };
    let mut list: Vec<BackupInfo> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            let text = fs::read_to_string(e.path().join(INFO)).ok()?;
            let mut info: BackupInfo = serde_json::from_str(&text).ok()?;
            info.id = id;
            Some(info)
        })
        .collect();
    list.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
    list
}

/// Ne garde que les sauvegardes les plus récentes, et `protected` dans tous les cas.
fn prune(data: &Path, protected: Option<&str>) {
    let (weekly, others): (Vec<_>, Vec<_>) = list(data)
        .into_iter()
        .partition(|b| b.reason == Reason::Weekly);
    let old = weekly
        .into_iter()
        .skip(KEEP_WEEKLY)
        .chain(others.into_iter().skip(KEEP));
    for backup in old.filter(|b| Some(b.id.as_str()) != protected) {
        let _ = fs::remove_dir_all(data.join(DIR).join(backup.id));
    }
}

/// Dossier d'une sauvegarde existante (refuse tout nom qui sortirait de `backups/`).
fn backup_dir(data: &Path, id: &str) -> Option<PathBuf> {
    let safe = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.contains("..");
    let dir = data.join(DIR).join(id);
    (safe && dir.join(INFO).is_file()).then_some(dir)
}

/// Remet les fichiers d'une sauvegarde à la place des données actuelles (sauvegardées avant).
/// Un fichier absent de la sauvegarde (créé par une version plus récente) est retiré, pour
/// retrouver exactement l'état de l'époque. Il faut redémarrer l'application juste après.
///
/// Tout ou rien : les fichiers sont d'abord copiés à côté, puis échangés d'un coup ; si un
/// échange échoue, les données d'avant sont remises en place.
pub fn restore(data: &Path, id: &str, current: &str) -> Result<(), String> {
    let dir = backup_dir(data, id).ok_or("backup-not-found")?;
    if !FILES.iter().any(|name| dir.join(name).is_file()) {
        // Sauvegarde vide : la restaurer reviendrait à tout effacer.
        return Err("backup-not-found".into());
    }
    let staged = |name: &str| data.join(format!("{name}.restore"));
    let failed = |_: io::Error| {
        for name in FILES {
            let _ = fs::remove_file(staged(name));
        }
        "backup-failed".to_string()
    };
    for name in FILES {
        if dir.join(name).is_file() {
            fs::copy(dir.join(name), staged(name)).map_err(failed)?;
        }
    }
    let version = stored_version(data).flatten();
    let before =
        copy_to_backup(data, version, current, Reason::Restore, Utc::now()).map_err(failed)?;
    // La sauvegarde restaurée peut être la plus ancienne : elle ne doit pas être supprimée.
    prune(data, Some(id));

    let swapped = FILES.iter().try_for_each(|name| {
        if staged(name).is_file() {
            fs::rename(staged(name), data.join(name))
        } else if data.join(name).is_file() {
            fs::remove_file(data.join(name))
        } else {
            Ok(())
        }
    });
    swapped.map_err(|error| {
        let previous = data.join(DIR).join(&before.id);
        for name in FILES {
            if previous.join(name).is_file() {
                let _ = fs::copy(previous.join(name), data.join(name));
            } else {
                let _ = fs::remove_file(data.join(name));
            }
        }
        failed(error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("giveaway-ig-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn backs_up_once_per_new_version() {
        let data = temp("upgrade");
        // Première installation : rien à sauvegarder.
        assert!(before_upgrade(&data, "2.1.0").is_none());
        // Données d'une version qui ne notait pas son numéro.
        fs::write(data.join("meta.json"), br#"{"lastSync":null}"#).unwrap();
        fs::write(data.join("history.json"), b"[1]").unwrap();
        let first = before_upgrade(&data, "2.1.0").unwrap();
        assert_eq!(first.from_version, None);
        assert_eq!(first.reason, Reason::Update);
        let saved = data.join(DIR).join(&first.id);
        assert_eq!(fs::read(saved.join("history.json")).unwrap(), b"[1]");
        assert!(!saved.join("accounts.json").exists());
        // Même version : pas de nouvelle copie.
        fs::write(data.join("meta.json"), br#"{"appVersion":"2.1.0"}"#).unwrap();
        assert!(before_upgrade(&data, "2.1.0").is_none());
        let next = before_upgrade(&data, "2.2.0").unwrap();
        assert_eq!(next.from_version.as_deref(), Some("2.1.0"));
        assert_eq!(list(&data).len(), 2);
        let _ = fs::remove_dir_all(&data);
    }

    #[test]
    fn keeps_the_latest_backups_only() {
        let data = temp("prune");
        fs::write(data.join("meta.json"), b"{}").unwrap();
        let start = Utc::now() - chrono::Duration::days(30);
        for day in 0..(KEEP as i64 + 3) {
            create(
                &data,
                None,
                "2.1.0",
                Reason::Update,
                start + chrono::Duration::days(day),
            )
            .unwrap();
        }
        let kept = list(&data);
        assert_eq!(kept.len(), KEEP);
        assert!(kept[0].created_at > kept[KEEP - 1].created_at);
        let _ = fs::remove_dir_all(&data);
    }

    #[test]
    fn restores_a_backup_and_keeps_the_current_state() {
        let data = temp("restore");
        fs::write(data.join("meta.json"), br#"{"appVersion":"2.0.1"}"#).unwrap();
        fs::write(data.join("history.json"), b"old").unwrap();
        let old = create(
            &data,
            Some("2.0.1".into()),
            "2.0.1",
            Reason::Update,
            Utc::now(),
        )
        .unwrap();
        fs::write(data.join("meta.json"), br#"{"appVersion":"2.1.0"}"#).unwrap();
        fs::write(data.join("history.json"), b"new").unwrap();
        fs::write(data.join("accounts.json"), b"{}").unwrap();

        assert!(restore(&data, "../outside", "2.1.0").is_err());
        assert!(restore(&data, "missing", "2.1.0").is_err());
        restore(&data, &old.id, "2.1.0").unwrap();
        assert_eq!(fs::read(data.join("history.json")).unwrap(), b"old");
        assert!(!data.join("accounts.json").exists());
        // Au redémarrage, ces données sont déjà sauvegardées : pas de copie en double.
        assert!(before_upgrade(&data, "2.1.0").is_none());
        // L'état d'avant la restauration a été mis de côté.
        let before = list(&data)
            .into_iter()
            .find(|b| b.reason == Reason::Restore)
            .unwrap();
        let dir = data.join(DIR).join(before.id);
        assert_eq!(fs::read(dir.join("history.json")).unwrap(), b"new");
        assert_eq!(before.from_version.as_deref(), Some("2.1.0"));
        let _ = fs::remove_dir_all(&data);
    }

    #[test]
    fn restoring_the_oldest_backup_keeps_it_and_the_data() {
        let data = temp("oldest");
        let start = Utc::now() - chrono::Duration::days(30);
        for day in 0..KEEP {
            fs::write(data.join("history.json"), format!("day {day}")).unwrap();
            create(
                &data,
                None,
                "2.1.0",
                Reason::Update,
                start + chrono::Duration::days(day as i64),
            )
            .unwrap();
        }
        fs::write(data.join("history.json"), b"now").unwrap();
        let oldest = list(&data).pop().unwrap();
        restore(&data, &oldest.id, "2.2.0").unwrap();
        assert_eq!(fs::read(data.join("history.json")).unwrap(), b"day 0");
        // La sauvegarde choisie existe toujours, et l'état d'avant a été mis de côté.
        assert!(list(&data).iter().any(|b| b.id == oldest.id));
        assert!(list(&data).iter().any(|b| b.reason == Reason::Restore));
        let _ = fs::remove_dir_all(&data);
    }

    #[test]
    fn a_failed_restore_changes_nothing() {
        // Échec pendant la préparation, puis pendant l'échange des fichiers.
        for blocked in ["history.json.restore", "history.json"] {
            let data = temp("failed");
            for name in FILES {
                fs::write(data.join(name), b"old").unwrap();
            }
            let old = create(&data, None, "2.1.0", Reason::Update, Utc::now()).unwrap();
            for name in FILES {
                fs::write(data.join(name), b"new").unwrap();
            }
            // Un dossier à la place du fichier : impossible de l'écrire ou de le remplacer.
            let _ = fs::remove_file(data.join(blocked));
            fs::create_dir(data.join(blocked)).unwrap();
            fs::write(data.join(blocked).join("x"), b"").unwrap();
            assert_eq!(
                restore(&data, &old.id, "2.2.0"),
                Err("backup-failed".to_string())
            );
            for name in FILES.iter().filter(|n| **n != blocked) {
                assert_eq!(
                    fs::read(data.join(name)).unwrap(),
                    b"new",
                    "{blocked} : {name}"
                );
            }
            let _ = fs::remove_dir_all(&data);
        }
    }

    #[test]
    fn an_empty_backup_is_never_restored() {
        let data = temp("empty");
        let empty = create(&data, None, "2.1.0", Reason::Restore, Utc::now()).unwrap();
        fs::write(data.join("history.json"), b"now").unwrap();
        assert!(restore(&data, &empty.id, "2.2.0").is_err());
        assert_eq!(fs::read(data.join("history.json")).unwrap(), b"now");
        let _ = fs::remove_dir_all(&data);
    }

    #[test]
    fn backs_up_even_when_meta_is_missing_or_damaged() {
        let data = temp("no-meta");
        fs::write(data.join("history.json"), b"[1]").unwrap();
        assert!(before_upgrade(&data, "2.2.0").is_some());
        fs::write(data.join("history.json"), b"[2]").unwrap();
        fs::write(data.join("meta.json"), [0xff, 0xfe]).unwrap();
        assert!(before_upgrade(&data, "2.2.0").is_some());
        let _ = fs::remove_dir_all(&data);
    }

    #[test]
    fn makes_one_copy_a_week_without_pushing_out_the_others() {
        let data = temp("weekly");
        let start = Utc::now() - TimeDelta::days(100);
        // Première ouverture : rien à garder.
        fs::write(data.join("meta.json"), b"{}").unwrap();
        assert!(weekly(&data, "2.4.0", start).is_none());
        for version in 0..KEEP {
            fs::write(data.join("history.json"), format!("[{version}]")).unwrap();
            create(&data, None, "2.4.0", Reason::Update, start).unwrap();
        }
        let mut made = 0;
        for day in 0..60 {
            fs::write(data.join("giveaways.json"), format!("[{day}]")).unwrap();
            let saved = weekly(&data, "2.4.0", start + TimeDelta::days(day));
            made += usize::from(saved.is_some());
        }
        assert_eq!(made, 8);
        let kept = list(&data);
        let of = |reason| kept.iter().filter(|b| b.reason == reason).count();
        assert_eq!(
            (of(Reason::Update), of(Reason::Weekly)),
            (KEEP, KEEP_WEEKLY)
        );
        // Rien de changé depuis la dernière copie : pas de doublon.
        let last = fs::read(data.join(DIR).join(&kept[0].id).join("giveaways.json")).unwrap();
        fs::write(data.join("giveaways.json"), last).unwrap();
        assert!(weekly(&data, "2.4.0", Utc::now()).is_none());
        // Sauvegarde datée du futur (horloge déréglée) : on continue à en faire.
        fs::write(data.join("giveaways.json"), b"[99]").unwrap();
        assert!(weekly(&data, "2.4.0", start - TimeDelta::days(30)).is_some());
        let _ = fs::remove_dir_all(&data);
    }
}
