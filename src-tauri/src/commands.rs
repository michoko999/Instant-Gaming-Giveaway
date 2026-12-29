//! Commandes appelées par l'interface.

use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::{Local, Utc};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::mpsc::unbounded_channel;

use crate::automation::{self, ScriptMode, Visibility};
use crate::backup::{self, BackupInfo};
use crate::checker::{self, giveaway_url, CheckEnd};
use crate::model::*;
use crate::session::{self, Control, Progress};
use crate::sources::{self, SourceResult};
use crate::state::{AppState, Setup};
use crate::store::csv_field;
use crate::update::{self, UpdateInfo};

type CmdResult<T> = Result<T, String>;

const MAX_IMPORT_BYTES: u64 = 5 * 1024 * 1024;
const FALLBACK_GIVEAWAY: &str = "INSTANTGAMING";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    settings: Settings,
    accounts: Vec<AccountView>,
    counts: Counts,
    stats: Stats,
    meta: Meta,
    version: String,
    data_dir: String,
    portable: bool,
    setup: Setup,
    session_running: bool,
    /// Progression de la session en cours (interface rechargée pendant une session).
    session: Option<Progress>,
    busy: bool,
    /// Fichiers de données abîmés trouvés au démarrage (une copie a été gardée).
    damaged_files: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    added: usize,
    marked_ended: usize,
    total: usize,
    sources: Vec<SourceResult>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CheckProgress {
    done: usize,
    total: usize,
    active: usize,
    ended: usize,
    unknown: usize,
    code: String,
    status: Status,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckReport {
    total: usize,
    active: usize,
    ended: usize,
    unknown: usize,
    /// Le site a demandé de ralentir : la vérification s'est arrêtée avant la fin.
    blocked: bool,
    /// Le site ne répond plus : la vérification s'est arrêtée avant la fin.
    offline: bool,
    /// Arrêtée par l'utilisateur avant la fin.
    cancelled: bool,
    /// Le site répond, mais aucune page n'a pu être lue : sa présentation a sans doute changé.
    changed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    found: usize,
    added: usize,
}

/// Réserve l'indicateur « occupé » le temps d'une synchronisation ou d'une vérification.
struct BusyGuard<'a>(&'a AppState);

