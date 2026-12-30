//! Déroulement d'une session de participation (automatique ou manuelle).

use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, UserAttentionType};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio::time::Instant;

use crate::automation::{self, Report, ScriptMode, Visibility};
use crate::checker::giveaway_url;
use crate::model::{Outcome, SessionMode, SessionSummary, Status, SAFE_MIN_DELAY};
use crate::state::AppState;

/// Délai maximal d'attente d'une réponse de la page en mode automatique.
const AUTO_TIMEOUT: Duration = Duration::from_secs(45);
/// « Arrêter », « Passer » ou « Suivant » pendant qu'une page travaille : temps laissé à une
/// participation déjà envoyée pour être confirmée par le site, puis notée.
const LAST_WORD_AUTO: Duration = Duration::from_millis(2500);
const LAST_WORD_MANUAL: Duration = Duration::from_millis(900);
/// Concours d'affilée renvoyés vers une autre page avant de douter : ce n'est sans doute pas eux
/// qui sont terminés, mais le site qui a un problème.
const MAX_REDIRECTS: usize = 3;
/// Pause après une participation détectée en mode manuel, avant de passer au suivant.
const MANUAL_AFTER_SUCCESS: Duration = Duration::from_millis(1200);
/// Mode prudent : arrêt dès la première vérification « êtes-vous humain ? » demandée par le site.
const SAFE_MAX_CAPTCHAS: usize = 1;
/// Arrêt après ce nombre d'erreurs techniques d'affilée (site injoignable, page inattendue...).
const MAX_CONSECUTIVE_ERRORS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Pause,
    Resume,
    Stop,
    Skip,
    Next,
    IgClosed,
}

impl Control {
    pub fn parse(action: &str) -> Option<Control> {
        match action {
            "pause" => Some(Control::Pause),
            "resume" => Some(Control::Resume),
            "stop" => Some(Control::Stop),
            "skip" => Some(Control::Skip),
            "next" => Some(Control::Next),
            _ => None,
        }
    }

    fn stops(self) -> bool {
        matches!(self, Control::Stop | Control::IgClosed)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// "running", "paused", "login" ou "finished".
    pub state: &'static str,
    pub mode: SessionMode,
    pub index: usize,
    pub total: usize,
    pub current: Option<String>,
    pub participated: usize,
    pub already: usize,
    pub opened: usize,
    pub ended: usize,
    pub errors: usize,
    pub skipped: usize,
    pub pending: usize,
    pub remaining_secs: u64,
    /// Secondes restantes avant le concours suivant (mode manuel).
    pub countdown: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub at: DateTime<Utc>,
    pub code: String,
    pub outcome: Outcome,
    pub message: Option<String>,
}

enum Wait {
    Report(Report),
    Control(Control),
    Timeout,
}

/// Lance une session en arrière-plan. Renvoie le nombre de concours à traiter.
/// `limited` vaut la limite appliquée à la file (0 si aucune). La session reste attachée à
/// `account`, le compte dont la file a été calculée.
pub fn start(
    app: &AppHandle,
    mode: SessionMode,
    codes: Vec<String>,
    limited: usize,
    account: String,
) -> Result<usize, String> {
    if codes.is_empty() {
        return Err("no-giveaways".into());
    }
    let state = app.state::<AppState>();
    let (ctl_tx, ctl_rx) = unbounded_channel();
    let (rep_tx, rep_rx) = unbounded_channel();
    {
        let mut session = state.session.lock().map_err(|e| e.to_string())?;
        if session.is_some() {
            return Err("session-running".into());
        }
        *session = Some(ctl_tx);
        // Vérifié une fois la session inscrite : `ProbeGuard` fait l'inverse, donc une session et
        // une vérification de compte ne peuvent pas prendre la fenêtre en même temps.
        if state.probing.load(Ordering::SeqCst) {
            *session = None;
            return Err("probing".into());
        }
    }
    if let Ok(mut reports) = state.reports.lock() {
        *reports = Some(rep_tx);
    }
    let total = codes.len();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        run(handle, mode, codes, limited, account, ctl_rx, rep_rx).await;
    });
    Ok(total)
}

