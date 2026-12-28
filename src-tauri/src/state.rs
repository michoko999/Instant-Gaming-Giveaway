//! État partagé de l'application et emplacement des données.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc::UnboundedSender;

use crate::automation::Report;
use crate::session::{Control, Progress};
use crate::store::Store;

/// Nom du dossier créé à côté de l'exécutable en mode portable.
pub const PORTABLE_DIR: &str = "GiveawayIG-data";
/// Fichier témoin : le profil de navigation sera effacé au prochain démarrage (déconnexion).
const RESET_MARKER: &str = "reset-webview";
/// Dossiers à supprimer au prochain démarrage (profils de comptes retirés encore occupés).
const PENDING_DELETE: &str = "pending-delete.txt";
/// Fichier verrouillé tant que l'application utilise le dossier de données.
const LOCK_FILE: &str = "app.lock";
/// Profils de navigation des comptes ajoutés (le premier compte garde `webview`).
const PROFILES_DIR: &str = "profiles";

const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

/// Comment l'application a été installée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Setup {
    /// Fichier seul (exe ou AppImage) : données à côté, dans `GiveawayIG-data`.
    Portable,
    /// Installateur Windows : données dans le dossier de l'utilisateur (`%LOCALAPPDATA%`).
    Installed,
    /// Installée avec Scoop : données à côté de l'exe, conservées par Scoop entre versions.
    Scoop,
}

/// Type d'installation d'après l'emplacement de l'exécutable.
pub fn setup_of(exe: &Path) -> Setup {
    let lower = exe.to_string_lossy().replace('\\', "/").to_lowercase();
    let in_scoop_root = std::env::var_os("SCOOP")
        .map(|root| {
            let root = root.to_string_lossy().replace('\\', "/").to_lowercase();
            !root.is_empty() && lower.starts_with(&format!("{}/apps/", root.trim_end_matches('/')))
        })
        .unwrap_or(false);
    if in_scoop_root || lower.contains("/scoop/apps/") {
        return Setup::Scoop;
    }
    // L'installateur range `uninstall.exe` à côté du programme.
    if cfg!(windows)
        && exe
            .parent()
            .is_some_and(|dir| dir.join("uninstall.exe").is_file())
    {
        return Setup::Installed;
    }
    Setup::Portable
}

/// Type d'installation de l'application en cours.
pub fn current_setup() -> Setup {
    std::env::current_exe()
        .map(|exe| setup_of(&exe))
        .unwrap_or(Setup::Portable)
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data: PathBuf,
    pub webview: PathBuf,
    pub portable: bool,
    pub setup: Setup,
}

impl AppPaths {
    /// Dossier à côté de l'exécutable s'il est accessible en écriture (mode portable),
    /// sinon le dossier de données local de l'utilisateur (version installée, ou dossier
    /// de l'exécutable en lecture seule).
    pub fn resolve(app: &AppHandle) -> AppPaths {
        let setup = current_setup();
        let portable_dir = portable_base()
            .filter(|_| setup != Setup::Installed)
            .map(|dir| dir.join(PORTABLE_DIR))
            .filter(|dir| is_writable_dir(dir));
        let (data, portable) = match portable_dir {
            Some(dir) => (dir, true),
            None => {
                let fallback = app
                    .path()
                    .app_local_data_dir()
                    .unwrap_or_else(|_| std::env::temp_dir().join("GiveawayIG"));
                let _ = std::fs::create_dir_all(&fallback);
                (fallback, false)
            }
        };
        let webview = data.join("webview");
        AppPaths {
            data,
            webview,
            portable,
            setup,
        }
    }

    pub fn request_webview_reset(&self) {
        let _ = std::fs::write(self.data.join(RESET_MARKER), b"1");
    }

    /// Efface le profil de navigation si une déconnexion a été demandée, et les profils des
    /// comptes retirés qui n'avaient pas pu être supprimés.
    pub fn apply_pending_reset(&self) {
        let marker = self.data.join(RESET_MARKER);
        // Le marqueur n'est retiré qu'une fois le dossier vraiment supprimé : sinon la connexion
        // que l'utilisateur a demandé d'effacer resterait sur l'ordinateur sans qu'il le sache.
        if marker.exists() && remove_profile(&self.webview) {
            let _ = std::fs::remove_file(marker);
        }
        let list = self.data.join(PENDING_DELETE);
        if let Ok(text) = std::fs::read_to_string(&list) {
            let profiles = self.data.join(PROFILES_DIR);
            let left: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|l| crate::model::valid_account_id(l))
                .filter(|name| !remove_profile(&profiles.join(name)))
                .collect();
            if left.is_empty() {
                let _ = std::fs::remove_file(list);
            } else {
                let _ = std::fs::write(list, left.join("\n") + "\n");
            }
        }
    }

    /// Profil de navigation d'un compte (cookies de connexion Instant Gaming).
    pub fn profile_dir(&self, account: &str) -> PathBuf {
        if account == crate::model::MAIN_ACCOUNT {
            self.webview.clone()
        } else {
            self.data.join(PROFILES_DIR).join(account)
        }
    }

    /// Supprime le profil d'un compte ajouté ; s'il est encore utilisé, au prochain démarrage.
    pub fn delete_profile(&self, account: &str) {
        if account == crate::model::MAIN_ACCOUNT || !crate::model::valid_account_id(account) {
            return;
        }
        let dir = self.profile_dir(account);
        if dir.exists() && std::fs::remove_dir_all(&dir).is_err() {
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.data.join(PENDING_DELETE))
            {
                let _ = writeln!(file, "{account}");
            }
        }
    }
}

