//! Vérification de l'état des concours en lisant leur page publique.

use std::sync::Mutex;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use reqwest::{Client, Response, StatusCode};
use tokio::time::Instant;

use crate::model::Status;
use crate::sources::read_text;

/// Textes affichés par Instant Gaming selon la langue de la page :
/// (langue, concours terminé, concours ouvert).
const MARKERS: [(&str, &str, &str); 7] = [
    ("fr", "Ce Giveaway est terminé", "Gagne le jeu de ton choix"),
    ("en", "This giveaway is over", "Win the game of your choice"),
    (
        "es",
        "Este sorteo ya ha terminado",
        "Gana el juego que quieras",
    ),
    (
        "de",
        "Dieses Giveaway ist vorüber",
        "Gewinne ein Spiel deiner Wahl",
    ),
    ("pt", "O giveaway terminou", "Ganha um jogo à tua escolha"),
    (
        "it",
        "Questo giveaway è finito",
        "Vinci un gioco a tua scelta",
    ),
    (
        "pl",
        "To giveaway zakończone",
        "Wygraj wybraną przez siebie grę",
    ),
];

/// Nombre de pages vérifiées en même temps (volontairement modeste pour ne pas surcharger le site).
pub const CONCURRENCY: usize = 4;
/// Après ce nombre de pages injoignables d'affilée, la vérification s'arrête : avec un site en
/// panne, attendre chaque page prendrait des dizaines de minutes.
const MAX_FAILURES: usize = 8;
/// Attente quand le site demande de ralentir (429) sans préciser de durée, et attente maximale.
const SLOW_DOWN: Duration = Duration::from_secs(5);
const MAX_SLOW_DOWN: Duration = Duration::from_secs(30);

pub fn giveaway_url(lang: &str, code: &str) -> String {
    format!("https://www.instant-gaming.com/{lang}/giveaway/{code}")
}

/// Tous les textes « concours terminé », pour le script de la fenêtre Instant Gaming.
pub fn ended_markers() -> Vec<&'static str> {
    MARKERS.iter().map(|(_, ended, _)| *ended).collect()
}

/// Détermine l'état d'un concours à partir de la réponse HTTP.
pub fn classify(http_status: u16, body: &str) -> Status {
    if http_status == 404 || http_status == 410 {
        return Status::Ended;
    }
    if !(200..300).contains(&http_status) {
        return Status::Unknown;
    }
    if MARKERS.iter().any(|(_, ended, _)| body.contains(ended)) {
        return Status::Ended;
    }
    if MARKERS.iter().any(|(_, _, active)| body.contains(active))
        || body.contains("participate-actions")
    {
        return Status::Active;
    }
    Status::Unknown
}

/// Un gagnant affiché sur la page d'un concours (« Derniers gagnants »).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Winner {
    pub nickname: String,
    /// Identifiant du profil public (`/user/<profil>`).
    pub profile: Option<String>,
    /// Page du jeu gagné.
    pub product_url: Option<String>,
}

/// Lit la liste des derniers gagnants, écrite en JSON dans la page
/// (`window.giveaway = { …, winners: [ … ] }`). Liste vide si elle est absente ou illisible.
pub fn parse_winners(body: &str) -> Vec<Winner> {
    #[derive(serde::Deserialize)]
    struct RawProduct {
        #[serde(default)]
        url: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawWinner {
        #[serde(default)]
        nickname: String,
        #[serde(default)]
        profile_url: Option<String>,
        #[serde(default)]
        product: Option<RawProduct>,
    }
    let Some(start) = body.find("window.giveaway") else {
        return Vec::new();
    };
    let rest = &body[start..];
    let Some(key) = rest.find("winners") else {
        return Vec::new();
    };
    let after = rest[key + "winners".len()..].trim_start_matches(['"', '\'']);
    let Some(after) = after.trim_start().strip_prefix(':') else {
        return Vec::new();
    };
    let Some(json) = balanced_array(after.trim_start()) else {
        return Vec::new();
    };
    let raw: Vec<RawWinner> = serde_json::from_str(json).unwrap_or_default();
    raw.into_iter()
        .map(|w| Winner {
            nickname: w.nickname.trim().to_string(),
            profile: w.profile_url.as_deref().and_then(profile_from_url),
            product_url: w
                .product
                .and_then(|p| p.url)
                .filter(|u| u.starts_with("https://")),
        })
        .collect()
}

/// Identifiant de profil dans une adresse `…/user/<profil>`.
pub fn profile_from_url(url: &str) -> Option<String> {
    let rest = url.split("/user/").nth(1)?;
    let profile = rest.split(['/', '?', '#']).next()?.trim();
    (!profile.is_empty()).then(|| profile.to_string())
}

/// Le tableau JSON qui commence au début de `text` (crochets équilibrés, chaînes respectées).
fn balanced_array(text: &str) -> Option<&str> {
    if !text.starts_with('[') {
        return None;
    }
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for (i, c) in text.char_indices() {
        if i > 200_000 {
            return None;
        }
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '[' | '{' => depth += 1,
            ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Résultat de la vérification d'une page.
#[derive(Debug, Clone, Default)]
pub struct PageCheck {
    pub status: Status,
    pub winners: Vec<Winner>,
    /// Le site a répondu normalement (même si l'état du concours n'a pas pu être lu).
    pub reached: bool,
}

/// Durée d'attente demandée par le site (`Retry-After`, en secondes).
fn retry_after(response: &Response) -> Duration {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok()?.trim().parse().ok())
        .map_or(SLOW_DOWN, Duration::from_secs)
}

/// `resume_at` est commun à toutes les pages : quand le site demande de ralentir, elles
/// attendent toutes, au lieu de continuer à trois pendant qu'une seule patiente.
async fn check_one(client: &Client, url: &str, resume_at: &Mutex<Instant>) -> PageCheck {
    for attempt in 0..3 {
        let resume = resume_at.lock().map_or_else(|_| Instant::now(), |at| *at);
        tokio::time::sleep_until(resume).await;
        let response = match client.get(url).send().await {
            Ok(response) => response,
            Err(e) if e.is_timeout() && attempt == 0 => continue,
            Err(_) => return PageCheck::default(),
        };
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let wait = retry_after(&response);
            if wait > MAX_SLOW_DOWN {
                return PageCheck::default();
            }
            if let Ok(mut at) = resume_at.lock() {
                *at = (*at).max(Instant::now() + wait);
            }
            continue;
        }
        let Ok(body) = read_text(response).await else {
            return PageCheck::default();
        };
        return PageCheck {
            status: classify(status.as_u16(), &body),
            winners: parse_winners(&body),
            reached: status.is_success()
                || matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE),
        };
    }
    PageCheck::default()
}