/// Comme `wait_event`, mais une pause n'interrompt pas l'attente : la page continue pendant ce
/// temps (la rouvrir donnerait « déjà inscrit » ou une deuxième participation), et son résultat
/// est rendu dès qu'il arrive, même si l'utilisateur arrête ou ferme sans reprendre.
/// `on_pause` est appelé à chaque pause et à chaque reprise.
async fn wait_page(
    ctl: &mut UnboundedReceiver<Control>,
    rep: &mut UnboundedReceiver<Report>,
    token: &str,
    timeout: Duration,
    mut on_pause: impl FnMut(bool),
) -> Wait {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match wait_event(ctl, rep, token, left).await {
            Wait::Control(Control::Pause) => on_pause(true),
            Wait::Control(Control::Resume) => on_pause(false),
            other => return other,
        }
    }
}

/// Participation déjà faite sur la page en cours, si elle est confirmée avant `grace`.
async fn last_word(
    rep: &mut UnboundedReceiver<Report>,
    token: &str,
    grace: Duration,
) -> Option<Outcome> {
    let deadline = Instant::now() + grace;
    loop {
        // Un rapport déjà arrivé est lu même si `grace` est nul.
        let report = match rep.try_recv() {
            Ok(report) => report,
            Err(_) => tokio::time::timeout_at(deadline, rep.recv()).await.ok()??,
        };
        if report.token == token {
            return match report.kind.as_str() {
                "participated" => Some(Outcome::Participated),
                "already" => Some(Outcome::Already),
                _ => None,
            };
        }
    }
}

async fn wait_event(
    ctl: &mut UnboundedReceiver<Control>,
    rep: &mut UnboundedReceiver<Report>,
    token: &str,
    timeout: Duration,
) -> Wait {
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            control = ctl.recv() => return Wait::Control(control.unwrap_or(Control::Stop)),
            Some(report) = rep.recv() => {
                if report.token == token {
                    return Wait::Report(report);
                }
            }
            _ = &mut deadline => return Wait::Timeout,
        }
    }
}

/// Attend « Reprendre » (true) ou « Arrêter » (false).
async fn wait_resume(ctl: &mut UnboundedReceiver<Control>) -> bool {
    loop {
        match ctl.recv().await {
            Some(Control::Resume) => return true,
            Some(c) if c.stops() => return false,
            Some(_) => continue,
            None => return false,
        }
    }
}

fn emit_progress(app: &AppHandle, progress: &Progress) {
    // Gardé aussi côté Rust : l'interface le relit si elle est rechargée pendant la session.
    if let Ok(mut current) = app.state::<AppState>().progress.lock() {
        *current = Some(progress.clone());
    }
    let _ = app.emit("session-progress", progress);
}

fn estimate(mode: SessionMode, remaining: usize, delay: f64) -> u64 {
    let per_item = match mode {
        SessionMode::Auto => delay + 3.0,
        SessionMode::Manual => delay,
    };
    (remaining as f64 * per_item).round() as u64
}

/// Traduit le rapport de la page. `None` : le compte n'est pas connecté.
/// Le booléen indique un avertissement affiché par le site lui-même.
fn map_auto_report(report: &Report) -> Option<(Outcome, Option<String>, bool)> {
    Some(match report.kind.as_str() {
        "participated" => (Outcome::Participated, None, false),
        "already" => (Outcome::Already, None, false),
        "ended" => (Outcome::Ended, None, false),
        "captcha" => (Outcome::Captcha, None, false),
        "login" => return None,
        "nobutton" => (Outcome::Error, Some("button-not-found".into()), false),
        "timeout" | "unreachable" => (Outcome::Error, Some("no-response".into()), false),
        "error" => (Outcome::Error, report.message.clone(), true),
        other => (Outcome::Error, Some(other.to_string()), false),
    })
}