/// Supprime un profil de navigation. Le navigateur de la fermeture précédente peut encore le
/// tenir quelques instants (Windows) : on insiste un peu. `true` si le dossier n'existe plus.
fn remove_profile(dir: &Path) -> bool {
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => {}
        }
    }
    false
}

/// Dossier de l'application portable : celui de l'exécutable, ou sous Linux celui du fichier
/// `.AppImage` (l'AppImage s'exécute depuis un dossier temporaire en lecture seule et indique
/// son vrai emplacement dans la variable `APPIMAGE`).
fn portable_base() -> Option<PathBuf> {
    portable_base_from(
        std::env::var_os("APPIMAGE").map(PathBuf::from),
        std::env::current_exe().ok(),
    )
}

fn portable_base_from(appimage: Option<PathBuf>, exe: Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        if let Some(dir) = appimage
            .filter(|p| p.is_absolute())
            .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            return Some(dir);
        }
    }
    exe.and_then(|exe| exe.parent().map(Path::to_path_buf))
}

fn is_writable_dir(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

/// Verrou du dossier de données.
#[derive(Debug)]
pub enum DataLock {
    /// À nous tant que le fichier reste ouvert (le système le libère même après un plantage).
    Held(File),
    /// Une autre fenêtre de l'application utilise déjà ce dossier.
    Busy,
    /// Verrou impossible ici (certains disques réseau) : on continue sans.
    Unavailable,
}

/// Réserve le dossier de données. Chaque instance garde tout en mémoire et réécrit les fichiers
/// en entier : deux instances sur le même dossier effaceraient mutuellement leur suivi.
/// `wait` laisse à l'ancienne instance le temps de se fermer (mise à jour, restauration).
pub fn lock_data(data: &Path, wait: Duration) -> DataLock {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join(LOCK_FILE));
    let Ok(file) = file else {
        return DataLock::Unavailable;
    };
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return DataLock::Held(file),
            Err(TryLockError::Error(_)) => return DataLock::Unavailable,
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return DataLock::Busy,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

pub fn http_client() -> Client {
    Client::builder()
        .user_agent(USER_AGENT)
        // Aussi pour les redirections : une liste en https ne peut pas renvoyer vers du http.
        .https_only(true)
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| Client::new())
}

pub struct AppState {
    pub paths: AppPaths,
    pub store: Mutex<Store>,
    pub client: Client,
    /// Synchronisation ou vérification en cours.
    pub busy: AtomicBool,
    pub session: Mutex<Option<UnboundedSender<Control>>>,
    /// Dernière progression envoyée à l'interface pendant la session en cours.
    pub progress: Mutex<Option<Progress>>,
    pub reports: Mutex<Option<UnboundedSender<Report>>>,
    /// Script injecté à chaque page chargée dans la fenêtre Instant Gaming.
    pub ig_script: Mutex<Option<String>>,
    /// Fermer la fenêtre Instant Gaming la cache au lieu de la fermer (session automatique en cours).
    pub ig_hide_on_close: AtomicBool,
    /// Compte dont le profil est chargé dans la fenêtre Instant Gaming ouverte.
    pub ig_account: Mutex<Option<String>>,
    /// Vérification de connexion en cours (fenêtre Instant Gaming occupée).
    pub probing: AtomicBool,
    /// Verrou du dossier de données, gardé pendant toute la vie de l'application.
    data_lock: Mutex<Option<File>>,
}

impl AppState {
    pub fn new(paths: AppPaths, store: Store, data_lock: Option<File>) -> AppState {
        AppState {
            paths,
            store: Mutex::new(store),
            client: http_client(),
            busy: AtomicBool::new(false),
            session: Mutex::new(None),
            progress: Mutex::new(None),
            reports: Mutex::new(None),
            ig_script: Mutex::new(None),
            ig_hide_on_close: AtomicBool::new(false),
            ig_account: Mutex::new(None),
            probing: AtomicBool::new(false),
            data_lock: Mutex::new(data_lock),
        }
    }

