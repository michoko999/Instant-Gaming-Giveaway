//! Confirmation avant de fermer l'application pendant une session.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tauri::{Manager, Window};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

use crate::session::Control;
use crate::state::AppState;

/// Temps laissé à la session pour noter une participation déjà envoyée.
const LAST_WORD: Duration = Duration::from_secs(5);

/// Une session est en cours et la question n'est pas déjà posée. Si elle l'est, l'utilisateur
/// insiste (ou la question ne s'est pas affichée) : l'application se ferme.
pub fn must_ask(window: &Window) -> bool {
    window
        .try_state::<AppState>()
        .is_some_and(|state| state.session_running() && !state.closing.swap(true, Ordering::SeqCst))
}

/// Pose la question, puis ferme l'application ou laisse la session continuer.
pub fn ask(window: &Window) {
    let language = window
        .state::<AppState>()
        .store
        .lock()
        .map(|store| store.settings.language.clone())
        .unwrap_or_default();
    let [message, close, stay] = texts(&language);
    let window = window.clone();
    window
        .dialog()
        .message(message)
        .title("Giveaway IG")
        .parent(&window)
        .buttons(MessageDialogButtons::OkCancelCustom(
            close.into(),
            stay.into(),
        ))
        .show(move |confirmed| {
            if confirmed {
                tauri::async_runtime::spawn(stop_and_close(window));
            } else {
                let state = window.state::<AppState>();
                state.closing.store(false, Ordering::SeqCst);
            }
        });
}

/// Termine la session proprement, puis ferme la fenêtre (et l'application avec elle).
async fn stop_and_close(window: Window) {
    let _ = window.hide();
    let state = window.state::<AppState>();
    if state.send_control(Control::Stop) {
        let ended = async {
            while state.session_running() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let _ = tokio::time::timeout(LAST_WORD, ended).await;
    }
    let _ = window.destroy();
}

/// Question, bouton pour fermer, bouton pour rester.
fn texts(language: &str) -> [&'static str; 3] {
    match language {
        "fr" => [
            "Une session est en cours. Si tu fermes l'application, elle s'arrête ; ce qui est déjà fait est gardé.",
            "Fermer",
            "Continuer la session",
        ],
        "es" => [
            "Hay una sesión en curso. Si cierras la aplicación, se detiene; lo que ya está hecho se conserva.",
            "Cerrar",
            "Continuar la sesión",
        ],
        "de" => [
            "Eine Sitzung läuft. Wenn du die App schließt, wird sie beendet; was schon erledigt ist, bleibt gespeichert.",
            "Schließen",
            "Sitzung fortsetzen",
        ],
        "pt" => [
            "Há uma sessão em curso. Se fechares a aplicação, ela para; o que já está feito fica guardado.",
            "Fechar",
            "Continuar a sessão",
        ],
        "it" => [
            "C'è una sessione in corso. Se chiudi l'app, si ferma; ciò che è già fatto viene conservato.",
            "Chiudi",
            "Continua la sessione",
        ],
        "pl" => [
            "Trwa sesja. Jeśli zamkniesz aplikację, sesja się zatrzyma; to, co już zrobiono, zostanie zachowane.",
            "Zamknij",
            "Kontynuuj sesję",
        ],
        _ => [
            "A session is running. If you close the app, it stops; what is already done is kept.",
            "Close",
            "Continue the session",
        ],
    }
}