async fn run(
    app: AppHandle,
    mode: SessionMode,
    codes: Vec<String>,
    limited: usize,
    account: String,
    mut ctl: UnboundedReceiver<Control>,
    mut rep: UnboundedReceiver<Report>,
) {
    let state = app.state::<AppState>();
    let (lang, delay, safe, show_ig) = match state.store.lock() {
        Ok(store) => (
            store.settings.language.clone(),
            store.settings.seconds_per_giveaway,
            store.settings.safe_mode,
            store.settings.show_ig_window,
        ),
        Err(_) => ("fr".to_string(), SAFE_MIN_DELAY, true, false),
    };
    // En mode automatique, la fenêtre peut rester cachée ; la fermer la cache sans arrêter la session.
    state
        .ig_hide_on_close
        .store(mode == SessionMode::Auto, Ordering::SeqCst);
    let careful = safe && mode == SessionMode::Auto;
    // En mode prudent, on laisse toujours au moins quelques secondes entre deux concours.
    let delay = if careful {
        delay.max(SAFE_MIN_DELAY)
    } else {
        delay
    };
    let total = codes.len();
    let mut summary = SessionSummary {
        started_at: Some(Utc::now()),
        mode,
        total,
        limited,
        ..SessionSummary::default()
    };
    let mut captchas = 0usize;
    let mut consecutive_errors = 0usize;
    let mut progress = Progress {
        state: "running",
        mode,
        index: 0,
        total,
        current: None,
        participated: 0,
        already: 0,
        opened: 0,
        ended: 0,
        errors: 0,
        skipped: 0,
        pending: 0,
        remaining_secs: estimate(mode, total, delay),
        countdown: None,
    };
    let mut i = 0;
    let mut first = true;
    // Pause demandée pendant une participation automatique (voir plus bas).
    let mut paused = false;
    // Concours d'affilée « terminés » parce que le site a renvoyé vers une autre page.
    let mut redirected: Vec<String> = Vec::new();

    'session: while i < total {
        let code = codes[i].clone();
        progress.state = "running";
        progress.index = i;
        progress.current = Some(code.clone());
        progress.countdown = None;
        progress.remaining_secs = estimate(mode, total - i, delay);
        emit_progress(&app, &progress);

        let token = automation::new_token();
        let script_mode = match mode {
            SessionMode::Auto => ScriptMode::Auto,
            SessionMode::Manual => ScriptMode::Watch,
        };
        state.set_script(Some(automation::build_script(script_mode, &code, &token)));
        while rep.try_recv().is_ok() {}

        let mut site_warning = false;
        let mut redirect = false;
        // Arrêt demandé : la page en cours est notée si besoin, puis la session se termine.
        let mut stop = false;
        let grace = match mode {
            SessionMode::Auto => LAST_WORD_AUTO,
            SessionMode::Manual => LAST_WORD_MANUAL,
        };
        let visibility = match (first, mode) {
            (false, _) => Visibility::Keep,
            (true, SessionMode::Manual) => Visibility::Focus,
            (true, SessionMode::Auto) if show_ig => Visibility::Show,
            (true, SessionMode::Auto) => Visibility::Hidden,
        };
        let (outcome, message) =
            match automation::open_ig(&app, &giveaway_url(&lang, &code), visibility) {
                Err(error) => (Outcome::Error, Some(error)),
                Ok(_) => {
                    first = false;
                    match mode {
                        SessionMode::Auto => {
                            // La page a peut-être déjà envoyé la participation quand on demande une
                            // pause : son résultat est attendu, et noté tout de suite.
                            let wait =
                                wait_page(&mut ctl, &mut rep, &token, AUTO_TIMEOUT, |pause| {
                                    paused = pause;
                                    progress.state = if pause { "paused" } else { "running" };
                                    emit_progress(&app, &progress);
                                })
                                .await;
                            match wait {
                                Wait::Report(report) => match map_auto_report(&report) {
                                    Some((outcome, message, warning)) => {
                                        site_warning = warning;
                                        redirect = is_redirect(&report);
                                        (outcome, message)
                                    }
                                    None => {
                                        // Compte déconnecté : on attend que l'utilisateur se connecte.
                                        // Sans script : il participerait à la place de l'utilisateur
                                        // sur chaque page ouverte pendant la connexion.
                                        state.set_script(None);
                                        set_connected(&app, &account, false);
                                        paused = false;
                                        progress.state = "login";
                                        emit_progress(&app, &progress);
                                        if let Some(window) = automation::ig_window(&app) {
                                            automation::reveal(&window);
                                        }
                                        if wait_resume(&mut ctl).await {
                                            continue 'session;
                                        }
                                        summary.stopped = true;
                                        break 'session;
                                    }
                                },
                                Wait::Timeout => (Outcome::Error, Some("no-response".into())),
                                // Pause et reprise sont traitées par `wait_page`.
                                Wait::Control(control) => {
                                    stop = control.stops();
                                    // Page encore en chargement : elle ne recevra pas le script.
                                    state.set_script(None);
                                    let grace = if automation::stop_script(&app) {
                                        grace
                                    } else {
                                        Duration::ZERO
                                    };
                                    let done = last_word(&mut rep, &token, grace).await;
                                    (done.unwrap_or(Outcome::Skipped), None)
                                }
                            }
                        }
                        SessionMode::Manual => {
                            let mut remaining = delay.ceil().max(1.0) as u64;
                            let mut result = (Outcome::Opened, None);
                            // Compte non connecté : le compte à rebours attend la connexion.
                            let mut login = false;
                            loop {
                                progress.state = if login { "login" } else { "running" };
                                progress.countdown = (!login).then_some(remaining);
                                emit_progress(&app, &progress);
                                if remaining == 0 {
                                    break;
                                }
                                match wait_event(&mut ctl, &mut rep, &token, Duration::from_secs(1))
                                    .await
                                {
                                    Wait::Timeout if login => {}
                                    Wait::Timeout => remaining -= 1,
                                    Wait::Report(report) => match report.kind.as_str() {
                                        "participated" => {
                                            result = (Outcome::Participated, None);
                                            tokio::time::sleep(MANUAL_AFTER_SUCCESS).await;
                                            break;
                                        }
                                        "already" => {
                                            result = (Outcome::Already, None);
                                            break;
                                        }
                                        "ended" => {
                                            redirect = is_redirect(&report);
                                            result = (Outcome::Ended, None);
                                            break;
                                        }
                                        "unreachable" => {
                                            result = (Outcome::Error, Some("no-response".into()));
                                            break;
                                        }
                                        "login" => {
                                            set_connected(&app, &account, false);
                                            login = true;
                                        }
                                        _ => {}
                                    },
                                    Wait::Control(Control::Next) if !login => break,
                                    Wait::Control(Control::Skip | Control::Next) => {
                                        result = (Outcome::Skipped, None);
                                        break;
                                    }
                                    // Connexion faite : la page est rouverte.
                                    Wait::Control(Control::Resume) if login => continue 'session,
                                    Wait::Control(Control::Resume) => {}
                                    Wait::Control(Control::Pause) if login => {}
                                    Wait::Control(Control::Pause) => {
                                        progress.state = "paused";
                                        emit_progress(&app, &progress);
                                        if !wait_resume(&mut ctl).await {
                                            stop = true;
                                            break;
                                        }
                                    }
                                    Wait::Control(Control::Stop | Control::IgClosed) => {
                                        stop = true;
                                        break;
                                    }
                                }
                            }
                            progress.countdown = None;
                            // Clic sur « Participer » juste avant « Suivant », « Arrêter » ou la fin
                            // du compte à rebours : le site n'a pas encore confirmé.
                            if stop || matches!(result.0, Outcome::Opened | Outcome::Skipped) {
                                let grace = if automation::ig_window(&app).is_some() {
                                    grace
                                } else {
                                    Duration::ZERO
                                };
                                if let Some(done) = last_word(&mut rep, &token, grace).await {
                                    result = (done, None);
                                }
                            }
                            result
                        }
                    }
                }
            };

        // Page traitée : le script ne doit plus agir si l'utilisateur navigue dans la fenêtre.
        state.set_script(None);
        if stop && !outcome.done_for_month() {
            // Arrêté avant d'avoir participé : rien à noter pour ce concours.
            summary.stopped = true;
            break 'session;
        }
        record(&app, &account, &code, outcome, mode, message.clone());
        if redirect {
            redirected.push(code.clone());
            if redirected.len() >= MAX_REDIRECTS {
                doubt(&app, &redirected);
            }
        } else {
            redirected.clear();
        }
        match outcome {
            Outcome::Participated => summary.participated += 1,
            Outcome::Already => summary.already += 1,
            Outcome::Opened => summary.opened += 1,
            Outcome::Ended => summary.ended += 1,
            Outcome::Skipped => summary.skipped += 1,
            Outcome::Captcha => summary.pending.push(code.clone()),
            Outcome::Error | Outcome::Login => summary.errors += 1,
        }
        progress.participated = summary.participated;
        progress.already = summary.already;
        progress.opened = summary.opened;
        progress.ended = summary.ended;
        progress.skipped = summary.skipped;
        progress.errors = summary.errors;
        progress.pending = summary.pending.len();
        let _ = app.emit(
            "session-log",
            LogEntry {
                at: Utc::now(),
                code: code.clone(),
                outcome,
                message,
            },
        );
        i += 1;
        progress.index = i;
        if stop {
            summary.stopped = true;
            break 'session;
        }

        // Garde-fous : on s'arrête dès que le site montre des signes de méfiance ou ne répond plus.
        if outcome == Outcome::Error && !site_warning {
            consecutive_errors += 1;
        } else if outcome != Outcome::Skipped {
            consecutive_errors = 0;
        }
        if outcome == Outcome::Captcha {
            captchas += 1;
        }
        let stop_reason = if careful && site_warning {
            Some("warning")
        } else if careful && captchas >= SAFE_MAX_CAPTCHAS {
            Some("captcha")
        } else if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            Some("errors")
        } else {
            None
        };
        if let Some(reason) = stop_reason {
            // Noté même au dernier concours : la série « tous les comptes » doit s'arrêter aussi.
            summary.stop_reason = Some(reason.to_string());
            if i < total {
                summary.stopped = true;
                break 'session;
            }
        }

        // Rythme entre deux concours en mode automatique (pas d'attente après « Passer »).
        if mode == SessionMode::Auto && i < total {
            let wait = if outcome == Outcome::Skipped {
                0.0
            } else {
                delay
            };
            progress.remaining_secs = estimate(mode, total - i, delay);
            emit_progress(&app, &progress);
            let pace = tokio::time::sleep(Duration::from_secs_f64(wait));
            tokio::pin!(pace);
            loop {
                if paused {
                    progress.state = "paused";
                    emit_progress(&app, &progress);
                    if !wait_resume(&mut ctl).await {
                        summary.stopped = true;
                        break 'session;
                    }
                    // Une pause très courte ne raccourcit pas le délai entre deux concours.
                    paused = false;
                    progress.state = "running";
                    emit_progress(&app, &progress);
                }
                tokio::select! {
                    _ = &mut pace => break,
                    control = ctl.recv() => match control.unwrap_or(Control::Stop) {
                        Control::Next | Control::Skip => break,
                        Control::Resume => {}
                        Control::Pause => paused = true,
                        Control::Stop | Control::IgClosed => {
                            summary.stopped = true;
                            break 'session;
                        }
                    },
                }
            }
        }
    }

    finish(&app, summary, progress).await;
}