impl<'a> BusyGuard<'a> {
    fn acquire(state: &'a AppState) -> CmdResult<BusyGuard<'a>> {
        state
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| BusyGuard(state))
            .map_err(|_| "busy".to_string())
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

fn lock_err<T>(_: T) -> String {
    "internal-lock".into()
}

#[tauri::command]
pub fn get_overview(state: State<'_, AppState>) -> CmdResult<Overview> {
    let mut store = state.store.lock().map_err(lock_err)?;
    let now = Utc::now();
    Ok(Overview {
        accounts: store.account_views(now),
        settings: store.settings.clone(),
        counts: store.counts(now),
        stats: store.stats(now),
        meta: store.meta.clone(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: state.paths.data.display().to_string(),
        portable: state.paths.portable,
        setup: state.paths.setup,
        session_running: state.session_running(),
        session: state.progress.lock().map_err(lock_err)?.clone(),
        busy: state.busy.load(Ordering::SeqCst),
        damaged_files: store.damaged.clone(),
    })
}

#[tauri::command]
pub fn save_settings(state: State<'_, AppState>, settings: Settings) -> CmdResult<Settings> {
    let mut store = state.store.lock().map_err(lock_err)?;
    let mut next = settings;
    // Les sources se gèrent avec add_source / remove_source ; on ne garde ici que l'état activé.
    let previous = store.settings.sources.clone();
    next.sources = previous
        .into_iter()
        .map(|mut s| {
            if let Some(updated) = next.sources.iter().find(|n| n.id == s.id) {
                s.enabled = updated.enabled;
            }
            s
        })
        .collect();
    next.sanitize();
    store.settings = next;
    store.save_settings().map_err(|e| e.to_string())?;
    Ok(store.settings.clone())
}

#[tauri::command]
pub fn add_source(state: State<'_, AppState>, name: String, url: String) -> CmdResult<Settings> {
    let parsed = url::Url::parse(url.trim()).map_err(|_| "invalid-url".to_string())?;
    if parsed.scheme() != "https" {
        return Err("https-only".into());
    }
    let mut store = state.store.lock().map_err(lock_err)?;
    if store
        .settings
        .sources
        .iter()
        .any(|s| s.url == parsed.as_str())
    {
        return Err("duplicate-source".into());
    }
    let label = name.trim();
    store.settings.sources.push(Source {
        id: format!("custom-{}", automation::new_token()),
        name: if label.is_empty() {
            parsed.host_str().unwrap_or("source").to_string()
        } else {
            label.chars().take(60).collect()
        },
        url: parsed.to_string(),
        kind: sources::guess_kind(parsed.as_str()),
        enabled: true,
        builtin: false,
    });
    store.save_settings().map_err(|e| e.to_string())?;
    Ok(store.settings.clone())
}

#[tauri::command]
pub fn remove_source(state: State<'_, AppState>, id: String) -> CmdResult<Settings> {
    let mut store = state.store.lock().map_err(lock_err)?;
    store.settings.sources.retain(|s| s.builtin || s.id != id);
    store.save_settings().map_err(|e| e.to_string())?;
    Ok(store.settings.clone())
}

#[tauri::command]
pub async fn sync_lists(app: AppHandle) -> CmdResult<SyncReport> {
    let state = app.state::<AppState>();
    let _busy = BusyGuard::acquire(&state)?;
    let sources_list = state
        .store
        .lock()
        .map_err(lock_err)?
        .settings
        .sources
        .clone();
    let fetched = sources::fetch_all(&state.client, &sources_list).await;
    let mut store = state.store.lock().map_err(lock_err)?;
    let now = Utc::now();
    let added = store.merge_codes(&fetched.codes, now);
    let marked_ended = store.mark_ended(&fetched.dead, now);
    if fetched.results.iter().any(|r| r.ok) {
        store.meta.last_sync = Some(now);
    }
    store.save_giveaways().map_err(|e| e.to_string())?;
    store.save_meta().map_err(|e| e.to_string())?;
    Ok(SyncReport {
        added,
        marked_ended,
        total: store.giveaways.len(),
        sources: fetched.results,
    })
}

/// Un concours terminé est revérifié au plus tard après ce délai : s'il revient, on le reprend.
const RECHECK_ENDED_DAYS: i64 = 7;
/// Un concours ouvert vérifié depuis moins longtemps n'est pas redemandé au site
/// (une session repère de toute façon un concours qui vient de se terminer).
const RECHECK_ACTIVE_HOURS: i64 = 12;

/// Arrête la vérification de la liste en cours. Ce qui a déjà été lu est gardé.
#[tauri::command]
pub fn cancel_check(state: State<'_, AppState>) {
    // Sans effet si aucune vérification n'est en cours : la suivante n'est pas annulée.
    state.cancel_check.notify_waiters();
}

/// `scope` : "unknown" (jamais vérifiés), "full" (tous, terminés compris) ou "all"
/// (inconnus, ouverts pas vérifiés depuis 12 h, terminés pas revérifiés depuis une semaine).
#[tauri::command]
pub async fn check_giveaways(app: AppHandle, scope: String) -> CmdResult<CheckReport> {
    let state = app.state::<AppState>();
    let _busy = BusyGuard::acquire(&state)?;
    let stale_before = Utc::now() - chrono::Duration::days(RECHECK_ENDED_DAYS);
    let recent_after = Utc::now() - chrono::Duration::hours(RECHECK_ACTIVE_HOURS);
    let (lang, codes) = {
        let store = state.store.lock().map_err(lock_err)?;
        let codes: Vec<String> = store
            .giveaways
            .iter()
            .filter(|g| !g.ignored)
            .filter(|g| match scope.as_str() {
                "unknown" => g.status == Status::Unknown,
                "full" => true,
                _ => match g.status {
                    Status::Unknown => true,
                    Status::Active => g.checked_at.is_none_or(|at| at < recent_after),
                    Status::Ended => g.checked_at.is_none_or(|at| at < stale_before),
                },
            })
            .map(|g| g.code.clone())
            .collect();
        (store.settings.language.clone(), codes)
    };
    let total = codes.len();
    let mut progress = CheckProgress {
        done: 0,
        total,
        active: 0,
        ended: 0,
        unknown: 0,
        code: String::new(),
        status: Status::Unknown,
    };
    let mut new_wins: Vec<Win> = Vec::new();
    let mut answers = 0;
    let check = checker::check_all(&state.client, &lang, codes, |code, page| {
        let status = page.status;
        answers += usize::from(!page.unreachable);
        progress.done += 1;
        match status {
            Status::Active => progress.active += 1,
            Status::Ended => progress.ended += 1,
            Status::Unknown => progress.unknown += 1,
        }
        progress.code = code.to_string();
        progress.status = status;
        if let Ok(mut store) = state.store.lock() {
            // Une page injoignable (réseau, site lent) ne doit pas faire oublier un état déjà connu.
            let known = store
                .find_mut(code)
                .map(|g| g.status != Status::Unknown)
                .unwrap_or(false);
            if status != Status::Unknown || !known {
                store.set_status(code, status, Utc::now());
            }
            // Un de nos comptes parmi les derniers gagnants ?
            if !page.winners.is_empty() {
                new_wins.extend(store.record_wins(code, &page.winners, Utc::now()));
            }
        }
        let _ = app.emit("check-progress", progress.clone());
    });
    // Arrêtée par l'utilisateur : les pages en cours de lecture sont abandonnées.
    let end = tokio::select! {
        end = check => end,
        () = state.cancel_check.notified() => CheckEnd::Cancelled,
    };
    if !new_wins.is_empty() {
        let _ = app.emit("wins-found", &new_wins);
    }
    let mut store = state.store.lock().map_err(lock_err)?;
    // Vérifier seulement les nouveaux ne compte pas : sinon, en ouvrant l'application souvent,
    // les concours déjà connus ne seraient jamais revérifiés.
    // Une vérification arrêtée ne compte pas non plus : la prochaine reprendra le reste.
    if scope != "unknown" && !matches!(end, CheckEnd::Offline | CheckEnd::Cancelled) {
        store.meta.last_check = Some(Utc::now());
    }
    store.save_giveaways().map_err(|e| e.to_string())?;
    store.save_meta().map_err(|e| e.to_string())?;
    Ok(CheckReport {
        total,
        active: progress.active,
        ended: progress.ended,
        unknown: progress.unknown,
        blocked: end == CheckEnd::Blocked,
        offline: end == CheckEnd::Offline,
        cancelled: end == CheckEnd::Cancelled,
        // Les concours jamais vus peuvent tous être faux : on ne conclut que sur les autres.
        changed: scope != "unknown" && answers >= 5 && progress.active + progress.ended == 0,
    })
}

#[tauri::command]
pub fn list_giveaways(state: State<'_, AppState>) -> CmdResult<Vec<GiveawayView>> {
    Ok(state.store.lock().map_err(lock_err)?.giveaway_views())
}

#[tauri::command]
pub fn set_ignored(state: State<'_, AppState>, code: String, ignored: bool) -> CmdResult<()> {
    let mut store = state.store.lock().map_err(lock_err)?;
    if let Some(g) = store.find_mut(&code) {
        g.ignored = ignored;
    }
    store.save_giveaways().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn import_list(app: AppHandle) -> CmdResult<Option<ImportReport>> {
    let picker = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        picker
            .dialog()
            .file()
            .add_filter("CSV / TXT / JSON", &["csv", "txt", "json"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(file) = picked else { return Ok(None) };
    let path = file.into_path().map_err(|e| e.to_string())?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if size > MAX_IMPORT_BYTES {
        return Err("file-too-large".into());
    }
    let text = std::fs::read_to_string(&path).map_err(|_| "file-unreadable".to_string())?;
    let state = app.state::<AppState>();
    add_codes(&state, sources::parse_file(&text)).map(Some)
}

/// Ajoute des liens (ou des codes) collés dans l'application.
#[tauri::command]
pub fn add_links(state: State<'_, AppState>, text: String) -> CmdResult<ImportReport> {
    if text.len() as u64 > MAX_IMPORT_BYTES {
        return Err("file-too-large".into());
    }
    add_codes(&state, sources::parse_pasted(&text))
}

fn add_codes(state: &AppState, codes: Vec<String>) -> CmdResult<ImportReport> {
    let mut store = state.store.lock().map_err(lock_err)?;
    let pairs: Vec<(String, String)> = codes
        .iter()
        .map(|c| (c.clone(), "import".to_string()))
        .collect();
    let added = store.merge_codes(&pairs, Utc::now());
    store.save_giveaways().map_err(|e| e.to_string())?;
    Ok(ImportReport {
        found: codes.len(),
        added,
    })
}

#[tauri::command]
pub fn get_history(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> CmdResult<Vec<HistoryEntry>> {
    let store = state.store.lock().map_err(lock_err)?;
    Ok(store.active_history(limit.unwrap_or(500)))
}

#[tauri::command]
pub async fn export_history(app: AppHandle) -> CmdResult<Option<String>> {
    let picker = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        picker
            .dialog()
            .file()
            .add_filter("CSV", &["csv"])
            .set_file_name(format!(
                "giveaway-ig-historique-{}.csv",
                Local::now().format("%Y-%m-%d")
            ))
            .blocking_save_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(file) = picked else { return Ok(None) };
    let path = file.into_path().map_err(|e| e.to_string())?;
    let state = app.state::<AppState>();
    let csv = {
        let store = state.store.lock().map_err(lock_err)?;
        let mut out = String::from("date,code,outcome,mode,message\n");
        let active = store.active_account();
        for h in store.history.iter().filter(|h| h.account_id() == active) {
            let mode = match h.mode {
                SessionMode::Auto => "auto",
                SessionMode::Manual => "manual",
            };
            let outcome = serde_json::to_value(h.outcome)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            out.push_str(&format!(
                "{},{},{},{},{}\n",
                h.at.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S"),
                csv_field(&h.code),
                outcome,
                mode,
                csv_field(h.message.as_deref().unwrap_or(""))
            ));
        }
        out
    };
    std::fs::write(&path, csv).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

// Les commandes qui créent ou ferment des fenêtres sont `async` : sous Windows, une commande
// synchrone s'exécute sur le fil principal et bloque WebView2 (fenêtre blanche, application figée).
#[tauri::command]
pub async fn start_session(
    app: AppHandle,
    mode: Option<SessionMode>,
    codes: Option<Vec<String>>,
) -> CmdResult<usize> {
    let state = app.state::<AppState>();
    let (mode, queue, limited, account) = {
        let store = state.store.lock().map_err(lock_err)?;
        let mode = mode.unwrap_or(store.settings.mode);
        let mut queue: Vec<String> = match codes {
            Some(list) => list
                .into_iter()
                .filter_map(|c| sources::extract_code(&c))
                .collect(),
            None => store.session_queue(Utc::now()),
        };
        // Limite par session : uniquement en mode automatique.
        let limit = store.settings.session_limit as usize;
        let mut limited = 0;
        if mode == SessionMode::Auto && limit > 0 && queue.len() > limit {
            queue.truncate(limit);
            limited = limit;
        }
        (mode, queue, limited, store.active_account())
    };
    session::start(&app, mode, queue, limited, account)
}

#[tauri::command]
pub fn session_control(state: State<'_, AppState>, action: String) -> CmdResult<()> {
    let control = Control::parse(&action).ok_or_else(|| "unknown-action".to_string())?;
    if state.send_control(control) {
        Ok(())
    } else {
        Err("no-session".into())
    }
}

/// Ouvre la fenêtre Instant Gaming ; si elle était ouverte avec le profil d'un autre compte,
/// elle est refermée puis recréée.
async fn open_ig_for_active(app: &AppHandle, url: &str, visibility: Visibility) -> CmdResult<()> {
    match automation::open_ig(app, url, visibility) {
        Err(e) if e == "ig-closed" => {
            automation::close_ig_and_wait(app).await;
            automation::open_ig(app, url, visibility).map(|_| ())
        }
        other => other.map(|_| ()),
    }
}

/// La fenêtre Instant Gaming ne sert ni à une session ni à une vérification de connexion
/// (celle-ci la fermerait sous les yeux de l'utilisateur).
fn ensure_window_free(state: &AppState) -> CmdResult<()> {
    if state.session_running() {
        return Err("session-running".into());
    }
    if state.probing.load(Ordering::SeqCst) {
        return Err("probing".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn open_login(app: AppHandle) -> CmdResult<()> {
    let state = app.state::<AppState>();
    ensure_window_free(&state)?;
    let lang = state
        .store
        .lock()
        .map_err(lock_err)?
        .settings
        .language
        .clone();
    state.set_script(None);
    open_ig_for_active(
        &app,
        &format!("https://www.instant-gaming.com/{lang}/"),
        Visibility::Focus,
    )
    .await
}

/// Garde-fou : une seule vérification de connexion à la fois, jamais pendant une session.
struct ProbeGuard<'a>(&'a AppState);

impl<'a> ProbeGuard<'a> {
    fn acquire(state: &'a AppState) -> CmdResult<Self> {
        if state.probing.swap(true, Ordering::SeqCst) {
            return Err("probing".into());
        }
        // Le garde existe déjà : il libère l'indicateur si une session est en cours.
        let guard = ProbeGuard(state);
        if state.session_running() {
            return Err("session-running".into());
        }
        Ok(guard)
    }
}

impl Drop for ProbeGuard<'_> {
    fn drop(&mut self) {
        self.0.probing.store(false, Ordering::SeqCst);
    }
}

const MAX_AVATAR_BYTES: usize = 1024 * 1024;

/// Télécharge la photo de profil (CDN d'Instant Gaming uniquement, image de 1 Mo au plus).
async fn download_avatar(state: &AppState, url: &url::Url) -> Option<(Vec<u8>, &'static str)> {
    let response = state
        .client
        .get(url.as_str())
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    if !response
        .url()
        .host_str()
        .map(automation::avatar_host_allowed)
        .unwrap_or(false)
    {
        return None;
    }
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = match mime.split(';').next().unwrap_or("").trim() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => return None,
    };
    if response.content_length().unwrap_or(0) as usize > MAX_AVATAR_BYTES {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
        return None;
    }
    Some((bytes.to_vec(), ext))
}

/// Enregistre le pseudo et la photo lus sur le site pour un compte.
async fn save_identity(state: &AppState, account: &str, identity: automation::Identity) {
    let avatar = match &identity.avatar_url {
        Some(url) => download_avatar(state, url).await,
        None => None,
    };
    let avatars = state.paths.data.join(crate::store::AVATARS_DIR);
    let avatar_file = avatar.and_then(|(bytes, ext)| {
        let _ = std::fs::create_dir_all(&avatars);
        for old in ["jpg", "png", "webp", "gif"] {
            let _ = std::fs::remove_file(avatars.join(format!("{account}.{old}")));
        }
        let file = format!("{account}.{ext}");
        std::fs::write(avatars.join(&file), bytes)
            .ok()
            .map(|_| file)
    });
    let Ok(mut store) = state.store.lock() else {
        return;
    };
    if let Some(a) = store.accounts.get_mut(account) {
        a.connected = true;
        a.identity_at = Some(Utc::now());
        if identity.name.is_some() {
            a.name = identity.name;
        }
        if identity.profile.is_some() {
            a.profile = identity.profile;
        }
        if avatar_file.is_some() {
            a.avatar_file = avatar_file;
        }
    }
    store.forget_avatar(account);
    let _ = store.save_accounts();
    state.paths.keep_profile(account);
}

/// Vérifie si le compte actif est connecté et lit son pseudo et sa photo.
/// `silent` : fenêtre cachée, pour rafraîchir le pseudo et la photo sans déranger.
#[tauri::command]
pub async fn verify_login(app: AppHandle, silent: Option<bool>) -> CmdResult<bool> {
    let state = app.state::<AppState>();
    let _guard = ProbeGuard::acquire(&state)?;
    let silent = silent.unwrap_or(false);
    let (lang, code, account) = {
        let store = state.store.lock().map_err(lock_err)?;
        let code = store
            .giveaways
            .iter()
            .find(|g| g.status == Status::Active)
            .map(|g| g.code.clone())
            .unwrap_or_else(|| FALLBACK_GIVEAWAY.to_string());
        (
            store.settings.language.clone(),
            code,
            store.active_account(),
        )
    };
    let token = automation::new_token();
    let (tx, mut rx) = unbounded_channel();
    if let Ok(mut reports) = state.reports.lock() {
        *reports = Some(tx);
    }
    state.set_script(Some(automation::build_script(
        ScriptMode::Probe,
        &code,
        &token,
    )));
    let visibility = if silent && automation::ig_window(&app).is_none() {
        Visibility::Hidden
    } else {
        Visibility::Keep
    };
    let opened = open_ig_for_active(&app, &giveaway_url(&lang, &code), visibility).await;
    let result: CmdResult<Option<automation::Identity>> = match opened {
        Err(e) => Err(e),
        Ok(_) => {
            // Attend la réponse de la page, en abandonnant si l'utilisateur ferme la fenêtre.
            let mut outcome = Err("no-response".to_string());
            for _ in 0..60 {
                match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                    Ok(Some(report)) if report.token == token => {
                        outcome = match report.kind.as_str() {
                            "connected" => {
                                Ok(Some(automation::Identity::parse(report.message.as_deref())))
                            }
                            "login" => Ok(None),
                            // Site injoignable ou en maintenance : on ne sait pas.
                            _ => Err("no-response".to_string()),
                        };
                        break;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        if automation::ig_window(&app).is_none() {
                            outcome = Err("ig-closed".into());
                            break;
                        }
                    }
                }
            }
            outcome
        }
    };
    state.set_script(None);
    if let Ok(mut reports) = state.reports.lock() {
        *reports = None;
    }
    match result {
        Ok(Some(identity)) => {
            save_identity(&state, &account, identity).await;
            // Attendre la fermeture : son signal arrêterait une session lancée juste après.
            automation::close_ig_and_wait(&app).await;
            Ok(true)
        }
        Ok(None) => {
            {
                let mut store = state.store.lock().map_err(lock_err)?;
                if let Some(a) = store.accounts.get_mut(&account) {
                    a.connected = false;
                }
                let _ = store.save_accounts();
            }
            if silent {
                automation::close_ig_and_wait(&app).await;
            } else if let Some(window) = automation::ig_window(&app) {
                automation::reveal(&window);
            }
            Ok(false)
        }
        Err(e) => {
            if silent {
                automation::close_ig_and_wait(&app).await;
            }
            Err(e)
        }
    }
}

/// Déconnecte un compte : efface son profil de navigation, son pseudo et sa photo.
fn forget_login(app: &AppHandle, state: &AppState, account: &str) {
    if account == MAIN_ACCOUNT {
        // Le premier compte partage le profil de la fenêtre principale.
        let cleared = app
            .get_webview_window("main")
            .map(|w| w.clear_all_browsing_data().is_ok())
            .unwrap_or(false);
        if !cleared {
            state.paths.request_webview_reset();
        }
    } else {
        state.paths.delete_profile(account);
    }
    let avatars = state.paths.data.join(crate::store::AVATARS_DIR);
    for ext in ["jpg", "png", "webp", "gif"] {
        let _ = std::fs::remove_file(avatars.join(format!("{account}.{ext}")));
    }
}

#[tauri::command]
pub async fn logout(app: AppHandle) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let _guard = ProbeGuard::acquire(&state)?;
    automation::close_ig_and_wait(&app).await;
    let account = state.store.lock().map_err(lock_err)?.active_account();
    forget_login(&app, &state, &account);
    let mut store = state.store.lock().map_err(lock_err)?;
    if let Some(a) = store.accounts.get_mut(&account) {
        a.forget_identity();
    }
    store.forget_avatar(&account);
    store.save_accounts().map_err(|e| e.to_string())
}

/// Ajoute un compte (vide) et le rend actif : il reste à s'y connecter.
#[tauri::command]
pub async fn add_account(app: AppHandle) -> CmdResult<String> {
    let state = app.state::<AppState>();
    let _guard = ProbeGuard::acquire(&state)?;
    let id = {
        let mut store = state.store.lock().map_err(lock_err)?;
        if store.accounts.list.len() >= MAX_ACCOUNTS {
            return Err("too-many-accounts".into());
        }
        let mut id = format!("c{}", &automation::new_token()[..8]);
        while store.accounts.list.iter().any(|a| a.id == id) {
            id = format!("c{}", &automation::new_token()[..8]);
        }
        store.accounts.list.push(Account::new(&id, Utc::now()));
        store.accounts.active = id.clone();
        store.save_accounts().map_err(|e| e.to_string())?;
        id
    };
    automation::close_ig_and_wait(&app).await;
    Ok(id)
}

#[tauri::command]
pub async fn switch_account(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let _guard = ProbeGuard::acquire(&state)?;
    {
        let mut store = state.store.lock().map_err(lock_err)?;
        if !store.accounts.list.iter().any(|a| a.id == id) {
            return Err("unknown-account".into());
        }
        store.accounts.active = id;
        store.save_accounts().map_err(|e| e.to_string())?;
    }
    automation::close_ig_and_wait(&app).await;
    Ok(())
}

/// Retire un compte : sa connexion, son suivi et son historique sont effacés de l'application.
#[tauri::command]
pub async fn remove_account(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let _guard = ProbeGuard::acquire(&state)?;
    {
        let store = state.store.lock().map_err(lock_err)?;
        if !store.accounts.list.iter().any(|a| a.id == id) {
            return Err("unknown-account".into());
        }
        if store.accounts.list.len() <= 1 {
            return Err("last-account".into());
        }
    }
    automation::close_ig_and_wait(&app).await;
    forget_login(&app, &state, &id);
    let mut store = state.store.lock().map_err(lock_err)?;
    store.accounts.list.retain(|a| a.id != id);
    store.forget_account_data(&id);
    store.accounts.sanitize();
    store.save_accounts().map_err(|e| e.to_string())?;
    store.save_giveaways().map_err(|e| e.to_string())?;
    store.save_meta().map_err(|e| e.to_string())?;
    store.save_history().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn open_giveaway(app: AppHandle, code: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    ensure_window_free(&state)?;
    let code = sources::extract_code(&code).ok_or_else(|| "invalid-code".to_string())?;
    let lang = state
        .store
        .lock()
        .map_err(lock_err)?
        .settings
        .language
        .clone();
    state.set_script(None);
    open_ig_for_active(&app, &giveaway_url(&lang, &code), Visibility::Focus).await
}

#[tauri::command]
pub async fn show_ig_window(app: AppHandle) -> bool {
    match automation::ig_window(&app) {
        Some(window) => {
            automation::reveal(&window);
            true
        }
        None => false,
    }
}

/// Ouvre un lien dans le navigateur par défaut (sites connus uniquement).
#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> CmdResult<()> {
    let parsed = url::Url::parse(&url).map_err(|_| "invalid-url".to_string())?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let allowed = [
        "github.com",
        "www.instant-gaming.com",
        "instant-gaming.com",
        "signpath.org",
        "www.microsoft.com",
    ];
    if parsed.scheme() != "https" || !allowed.contains(&host.as_str()) {
        return Err("url-not-allowed".into());
    }
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_data_dir(app: AppHandle) -> CmdResult<()> {
    let path = app.state::<AppState>().paths.data.display().to_string();
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> CmdResult<UpdateInfo> {
    let state = app.state::<AppState>();
    update::check(&state.client).await
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProgress {
    received: u64,
    total: u64,
}

/// Télécharge, vérifie et installe la nouvelle version, puis relance l'application.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> CmdResult<()> {
    let state = app.state::<AppState>();
    if state.session_running() {
        return Err("update-busy".into());
    }
    let _busy = BusyGuard::acquire(&state)?;
    let release = update::latest(&state.client)
        .await
        .map_err(|_| "update-download".to_string())?;
    if !update::info(&release).can_install {
        return Err("update-none".into());
    }
    let (kind, target) = update::local_target().ok_or("update-none")?;
    let emitter = app.clone();
    let mut last_percent = u64::MAX;
    let bytes = update::download(&state.client, &release, kind, |received, total| {
        // Un événement par pourcent suffit.
        let percent = (received * 100).checked_div(total).unwrap_or(0);
        if percent != last_percent {
            last_percent = percent;
            let _ = emitter.emit("update-progress", UpdateProgress { received, total });
        }
    })
    .await?;
    // Le téléchargement peut durer plusieurs minutes : une session a pu commencer entre-temps, et
    // remplacer l'application la couperait net. Ce garde empêche aussi d'en démarrer une.
    let _guard = ProbeGuard::acquire(&state).map_err(|_| "update-busy".to_string())?;
    if kind == update::Kind::WindowsSetup {
        // Version installée : le nouvel installateur fait la mise à jour puis relance l'appli.
        let setup = update::stage_setup(&state.paths.data, &bytes)?;
        std::process::Command::new(&setup)
            .args(update::SETUP_ARGS)
            .spawn()
            .map_err(|_| "update-restart".to_string())?;
    } else {
        // L'exe portable sous Windows, le fichier .AppImage sous Linux.
        let exe = target;
        update::replace(&exe, &bytes)?;
        let mut relaunch = std::process::Command::new(&exe);
        if let Some(dir) = exe.parent() {
            relaunch.current_dir(dir);
        }
        relaunch.spawn().map_err(|_| "update-restart".to_string())?;
    }
    automation::close_ig(&app);
    app.exit(0);
    Ok(())
}

/// L'utilisateur a vu les gains annoncés.
#[tauri::command]
pub fn ack_wins(state: State<'_, AppState>) -> CmdResult<()> {
    let mut store = state.store.lock().map_err(lock_err)?;
    for w in &mut store.meta.wins {
        w.seen = true;
    }
    store.save_meta().map_err(|e| e.to_string())
}

/// Ferme le bandeau « nouveau mois » jusqu'au mois suivant.
#[tauri::command]
pub fn dismiss_month(state: State<'_, AppState>) -> CmdResult<()> {
    let mut store = state.store.lock().map_err(lock_err)?;
    store.meta.seen_month = Some(Local::now().format("%Y-%m").to_string());
    store.save_meta().map_err(|e| e.to_string())
}

/// Visite de l'écran Concours : les concours ajoutés jusqu'ici ne sont plus « nouveaux ».
#[tauri::command]
pub fn mark_giveaways_seen(state: State<'_, AppState>) -> CmdResult<()> {
    let mut store = state.store.lock().map_err(lock_err)?;
    store.meta.giveaways_seen_at = Some(Utc::now());
    store.save_meta().map_err(|e| e.to_string())
}

/// Notification du système (fin de session, gain), envoyée quand l'application est en arrière-plan.
#[tauri::command]
pub fn notify(app: AppHandle, title: String, body: String) -> CmdResult<()> {
    use tauri_plugin_notification::NotificationExt;
    let title: String = title.chars().take(80).collect();
    let body: String = body.chars().take(240).collect();
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .show()
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Sauvegardes

#[tauri::command]
pub fn list_backups(state: State<'_, AppState>) -> Vec<BackupInfo> {
    backup::list(&state.paths.data)
}

/// Remet une sauvegarde en place puis redémarre l'application (l'état actuel est sauvegardé avant).
#[tauri::command]
pub fn restore_backup(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    // Ni session, ni vérification, ni synchronisation, et aucune ne peut démarrer entre-temps.
    let _busy = BusyGuard::acquire(&state).map_err(|_| "restore-busy".to_string())?;
    let _guard = ProbeGuard::acquire(&state).map_err(|_| "restore-busy".to_string())?;
    // Le verrou reste pris jusqu'au redémarrage : plus rien n'écrit les fichiers entre-temps.
    let _store = state.store.lock().map_err(lock_err)?;
    backup::restore(&state.paths.data, &id, env!("CARGO_PKG_VERSION"))?;
    automation::close_ig(&app);
    app.restart();
}

// ---------------------------------------------------------------------------
// Signaler un problème

/// Informations techniques pour un ticket GitHub : version, système, réglages utiles et
/// dernières erreurs. Rien de personnel (ni pseudo, ni adresse de liste, ni dossier).
#[tauri::command]
pub fn problem_report(state: State<'_, AppState>) -> CmdResult<String> {
    let store = state.store.lock().map_err(lock_err)?;
    let s = &store.settings;
    let setup = match state.paths.setup {
        Setup::Installed => "installed",
        Setup::Scoop => "scoop",
        Setup::Portable if state.paths.portable => "portable",
        Setup::Portable => "portable (user data folder)",
    };
    let webview = tauri::webview_version().unwrap_or_else(|_| "?".into());
    let enabled = s.sources.iter().filter(|x| x.enabled).count();
    let connected = store.accounts.list.iter().filter(|a| a.connected).count();
    let mut lines = vec![
        format!("- Version: {} ({setup})", env!("CARGO_PKG_VERSION")),
        format!("- System: {} {}", os_name(), std::env::consts::ARCH),
        format!("- WebView: {webview}"),
        format!("- Language: {}", s.language),
        format!(
            "- Session: {:?}, careful mode {}, {} s, limit {}, IG window {}",
            s.mode,
            if s.safe_mode { "on" } else { "off" },
            s.seconds_per_giveaway,
            s.session_limit,
            if s.show_ig_window { "shown" } else { "hidden" },
        ),
        format!("- Sources: {enabled}/{} enabled", s.sources.len()),
        format!(
            "- Accounts: {} ({connected} signed in)",
            store.accounts.list.len()
        ),
        format!("- Giveaways known: {}", store.giveaways.len()),
    ];
    if let Some(last) = &store.meta.last_session {
        lines.push(format!(
            "- Last session: {:?}, {}/{} entered, {} already, {} errors, {} to check{}{}",
            last.mode,
            last.participated,
            last.total,
            last.already,
            last.errors,
            last.pending.len(),
            if last.stopped { ", stopped" } else { "" },
            last.stop_reason
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default(),
        ));
    }
    let errors: Vec<String> = store
        .history
        .iter()
        .rev()
        .filter(|h| matches!(h.outcome, Outcome::Error | Outcome::Login))
        .take(8)
        .map(|h| {
            format!(
                "  - {} {:?} {} {}",
                h.at.format("%Y-%m-%d %H:%M"),
                h.outcome,
                h.code,
                short(h.message.as_deref().unwrap_or(""), 120)
            )
            .trim_end()
            .to_string()
        })
        .collect();
    if !errors.is_empty() {
        lines.push("- Recent errors:".into());
        lines.extend(errors);
    }
    Ok(lines.join("\n"))
}

/// Le rapport part dans l'adresse d'un formulaire GitHub, dont la longueur est limitée.
fn short(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// Nom du système, sans rien d'identifiant.
fn os_name() -> String {
    if cfg!(target_os = "linux") {
        if let Ok(text) = std::fs::read_to_string("/etc/os-release") {
            if let Some(name) = text
                .lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_string())
            {
                return name;
            }
        }
    }
    std::env::consts::OS.to_string()
}