/// Vérifie une liste de codes ; `on_result` est appelé après chaque page.
/// Renvoie `false` si la vérification a été abandonnée parce que le site ne répond pas.
pub async fn check_all<F>(client: &Client, lang: &str, codes: Vec<String>, on_result: F) -> bool
where
    F: FnMut(&str, PageCheck),
{
    let pages = codes
        .into_iter()
        .map(|code| (giveaway_url(lang, &code), code))
        .collect();
    check_pages(client, pages, on_result).await
}

/// Vérifie des pages, données par (adresse, code).
async fn check_pages<F>(client: &Client, pages: Vec<(String, String)>, mut on_result: F) -> bool
where
    F: FnMut(&str, PageCheck),
{
    let resume_at = Mutex::new(Instant::now());
    let resume_at = &resume_at;
    let mut results = stream::iter(pages.into_iter().map(|(url, code)| async move {
        let page = check_one(client, &url, resume_at).await;
        (code, page)
    }))
    .buffer_unordered(CONCURRENCY);
    let mut failures = 0;
    while let Some((code, page)) = results.next().await {
        failures = if page.reached { 0 } else { failures + 1 };
        on_result(&code, page);
        if failures >= MAX_FAILURES {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_pages() {
        assert_eq!(classify(404, ""), Status::Ended);
        assert_eq!(classify(500, "Gagne le jeu de ton choix"), Status::Unknown);
        assert_eq!(
            classify(200, "<h1>Ce Giveaway est terminé</h1>"),
            Status::Ended
        );
        assert_eq!(
            classify(200, "<div>Gagne le jeu de ton choix</div>"),
            Status::Active
        );
        assert_eq!(
            classify(200, "<div class=\"participate-actions\"></div>"),
            Status::Active
        );
        assert_eq!(classify(200, "Win the game of your choice"), Status::Active);
        assert_eq!(classify(200, "<html>accueil</html>"), Status::Unknown);
    }

    #[test]
    fn reads_the_winners_of_a_page() {
        // Extrait réel d'une page de concours (raccourci).
        let body = r#"<script>window.giveaway = { isParticipating: false, participationId: 0,
            partnerPush: {"twitter":{"networkName":"twitter"}},
            winners: [{"nickname":"M8_SunSworD_","profile_url":"https:\/\/www.instant-gaming.com\/fr\/user\/gamer-33ecea","avatar_url":"https:\/\/gaming-cdn.com\/images\/avatars\/9507840-1793487886.jpg","level":"32.00","last_participation_date":"Il y a 10 jours","product":{"product_id":23617,"updated_at":1793261315,"url":"https:\/\/www.instant-gaming.com\/fr\/23617-acheter-phantom-blade-zero-digital-deluxe-edition-pc-steam\/"}},{"nickname":"Faerune [x]","profile_url":"https:\/\/www.instant-gaming.com\/fr\/user\/gamer-91bf31","product":null}],
            url: "x" };</script>"#;
        let winners = parse_winners(body);
        assert_eq!(winners.len(), 2);
        assert_eq!(winners[0].nickname, "M8_SunSworD_");
        assert_eq!(winners[0].profile.as_deref(), Some("gamer-33ecea"));
        assert_eq!(
            winners[0].product_url.as_deref(),
            Some("https://www.instant-gaming.com/fr/23617-acheter-phantom-blade-zero-digital-deluxe-edition-pc-steam/")
        );
        assert_eq!(winners[1].nickname, "Faerune [x]");
        assert!(winners[1].product_url.is_none());
        assert!(parse_winners("<html>pas de concours</html>").is_empty());
        assert!(parse_winners("window.giveaway = { winners: [] }").is_empty());
        assert!(parse_winners("window.giveaway = { winners: [{\"nickname\": ").is_empty());
        assert_eq!(
            profile_from_url("https://www.instant-gaming.com/de/user/Mich%C3%B6ko?x=1"),
            Some("Mich%C3%B6ko".into())
        );
    }

    #[test]
    fn builds_urls() {
        assert_eq!(
            giveaway_url("pl", "PIVI"),
            "https://www.instant-gaming.com/pl/giveaway/PIVI"
        );
    }

    /// Petit serveur HTTP local ; `reply(n)` donne la réponse à la n-ième demande (vide : le
    /// serveur ne répond pas).
    fn serve(reply: fn(usize) -> &'static str) -> (String, std::sync::Arc<Mutex<usize>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let count = std::sync::Arc::new(Mutex::new(0));
        let seen = count.clone();
        std::thread::spawn(move || {
            let mut silent = Vec::new();
            for mut socket in listener.incoming().flatten() {
                let _ = socket.read(&mut [0; 2048]);
                let n = {
                    let mut n = seen.lock().unwrap();
                    *n += 1;
                    *n
                };
                match reply(n) {
                    "" => silent.push(socket),
                    text => {
                        let _ = socket.write_all(text.as_bytes());
                    }
                }
            }
        });
        (base, count)
    }

    fn run(base: &str, pages: usize) -> (bool, Vec<PageCheck>) {
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(200))
            .build()
            .unwrap();
        let pages = (0..pages)
            .map(|i| (format!("{base}/{i}"), format!("C{i}")))
            .collect();
        let mut results = Vec::new();
        let finished = tauri::async_runtime::block_on(check_pages(&client, pages, |_, page| {
            results.push(page)
        }));
        (finished, results)
    }

    const OPEN: &str = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nWin the game of your choice";

    #[test]
    fn a_silent_site_stops_the_check_early() {
        let (base, _) = serve(|_| "");
        let start = std::time::Instant::now();
        let (finished, results) = run(&base, 250);
        assert!(!finished);
        assert_eq!(results.len(), MAX_FAILURES);
        assert!(results
            .iter()
            .all(|p| p.status == Status::Unknown && !p.reached));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_blocking_site_stops_the_check_early() {
        let (base, count) = serve(|_| "HTTP/1.1 403 Forbidden\r\nconnection: close\r\n\r\nnon");
        assert!(!run(&base, 100).0);
        assert!(*count.lock().unwrap() <= MAX_FAILURES + CONCURRENCY);
    }

    #[test]
    fn a_few_failures_do_not_stop_the_check() {
        // Une page sur deux en erreur : pas de panne générale.
        let (base, _) = serve(|n| {
            if n % 2 == 0 {
                "HTTP/1.1 500 Oops\r\nconnection: close\r\n\r\n"
            } else {
                OPEN
            }
        });
        let (finished, results) = run(&base, 40);
        assert!(finished);
        assert_eq!(results.len(), 40);
        assert_eq!(results.iter().filter(|p| p.reached).count(), 20);
    }

    #[test]
    fn everyone_waits_when_the_site_asks_to_slow_down() {
        let (base, _) = serve(|n| {
            if n <= 2 {
                "HTTP/1.1 429 Slow\r\nretry-after: 1\r\nconnection: close\r\n\r\n"
            } else {
                OPEN
            }
        });
        let start = std::time::Instant::now();
        let (finished, results) = run(&base, 6);
        assert!(finished && results.iter().all(|p| p.status == Status::Active));
        assert!(start.elapsed() >= Duration::from_secs(1));
        // Une attente trop longue compte comme un échec, sans bloquer l'interface.
        let (base, _) =
            serve(|_| "HTTP/1.1 429 Slow\r\nretry-after: 3600\r\nconnection: close\r\n\r\n");
        assert!(!run(&base, 50).0);
    }

    #[test]
    fn an_endless_page_is_refused() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let _ = socket.read(&mut [0; 2048]);
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n");
            while socket.write_all(&[b'a'; 65536]).is_ok() {}
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let text = tauri::async_runtime::block_on(crate::sources::fetch_text(&client, &url));
        assert_eq!(text, Err("source-too-big".to_string()));
    }
}