    /// Libère le dossier de données juste avant de lancer l'instance qui prend la suite.
    pub fn release_data(&self) {
        if let Ok(mut lock) = self.data_lock.lock() {
            *lock = None;
        }
    }

    /// Reprend le dossier de données si l'autre instance n'a pas pu être lancée.
    pub fn retake_data(&self) {
        if let (Ok(mut lock), DataLock::Held(file)) = (
            self.data_lock.lock(),
            lock_data(&self.paths.data, Duration::ZERO),
        ) {
            *lock = Some(file);
        }
    }

    pub fn send_report(&self, report: Report) {
        if let Ok(guard) = self.reports.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(report);
            }
        }
    }

    pub fn send_control(&self, control: Control) -> bool {
        match self.session.lock() {
            Ok(guard) => guard
                .as_ref()
                .map(|tx| tx.send(control).is_ok())
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    pub fn session_running(&self) -> bool {
        self.session.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn set_script(&self, script: Option<String>) {
        if let Ok(mut guard) = self.ig_script.lock() {
            *guard = script;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_scoop_installs() {
        assert_eq!(
            setup_of(Path::new(
                r"C:\Users\me\scoop\apps\giveaway-ig\current\GiveawayIG.exe"
            )),
            Setup::Scoop
        );
        assert_eq!(
            setup_of(Path::new("/home/me/Apps/GiveawayIG-x86_64.AppImage")),
            Setup::Portable
        );
    }

    #[test]
    fn portable_folder_sits_next_to_the_app_file() {
        let exe = Some(PathBuf::from("/tmp/.mount_GiveawXYZ/usr/bin/giveaway-ig"));
        let appimage = Some(PathBuf::from("/home/me/Apps/GiveawayIG-x86_64.AppImage"));
        let expected = if cfg!(target_os = "linux") {
            PathBuf::from("/home/me/Apps")
        } else {
            PathBuf::from("/tmp/.mount_GiveawXYZ/usr/bin")
        };
        assert_eq!(portable_base_from(appimage, exe.clone()), Some(expected));
        // Sans AppImage (exe Windows, binaire Linux) : à côté de l'exécutable.
        assert_eq!(
            portable_base_from(None, exe),
            Some(PathBuf::from("/tmp/.mount_GiveawXYZ/usr/bin"))
        );
        // Chemin relatif ignoré.
        assert_eq!(
            portable_base_from(
                Some(PathBuf::from("rel.AppImage")),
                Some(PathBuf::from("/opt/app/bin"))
            ),
            Some(PathBuf::from("/opt/app"))
        );
    }

    #[test]
    fn a_data_folder_belongs_to_one_instance() {
        let dir = std::env::temp_dir().join(format!("giveaway-ig-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = lock_data(&dir, Duration::ZERO);
        assert!(matches!(first, DataLock::Held(_)));
        assert!(matches!(lock_data(&dir, Duration::ZERO), DataLock::Busy));
        // L'ancienne instance se ferme pendant que la nouvelle attend.
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            drop(first);
        });
        assert!(matches!(
            lock_data(&dir, Duration::from_secs(5)),
            DataLock::Held(_)
        ));
        closing.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(matches!(
            lock_data(&dir, Duration::ZERO),
            DataLock::Unavailable
        ));
    }

    #[test]
    fn a_profile_that_cannot_be_deleted_is_tried_again_next_time() {
        let data = std::env::temp_dir().join(format!("giveaway-ig-reset-{}", std::process::id()));
        let paths = AppPaths {
            webview: data.join("webview"),
            data: data.clone(),
            portable: true,
            setup: Setup::Portable,
        };
        let (locked, free) = ("a1b2c3", "d4e5f6");
        std::fs::create_dir_all(paths.profile_dir(free)).unwrap();
        // Un fichier à la place du dossier : la suppression échoue, comme avec un dossier occupé.
        std::fs::write(paths.profile_dir(locked), b"x").unwrap();
        std::fs::write(&paths.webview, b"x").unwrap();
        std::fs::write(data.join(PENDING_DELETE), format!("{locked}\n{free}\n")).unwrap();
        paths.request_webview_reset();

        paths.apply_pending_reset();
        assert!(!paths.profile_dir(free).exists());
        assert!(data.join(RESET_MARKER).exists());
        let left = std::fs::read_to_string(data.join(PENDING_DELETE)).unwrap();
        assert_eq!(left.trim(), locked);

        // Le dossier est libéré : tout est effacé, plus rien n'est en attente.
        std::fs::remove_file(paths.profile_dir(locked)).unwrap();
        std::fs::remove_file(&paths.webview).unwrap();
        std::fs::create_dir_all(&paths.webview).unwrap();
        paths.apply_pending_reset();
        assert!(!paths.webview.exists());
        assert!(!data.join(RESET_MARKER).exists() && !data.join(PENDING_DELETE).exists());
        std::fs::remove_dir_all(&data).unwrap();
    }
}