/// Le site a renvoyé vers une autre page au lieu d'afficher le concours.
fn is_redirect(report: &Report) -> bool {
    report.kind == "ended" && report.message.as_deref() == Some("redirect")
}

/// Trop de concours « terminés » d'affilée pour que ce soit vrai : ils redeviennent « à vérifier »
/// et la prochaine mise à jour de la liste relira leur page.
fn doubt(app: &AppHandle, codes: &[String]) {
    let state = app.state::<AppState>();
    let Ok(mut store) = state.store.lock() else {
        return;
    };
    for code in codes {
        store.set_status(code, Status::Unknown, Utc::now());
    }
    let _ = store.save_giveaways();
}

/// Note si le compte est connecté, d'après ce que le site vient de répondre.
fn set_connected(app: &AppHandle, account: &str, connected: bool) {
    let state = app.state::<AppState>();
    if connected {
        state.paths.keep_profile(account);
    }
    let Ok(mut store) = state.store.lock() else {
        return;
    };
    match store.accounts.get_mut(account) {
        Some(a) if a.connected != connected => a.connected = connected,
        _ => return,
    }
    let _ = store.save_accounts();
}

/// Prévient l'interface que les données n'ont pas pu être écrites (disque plein, dossier retiré…).
fn warn_if_unsaved(app: &AppHandle, saved: std::io::Result<()>) {
    if saved.is_err() {
        let _ = app.emit("save-failed", ());
    }
}

fn record(
    app: &AppHandle,
    account: &str,
    code: &str,
    outcome: Outcome,
    mode: SessionMode,
    message: Option<String>,
) {
    if matches!(outcome, Outcome::Participated | Outcome::Already) {
        set_connected(app, account, true);
    }
    let state = app.state::<AppState>();
    let Ok(mut store) = state.store.lock() else {
        return;
    };
    store.record(account, code, outcome, mode, message, Utc::now());
    // Enregistré à chaque concours : fermer l'application en pleine session ne perd rien.
    let saved = store.save_giveaways().and(store.save_history());
    drop(store);
    warn_if_unsaved(app, saved);
}

async fn finish(app: &AppHandle, mut summary: SessionSummary, mut progress: Progress) {
    let state = app.state::<AppState>();
    summary.finished_at = Some(Utc::now());
    if let Ok(mut store) = state.store.lock() {
        store.meta.last_session = Some(summary.clone());
        let saved = store
            .save_history()
            .and(store.save_giveaways())
            .and(store.save_meta());
        drop(store);
        warn_if_unsaved(app, saved);
    }
    state.set_script(None);
    state.ig_hide_on_close.store(false, Ordering::SeqCst);
    // La session reste inscrite jusqu'à la fermeture de la fenêtre : sinon, le signal de fermeture
    // pourrait arrêter la session suivante, lancée aussitôt.
    automation::close_ig_and_wait(app).await;
    if let Ok(mut session) = state.session.lock() {
        *session = None;
    }
    if let Ok(mut reports) = state.reports.lock() {
        *reports = None;
    }
    if let Ok(mut current) = state.progress.lock() {
        *current = None;
    }

    progress.state = "finished";
    progress.current = None;
    progress.countdown = None;
    progress.remaining_secs = 0;
    let _ = app.emit("session-progress", &progress);
    let _ = app.emit("session-finished", &summary);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.request_user_attention(Some(UserAttentionType::Informational));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(kind: &str, token: &str) -> Report {
        Report {
            kind: kind.into(),
            code: "A".into(),
            token: token.into(),
            message: None,
        }
    }

    #[test]
    fn an_entry_made_during_a_pause_is_kept() {
        tauri::async_runtime::block_on(async {
            let (ctl_tx, mut ctl) = unbounded_channel();
            let (rep_tx, mut rep) = unbounded_channel();
            let page = tauri::async_runtime::spawn(async move {
                let pause = Duration::from_millis(30);
                ctl_tx.send(Control::Pause).unwrap();
                tokio::time::sleep(pause).await;
                // Un rapport d'une page précédente est ignoré, celui de la page en cours est gardé.
                rep_tx.send(report("ended", "old")).unwrap();
                rep_tx.send(report("participated", "tok")).unwrap();
                tokio::time::sleep(pause).await;
                ctl_tx.send(Control::Resume).unwrap();
                tokio::time::sleep(pause).await;
            });
            let mut states = Vec::new();
            let wait = wait_page(
                &mut ctl,
                &mut rep,
                "tok",
                Duration::from_secs(5),
                |paused| states.push(paused),
            )
            .await;
            page.await.unwrap();
            assert!(matches!(wait, Wait::Report(r) if r.kind == "participated"));
            // Rendue pendant la pause, sans attendre la reprise : elle est donc notée même si la
            // session est arrêtée ou l'application fermée entre-temps.
            assert_eq!(states, vec![true]);
        });
    }

    #[test]
    fn stopping_during_a_pause_stops_the_session() {
        tauri::async_runtime::block_on(async {
            let (ctl_tx, mut ctl) = unbounded_channel();
            let (_rep_tx, mut rep) = unbounded_channel();
            ctl_tx.send(Control::Pause).unwrap();
            ctl_tx.send(Control::Stop).unwrap();
            let wait = wait_page(&mut ctl, &mut rep, "tok", Duration::from_secs(5), |_| {}).await;
            assert!(matches!(wait, Wait::Control(Control::Stop)));
        });
    }

    #[test]
    fn page_reports_become_outcomes() {
        let map =
            |kind: &str| map_auto_report(&report(kind, "t")).map(|(o, _, warning)| (o, warning));
        assert_eq!(map("participated"), Some((Outcome::Participated, false)));
        assert_eq!(map("already"), Some((Outcome::Already, false)));
        assert_eq!(map("captcha"), Some((Outcome::Captcha, false)));
        // Seul un avertissement du site lui-même compte comme tel (arrêt en mode prudent).
        assert_eq!(map("error"), Some((Outcome::Error, true)));
        assert_eq!(map("timeout"), Some((Outcome::Error, false)));
        // Compte déconnecté : pas un résultat, la session attend.
        assert_eq!(map("login"), None);
    }

    #[test]
    fn an_entry_sent_just_before_stopping_is_kept() {
        tauri::async_runtime::block_on(async {
            let grace = Duration::from_millis(400);
            // Confirmée un peu après l'arrêt ; le rapport d'une page précédente est ignoré.
            let (tx, mut rep) = unbounded_channel();
            tx.send(report("participated", "old")).unwrap();
            let late = tx.clone();
            let page = tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                late.send(report("participated", "tok")).unwrap();
            });
            let done = last_word(&mut rep, "tok", grace).await;
            assert_eq!(done, Some(Outcome::Participated));
            page.await.unwrap();
            // Déjà arrivée quand la fenêtre a été fermée.
            tx.send(report("already", "tok")).unwrap();
            let done = last_word(&mut rep, "tok", Duration::ZERO).await;
            assert_eq!(done, Some(Outcome::Already));
            // Pas de participation : clic évité à temps, ou page muette.
            tx.send(report("cancelled", "tok")).unwrap();
            assert_eq!(last_word(&mut rep, "tok", grace).await, None);
            assert_eq!(
                last_word(&mut rep, "tok", Duration::from_millis(30)).await,
                None
            );
        });
    }
}
