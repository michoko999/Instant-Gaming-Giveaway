//! Stockage local en JSON, dans le dossier de données de l'application.
//! Chaque fichier est écrit de façon atomique (fichier temporaire, écriture sur le disque, puis
//! renommage). Un fichier illisible n'est jamais écrasé : une copie `.bak` est gardée à côté, et
//! ce qui manque est repris de la dernière sauvegarde (voir `backup.rs`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use chrono::{DateTime, Datelike, Local, TimeZone, Utc};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::model::*;

const SETTINGS_FILE: &str = "settings.json";
const GIVEAWAYS_FILE: &str = "giveaways.json";
const HISTORY_FILE: &str = "history.json";
const META_FILE: &str = "meta.json";
const ACCOUNTS_FILE: &str = "accounts.json";
/// Dossier des photos de profil, dans le dossier de données.
pub const AVATARS_DIR: &str = "avatars";
const MAX_HISTORY: usize = 20_000;
/// Concours suivis au plus : une source externe déréglée ne doit pas en ajouter sans fin.
const MAX_GIVEAWAYS: usize = 10_000;

/// Langue enregistrée dans les réglages, sans rien charger d'autre.
pub fn saved_language(dir: &Path) -> String {
    fs::read(dir.join(SETTINGS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(without_bom(&bytes)).ok())
        .and_then(|v| v.get("language")?.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub struct Store {
    dir: PathBuf,
    pub settings: Settings,
    pub giveaways: Vec<Giveaway>,
    pub history: Vec<HistoryEntry>,
    pub meta: Meta,
    pub accounts: Accounts,
    /// Fichiers abîmés trouvés au démarrage (une copie `.bak` a été gardée).
    pub damaged: Vec<String>,
    /// Photos de profil déjà converties en `data:` (identifiant du compte → image).
    avatar_cache: HashMap<String, Option<String>>,
}

impl Store {
    pub fn load(dir: &Path) -> Store {
        let mut damaged = Vec::new();
        let mut settings: Settings = read_json(&dir.join(SETTINGS_FILE), &mut damaged);
        settings.sanitize();
        let accounts_path = dir.join(ACCOUNTS_FILE);
        let first_run_with_accounts = !accounts_path.exists();
        let mut accounts: Accounts = read_json(&accounts_path, &mut damaged);
        if first_run_with_accounts {
            // Version à un seul compte : il devient le premier compte, avec son profil d'origine.
            if let Some(main) = accounts.get_mut(MAIN_ACCOUNT) {
                main.connected = settings.account_connected;
            }
        }
        accounts.sanitize();
        let mut store = Store {
            dir: dir.to_path_buf(),
            settings,
            giveaways: read_list(&dir.join(GIVEAWAYS_FILE), &mut damaged),
            history: read_list(&dir.join(HISTORY_FILE), &mut damaged),
            meta: read_json(&dir.join(META_FILE), &mut damaged),
            accounts,
            damaged,
            avatar_cache: HashMap::new(),
        };
        store.migrate_marks();
        store.complete_from_backup();
        // Un fichier récupéré est réécrit tout de suite : l'original est en `.bak`.
        let recovered = |name: &str| store.damaged.iter().any(|d| d == name);
        let [settings, giveaways, history, meta, accounts] = [
            SETTINGS_FILE,
            GIVEAWAYS_FILE,
            HISTORY_FILE,
            META_FILE,
            ACCOUNTS_FILE,
        ]
        .map(recovered);
        let repaired = store.repair_glued_codes();
        if settings {
            let _ = store.save_settings();
        }
        if repaired || giveaways {
            let _ = store.save_giveaways();
        }
        if repaired || history {
            let _ = store.save_history();
        }
        if meta {
            let _ = store.save_meta();
        }
        if first_run_with_accounts || accounts {
            let _ = store.save_accounts();
        }
        store
    }

    /// Listes abîmées : ajoute aux entrées encore lisibles celles de la dernière sauvegarde.
    fn complete_from_backup(&mut self) {
        let damaged = |name: &str| self.damaged.iter().any(|d| d == name);
        let (giveaways, history) = (damaged(GIVEAWAYS_FILE), damaged(HISTORY_FILE));
        if history {
            let key = |h: &HistoryEntry| {
                let code = h.code.to_ascii_uppercase();
                (code, h.at, h.account_id().to_string())
            };
            let mut seen: HashSet<_> = self.history.iter().map(key).collect();
            let saved: Vec<HistoryEntry> =
                from_backup(&self.dir.join(HISTORY_FILE)).unwrap_or_default();
            for entry in saved {
                // Un compte retiré depuis la sauvegarde ne revient pas.
                let known = self
                    .accounts
                    .list
                    .iter()
                    .any(|a| a.id == entry.account_id());
                if known && seen.insert(key(&entry)) {
                    self.history.push(entry);
                }
            }
            self.history.sort_by_key(|h| h.at);
        }
        if giveaways {
            let mut seen: HashSet<_> = self
                .giveaways
                .iter()
                .map(|g| g.code.to_ascii_uppercase())
                .collect();
            let saved: Vec<Giveaway> =
                from_backup(&self.dir.join(GIVEAWAYS_FILE)).unwrap_or_default();
            for giveaway in saved {
                if seen.insert(giveaway.code.to_ascii_uppercase()) {
                    self.giveaways.push(giveaway);
                }
            }
            self.migrate_marks();
            self.marks_from_history();
        }
    }

    /// Reprend de l'historique les participations plus récentes que la sauvegarde.
    fn marks_from_history(&mut self) {
        for h in std::mem::take(&mut self.history) {
            if h.outcome.done_for_month()
                && self.accounts.list.iter().any(|a| a.id == h.account_id())
            {
                let account = h.account_id().to_string();
                if let Some(g) = self.find_mut(&h.code) {
                    let mark = g.marks.entry(account).or_default();
                    if mark.participated_at.is_none_or(|at| at < h.at) {
                        mark.participated_at = Some(h.at);
                        mark.outcome = Some(h.outcome);
                    }
                }
            }
            self.history.push(h);
        }
    }

    /// Reprend les anciens champs « dernière participation » dans les marques du premier compte.
    fn migrate_marks(&mut self) {
        for g in &mut self.giveaways {
            if g.last_participation.is_some() || g.last_outcome.is_some() {
                g.marks.entry(MAIN_ACCOUNT.to_string()).or_insert(Mark {
                    participated_at: g.last_participation,
                    outcome: g.last_outcome,
                });
                g.last_participation = None;
                g.last_outcome = None;
            }
        }
    }

    /// Répare les codes abîmés par deux liens collés dans une liste (« retroraiderhttps ») :
    /// ils sont fusionnés avec le bon code, ou renommés s'il n'existe pas encore.
    /// Renvoie `true` si quelque chose a changé.
    fn repair_glued_codes(&mut self) -> bool {
        let broken: Vec<(String, String)> = self
            .giveaways
            .iter()
            .filter_map(|g| {
                crate::sources::glued_prefix(&g.code)
                    .map(|clean| (g.code.clone(), clean.to_string()))
            })
            .collect();
        if broken.is_empty() {
            return false;
        }
        for (bad, clean) in &broken {
            let Some(pos) = self.giveaways.iter().position(|g| &g.code == bad) else {
                continue;
            };
            let target = self
                .giveaways
                .iter()
                .position(|g| g.code.eq_ignore_ascii_case(clean));
            match target {
                Some(t) => {
                    let old = self.giveaways.remove(pos);
                    let t = if t > pos { t - 1 } else { t };
                    let good = &mut self.giveaways[t];
                    for (account, mark) in old.marks {
                        let keep = good
                            .marks
                            .get(&account)
                            .is_some_and(|m| m.participated_at >= mark.participated_at);
                        if !keep {
                            good.marks.insert(account, mark);
                        }
                    }
                    for s in old.sources {
                        if !good.sources.contains(&s) {
                            good.sources.push(s);
                        }
                    }
                    good.added_at = good.added_at.min(old.added_at);
                }
                None => self.giveaways[pos].code = clean.clone(),
            }
            let fixed = self
                .giveaways
                .iter()
                .find(|g| g.code.eq_ignore_ascii_case(clean))
                .map(|g| g.code.clone())
                .unwrap_or_else(|| clean.clone());
            for h in self.history.iter_mut().filter(|h| &h.code == bad) {
                h.code = fixed.clone();
            }
        }
        true
    }

    #[cfg(test)]
    pub fn in_memory() -> Store {
        Store {
            dir: std::env::temp_dir().join(format!("giveaway-ig-test-{}", std::process::id())),
            settings: Settings::default(),
            giveaways: Vec::new(),
            history: Vec::new(),
            meta: Meta::default(),
            accounts: Accounts::default(),
            damaged: Vec::new(),
            avatar_cache: HashMap::new(),
        }
    }

    pub fn save_settings(&self) -> io::Result<()> {
        write_json(&self.dir.join(SETTINGS_FILE), &self.settings)
    }

    pub fn save_giveaways(&self) -> io::Result<()> {
        write_json(&self.dir.join(GIVEAWAYS_FILE), &self.giveaways)
    }

    pub fn save_history(&self) -> io::Result<()> {
        write_json(&self.dir.join(HISTORY_FILE), &self.history)
    }

    pub fn save_meta(&self) -> io::Result<()> {
        write_json(&self.dir.join(META_FILE), &self.meta)
    }

    pub fn save_accounts(&self) -> io::Result<()> {
        write_json(&self.dir.join(ACCOUNTS_FILE), &self.accounts)
    }

    pub fn active_account(&self) -> String {
        self.accounts.active().id.clone()
    }

    /// Oublie la photo de profil en mémoire (elle vient de changer).
    pub fn forget_avatar(&mut self, id: &str) {
        self.avatar_cache.remove(id);
    }

    /// Photo de profil du compte, en `data:` pour l'interface.
    fn avatar_data(&mut self, account: &Account) -> Option<String> {
        if let Some(cached) = self.avatar_cache.get(&account.id) {
            return cached.clone();
        }
        let data = account.avatar_file.as_ref().and_then(|file| {
            let bytes = fs::read(self.dir.join(AVATARS_DIR).join(file)).ok()?;
            Some(format!(
                "data:{};base64,{}",
                image_mime(file),
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ))
        });
        self.avatar_cache.insert(account.id.clone(), data.clone());
        data
    }

    pub fn account_views(&mut self, now: DateTime<Utc>) -> Vec<AccountView> {
        let active = self.accounts.active().id.clone();
        let list = self.accounts.list.clone();
        list.iter()
            .map(|a| AccountView {
                id: a.id.clone(),
                name: a.name.clone(),
                avatar: self.avatar_data(a),
                profile_url: a.profile.as_ref().map(|p| {
                    format!(
                        "https://www.instant-gaming.com/{}/user/{}",
                        self.settings.language, p
                    )
                }),
                connected: a.connected,
                active: a.id == active,
                done_this_month: self.done_count(&a.id, now),
                queue: self.session_queue_for(&a.id, now).len(),
            })
            .collect()
    }

    /// Voir `Account::entries_since`.
    fn entries_since(&self, account: &str) -> Option<DateTime<Utc>> {
        let account = self.accounts.list.iter().find(|a| a.id == account)?;
        account.entries_since
    }

    /// Concours différents faits ce mois-ci par un compte.
    fn done_count(&self, account: &str, now: DateTime<Utc>) -> usize {
        let since = self.entries_since(account);
        self.history
            .iter()
            .filter(|h| h.account_id() == account && since.is_none_or(|since| h.at >= since))
            .filter(|h| counts_for_month(h.outcome, h.at, now))
            .map(|h| h.code.to_ascii_uppercase())
            .collect::<HashSet<_>>()
            .len()
    }

    /// Supprime tout ce qui concerne un compte (marques, historique et gains).
    pub fn forget_account_data(&mut self, account: &str) {
        self.history.retain(|h| h.account_id() != account);
        self.meta.wins.retain(|w| w.account != account);
        for g in &mut self.giveaways {
            g.marks.remove(account);
        }
        self.avatar_cache.remove(account);
    }

    /// Concours vus par le compte actif.
    pub fn giveaway_views(&self) -> Vec<GiveawayView> {
        let active = self.accounts.active().id.clone();
        self.giveaways
            .iter()
            .map(|g| {
                let mark = g.marks.get(&active);
                GiveawayView {
                    code: g.code.clone(),
                    status: g.status,
                    checked_at: g.checked_at,
                    last_participation: mark.and_then(|m| m.participated_at),
                    last_outcome: mark.and_then(|m| m.outcome),
                    sources: g.sources.clone(),
                    added_at: g.added_at,
                    ignored: g.ignored,
                }
            })
            .collect()
    }

    /// Historique du compte actif, du plus récent au plus ancien.
    pub fn active_history(&self, limit: usize) -> Vec<HistoryEntry> {
        let active = self.accounts.active().id.clone();
        self.history
            .iter()
            .rev()
            .filter(|h| h.account_id() == active)
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn find_mut(&mut self, code: &str) -> Option<&mut Giveaway> {
        self.giveaways
            .iter_mut()
            .find(|g| g.code.eq_ignore_ascii_case(code))
    }

    /// Ajoute les codes inconnus. Renvoie le nombre de nouveaux concours.
    pub fn merge_codes(&mut self, codes: &[(String, String)], now: DateTime<Utc>) -> usize {
        let mut index: HashMap<String, usize> = self
            .giveaways
            .iter()
            .enumerate()
            .map(|(i, g)| (g.code.to_ascii_uppercase(), i))
            .collect();
        let mut added = 0;
        for (code, source) in codes {
            let key = code.to_ascii_uppercase();
            match index.get(&key) {
                Some(&i) => {
                    let g = &mut self.giveaways[i];
                    if !g.sources.contains(source) {
                        g.sources.push(source.clone());
                    }
                }
                None if self.giveaways.len() >= MAX_GIVEAWAYS => {}
                None => {
                    self.giveaways.push(Giveaway {
                        code: code.clone(),
                        status: Status::Unknown,
                        checked_at: None,
                        last_participation: None,
                        last_outcome: None,
                        marks: Default::default(),
                        sources: vec![source.clone()],
                        added_at: now,
                        ignored: false,
                    });
                    index.insert(key, self.giveaways.len() - 1);
                    added += 1;
                }
            }
        }
        added
    }

    /// Marque comme terminés les concours signalés morts par une source, seulement s'ils n'ont
    /// jamais été vérifiés : ce que l'application a constaté elle-même passe avant la liste
    /// (un concours revenu à la vie reste actif).
    pub fn mark_ended(&mut self, codes: &[String], now: DateTime<Utc>) -> usize {
        let dead: BTreeSet<String> = codes.iter().map(|c| c.to_ascii_uppercase()).collect();
        let mut changed = 0;
        for g in &mut self.giveaways {
            if g.status == Status::Unknown && dead.contains(&g.code.to_ascii_uppercase()) {
                g.status = Status::Ended;
                g.checked_at = Some(now);
                changed += 1;
            }
        }
        changed
    }

    pub fn set_status(&mut self, code: &str, status: Status, now: DateTime<Utc>) {
        if let Some(g) = self.find_mut(code) {
            g.status = status;
            g.checked_at = Some(now);
        }
    }

    /// Le compte a déjà participé à ce concours pendant le mois civil en cours.
    /// `since` : date à partir de laquelle ses participations comptent (voir `entries_since`).
    fn done_this_month(
        g: &Giveaway,
        account: &str,
        since: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> bool {
        match g.marks.get(account) {
            Some(Mark {
                participated_at: Some(at),
                outcome: Some(outcome),
            }) => counts_for_month(*outcome, *at, now) && since.is_none_or(|since| *at >= since),
            _ => false,
        }
    }

    /// Codes à traiter lors d'une session du compte actif.
    pub fn session_queue(&self, now: DateTime<Utc>) -> Vec<String> {
        let account = self.accounts.active().id.clone();
        self.session_queue_for(&account, now)
    }

    /// Codes à traiter lors d'une session d'un compte donné : dans l'ordre de la liste, puis ceux
    /// qui ont échoué la dernière fois, puis ceux déjà faits ce mois-ci (s'ils sont gardés).
    /// Sans cela, quelques pages en erreur en tête de liste arrêteraient chaque session au même
    /// endroit, et la limite par session reprendrait toujours les mêmes concours.
    pub fn session_queue_for(&self, account: &str, now: DateTime<Utc>) -> Vec<String> {
        let since = self.entries_since(account);
        let mut queue: Vec<(u8, &Giveaway)> = self
            .giveaways
            .iter()
            .filter(|g| g.status == Status::Active && !g.ignored)
            .map(|g| {
                let last = g.marks.get(account).and_then(|m| m.outcome);
                let rank = if Self::done_this_month(g, account, since, now) {
                    2
                } else if matches!(last, Some(Outcome::Error | Outcome::Captcha)) {
                    1
                } else {
                    0
                };
                (rank, g)
            })
            .filter(|(rank, _)| !(self.settings.skip_done_this_month && *rank == 2))
            .collect();
        queue.sort_by_key(|(rank, _)| *rank);
        queue.into_iter().map(|(_, g)| g.code.clone()).collect()
    }

    pub fn counts(&self, now: DateTime<Utc>) -> Counts {
        let mut c = Counts {
            total: self.giveaways.len(),
            ..Counts::default()
        };
        for g in &self.giveaways {
            match g.status {
                Status::Active => c.active += 1,
                Status::Ended => c.ended += 1,
                Status::Unknown => c.unknown += 1,
            }
            if g.ignored {
                c.ignored += 1;
            }
        }
        c.queue = self.session_queue(now).len();
        if let Some(seen) = self.meta.giveaways_seen_at {
            c.fresh = self
                .giveaways
                .iter()
                .filter(|g| g.status == Status::Active && !g.ignored && g.added_at > seen)
                .count();
        }
        c
    }

    /// Repère les comptes de l'application parmi les gagnants d'un concours.
    /// Renvoie les gains qui n'étaient pas encore connus.
    pub fn record_wins(
        &mut self,
        code: &str,
        winners: &[crate::checker::Winner],
        now: DateTime<Utc>,
    ) -> Vec<Win> {
        // Le gagnant choisit son jeu : juste après le tirage, `product` est vide, puis il
        // indique le jeu choisi. Un gain déjà connu est alors complété, pas compté deux fois.
        let mut found = Vec::new();
        for account in &self.accounts.list {
            for w in winners.iter().filter(|w| winner_is(account, w)) {
                let same = |x: &Win| x.account == account.id && x.code.eq_ignore_ascii_case(code);
                if self
                    .meta
                    .wins
                    .iter()
                    .chain(found.iter())
                    .any(|x| same(x) && same_product(&x.product_url, &w.product_url))
                {
                    continue;
                }
                if w.product_url.is_some() {
                    if let Some(open) = self
                        .meta
                        .wins
                        .iter_mut()
                        .find(|x| same(x) && x.product_url.is_none())
                    {
                        open.product = w.product_url.as_deref().and_then(product_name);
                        open.product_url = w.product_url.clone();
                        continue;
                    }
                }
                found.push(Win {
                    account: account.id.clone(),
                    code: code.to_string(),
                    product: w.product_url.as_deref().and_then(product_name),
                    product_url: w.product_url.clone(),
                    detected_at: now,
                    seen: false,
                });
            }
        }
        self.meta.wins.extend(found.iter().cloned());
        found
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        account: &str,
        code: &str,
        outcome: Outcome,
        mode: SessionMode,
        message: Option<String>,
        now: DateTime<Utc>,
    ) {
        self.history.push(HistoryEntry {
            code: code.to_string(),
            at: now,
            outcome,
            mode,
            message,
            account: Some(account.to_string()),
        });
        if self.history.len() > MAX_HISTORY {
            let excess = self.history.len() - MAX_HISTORY;
            self.history.drain(0..excess);
        }
        let since = self.entries_since(account);
        if let Some(g) = self.find_mut(code) {
            if outcome == Outcome::Ended {
                g.status = Status::Ended;
                g.checked_at = Some(now);
                return;
            }
            // Une participation réussie ce mois-ci n'est jamais effacée par une erreur ou par
            // une page simplement rouverte.
            let already_done = Self::done_this_month(g, account, since, now);
            let mark = g.marks.entry(account.to_string()).or_default();
            match outcome {
                Outcome::Opened if already_done => {}
                Outcome::Participated | Outcome::Already | Outcome::Opened => {
                    mark.participated_at = Some(now);
                    mark.outcome = Some(outcome);
                    if outcome != Outcome::Opened {
                        g.status = Status::Active;
                    }
                }
                Outcome::Captcha | Outcome::Error | Outcome::Login => {
                    if !already_done {
                        mark.outcome = Some(outcome);
                    }
                }
                Outcome::Ended | Outcome::Skipped => {}
            }
        }
    }

    /// Statistiques du compte actif.
    pub fn stats(&self, now: DateTime<Utc>) -> Stats {
        let mut stats = Stats::default();
        let months = last_months(now, 12);
        let mut monthly = vec![0usize; months.len()];
        let active = self.accounts.active().id.clone();
        for h in self.history.iter().filter(|h| h.account_id() == active) {
            if h.outcome.counts_as_participation() {
                stats.total_participations += 1;
                if same_month(h.at, now) {
                    stats.this_month += 1;
                }
                let local = h.at.with_timezone(&Local);
                if let Some(i) = months
                    .iter()
                    .position(|&m| m == (local.year(), local.month()))
                {
                    monthly[i] += 1;
                }
            }
        }
        stats.done_this_month = self.done_count(&active, now);
        stats.monthly = months
            .iter()
            .zip(monthly)
            .map(|(&(year, month), count)| MonthCount {
                month: format!("{year:04}-{month:02}"),
                count,
            })
            .collect();
        stats
    }
}

/// Les `n` derniers mois civils (heure locale), du plus ancien au mois en cours.
fn last_months(now: DateTime<Utc>, n: u32) -> Vec<(i32, u32)> {
    let local = now.with_timezone(&Local);
    let current = local.year() * 12 + local.month0() as i32;
    (0..n as i32)
        .rev()
        .map(|back| {
            let index = current - back;
            (index.div_euclid(12), index.rem_euclid(12) as u32 + 1)
        })
        .collect()
}

/// Le gagnant est-il ce compte ? Par l'identifiant de profil s'il est connu, sinon par le pseudo.
fn winner_is(account: &Account, winner: &crate::checker::Winner) -> bool {
    match (&account.profile, &winner.profile) {
        (Some(mine), Some(theirs)) => mine.eq_ignore_ascii_case(theirs),
        (Some(_), None) | (None, _) => account
            .name
            .as_deref()
            .map(|name| !name.is_empty() && name.eq_ignore_ascii_case(&winner.nickname))
            .unwrap_or(false),
    }
}

/// Même jeu ? L'adresse change avec la langue (`…/fr/20755-acheter-…`, `…/en/20755-buy-…`), pas
/// son numéro.
fn same_product(a: &Option<String>, b: &Option<String>) -> bool {
    fn id(url: &Option<String>) -> Option<&str> {
        let slug = url.as_deref()?.trim_end_matches('/').rsplit('/').next()?;
        slug.split('-')
            .next()
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }
    a == b || (id(a).is_some() && id(a) == id(b))
}

/// Nom lisible d'un jeu à partir de l'adresse de sa page :
/// `…/fr/23617-acheter-phantom-blade-zero-digital-deluxe-edition-pc-steam/` → « Phantom Blade Zero Digital Deluxe Edition ».
pub fn product_name(url: &str) -> Option<String> {
    const VERBS: [&str; 8] = [
        "acheter",
        "buy",
        "comprar",
        "kaufen",
        "comprare",
        "acquistare",
        "kup",
        "kupic",
    ];
    const PLATFORMS: [&str; 16] = [
        "pc",
        "mac",
        "steam",
        "epic",
        "gog",
        "origin",
        "ea",
        "ubisoft",
        "connect",
        "rockstar",
        "xbox",
        "playstation",
        "ps4",
        "ps5",
        "switch",
        "eshop",
    ];
    let slug = url.trim_end_matches('/').rsplit('/').next()?;
    let mut words: Vec<&str> = slug.split('-').filter(|w| !w.is_empty()).collect();
    if words
        .first()
        .map(|w| w.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(false)
    {
        words.remove(0);
    }
    if words.first().map(|w| VERBS.contains(w)).unwrap_or(false) {
        words.remove(0);
    }
    while words.len() > 1 && words.last().map(|w| PLATFORMS.contains(w)).unwrap_or(false) {
        words.pop();
    }
    if words.is_empty() {
        return None;
    }
    let name = words
        .iter()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    Some(name)
}

fn image_mime(file: &str) -> &'static str {
    match file
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/jpeg",
    }
}

/// Deux dates tombent-elles dans le même mois civil (heure locale) ?
pub fn same_month(a: DateTime<Utc>, b: DateTime<Utc>) -> bool {
    let (a, b) = (a.with_timezone(&Local), b.with_timezone(&Local));
    a.year() == b.year() && a.month() == b.month()
}

/// Résultat noté à `at` : le concours est fait pour tout le mois de `now`.
fn counts_for_month(outcome: Outcome, at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    outcome.done_for_month() && same_month(at, now) && !needs_second_look(outcome, at, now, &Local)
}

/// Début de mois pendant lequel un « déjà inscrit » peut encore parler du mois précédent.
const MONTH_START_DAYS: u32 = 2;

/// On ne sait pas à quelle heure Instant Gaming remet les participations à zéro. Un résultat noté
/// tout au début du mois peut donc concerner le mois précédent : le concours est revérifié une
/// fois, à partir du 3, au lieu d'être passé pendant tout le mois. S'il était bien fait, le site
/// répond « déjà inscrit » et il n'est plus reproposé.
fn needs_second_look<Tz: TimeZone>(
    outcome: Outcome,
    at: DateTime<Utc>,
    now: DateTime<Utc>,
    zone: &Tz,
) -> bool {
    let local = at.with_timezone(zone);
    let doubtful = match outcome {
        Outcome::Already => true,
        // Participation faite ici : douteuse seulement si, ailleurs, le mois n'avait pas commencé.
        _ => at.month() != local.month(),
    };
    doubtful && local.day() <= MONTH_START_DAYS && now.with_timezone(zone).day() > MONTH_START_DAYS
}

/// Contenu d'un fichier de données ; `None` s'il n'existe pas encore.
/// Sous Windows, un antivirus ou une synchronisation peut le bloquer un instant : on réessaie.
fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut attempt = 0;
    loop {
        match fs::read(path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if attempt == 9 => return Err(e),
            Err(_) => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Garde une copie d'un fichier abîmé (`history.json.bak`, puis `history.json.bak2`…), sans
/// écraser les copies précédentes, et note son nom pour prévenir l'utilisateur.
fn set_aside(path: &Path, damaged: &mut Vec<String>) {
    let copy = (1..)
        .map(|n| match n {
            1 => path.with_extension("json.bak"),
            n => path.with_extension(format!("json.bak{n}")),
        })
        .find(|p| !p.exists());
    if let Some(copy) = copy {
        if fs::rename(path, &copy).is_err() {
            let _ = fs::copy(path, &copy);
        }
    }
    if let Some(name) = path.file_name() {
        damaged.push(name.to_string_lossy().into_owned());
    }
}

/// Le Bloc-notes de Windows peut ajouter une marque invisible en tête de fichier.
fn without_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

fn read_json<T: DeserializeOwned + Default>(path: &Path, damaged: &mut Vec<String>) -> T {
    let parsed = match read_file(path) {
        Ok(None) => return T::default(),
        Ok(Some(bytes)) => serde_json::from_slice(without_bom(&bytes)).ok(),
        Err(_) => None,
    };
    parsed.unwrap_or_else(|| {
        set_aside(path, damaged);
        from_backup(path).unwrap_or_default()
    })
}

/// Le même fichier dans la sauvegarde la plus récente où il est lisible.
fn from_backup<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let name = path.file_name()?.to_str()?;
    crate::backup::copies(path.parent()?, name)
        .find_map(|bytes| serde_json::from_slice(without_bom(&bytes)).ok())
}

/// Lit une liste. Si le fichier est abîmé, les entrées encore lisibles sont gardées.
fn read_list<T: DeserializeOwned>(path: &Path, damaged: &mut Vec<String>) -> Vec<T> {
    let bytes = match read_file(path) {
        Ok(None) => return Vec::new(),
        Ok(Some(bytes)) => bytes,
        Err(_) => {
            set_aside(path, damaged);
            return Vec::new();
        }
    };
    let bytes = without_bom(&bytes);
    serde_json::from_slice(bytes).unwrap_or_else(|_| {
        set_aside(path, damaged);
        readable_entries(bytes)
    })
}

/// Entrées lisibles d'un tableau JSON abîmé : une entrée inconnue (écrite par une version plus
/// récente) est passée, et la lecture s'arrête à l'endroit où le fichier est coupé.
fn readable_entries<T: DeserializeOwned>(bytes: &[u8]) -> Vec<T> {
    let mut entries = Vec::new();
    let mut rest = bytes.trim_ascii_start();
    while let [b'[' | b',', tail @ ..] = rest {
        let mut values =
            serde_json::Deserializer::from_slice(tail).into_iter::<serde_json::Value>();
        let Some(Ok(value)) = values.next() else {
            break;
        };
        rest = tail[values.byte_offset()..].trim_ascii_start();
        entries.extend(serde_json::from_value(value).ok());
    }
    entries
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    let mut file = fs::File::create(&tmp)?;
    file.write_all(&data)?;
    // Sans cela, une coupure de courant juste après le renommage peut laisser un fichier vide.
    file.sync_all()?;
    drop(file);
    // Sous Windows, le renommage échoue si un antivirus lit le fichier à ce moment-là.
    let mut attempt = 0;
    loop {
        match fs::rename(&tmp, path) {
            Err(_) if attempt < 4 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// Échappe un champ CSV (guillemets si nécessaire).
pub fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r', ';']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn merge_deduplicates_case_insensitively() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        let added = store.merge_codes(
            &[
                ("TOMBIE".into(), "a".into()),
                ("tombie".into(), "b".into()),
                ("PIVI".into(), "a".into()),
            ],
            now,
        );
        assert_eq!(added, 2);
        assert_eq!(store.giveaways.len(), 2);
        assert_eq!(
            store.giveaways[0].sources,
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn dead_list_never_overrides_a_checked_status() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        store.merge_codes(
            &[("REVIVED".into(), "a".into()), ("NEW".into(), "a".into())],
            now,
        );
        store.set_status("REVIVED", Status::Active, now);
        let changed = store.mark_ended(&["revived".into(), "new".into()], now);
        assert_eq!(changed, 1);
        assert_eq!(store.giveaways[0].status, Status::Active);
        assert_eq!(store.giveaways[1].status, Status::Ended);
    }

    #[test]
    fn queue_skips_ignored_ended_and_done_this_month() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        store.merge_codes(
            &[
                ("A".into(), "s".into()),
                ("B".into(), "s".into()),
                ("C".into(), "s".into()),
                ("D".into(), "s".into()),
            ],
            now,
        );
        for code in ["A", "B", "C", "D"] {
            store.set_status(code, Status::Active, now);
        }
        store.set_status("B", Status::Ended, now);
        store.find_mut("C").unwrap().ignored = true;
        store.record(
            MAIN_ACCOUNT,
            "D",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            now,
        );
        assert_eq!(store.session_queue(now), vec!["A".to_string()]);
        store.settings.skip_done_this_month = false;
        assert_eq!(
            store.session_queue(now),
            vec!["A".to_string(), "D".to_string()]
        );
    }

    #[test]
    fn participation_from_last_month_is_queued_again() {
        let mut store = Store::in_memory();
        let now = Local
            .with_ymd_and_hms(2026, 11, 11, 20, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let last_month = Local
            .with_ymd_and_hms(2026, 10, 28, 20, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        store.merge_codes(&[("A".into(), "s".into())], last_month);
        store.set_status("A", Status::Active, last_month);
        store.record(
            MAIN_ACCOUNT,
            "A",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            last_month,
        );
        assert_eq!(store.session_queue(now), vec!["A".to_string()]);
        assert!(store.session_queue(last_month).is_empty());
    }

    #[test]
    fn opened_page_is_not_counted_as_done() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        store.merge_codes(&[("A".into(), "s".into())], now);
        store.set_status("A", Status::Active, now);
        store.record(
            MAIN_ACCOUNT,
            "A",
            Outcome::Opened,
            SessionMode::Manual,
            None,
            now,
        );
        assert_eq!(store.session_queue(now), vec!["A".to_string()]);
    }

    #[test]
    fn error_does_not_erase_a_success_this_month() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        store.merge_codes(&[("A".into(), "s".into())], now);
        store.set_status("A", Status::Active, now);
        store.record(
            MAIN_ACCOUNT,
            "A",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            now,
        );
        store.record(
            MAIN_ACCOUNT,
            "A",
            Outcome::Error,
            SessionMode::Auto,
            None,
            now,
        );
        assert!(store.session_queue(now).is_empty());
    }

    #[test]
    fn monthly_stats() {
        let mut store = Store::in_memory();
        let now = Local
            .with_ymd_and_hms(2026, 11, 11, 20, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let last_month = Local
            .with_ymd_and_hms(2026, 10, 2, 20, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        store.record(
            MAIN_ACCOUNT,
            "A",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            now,
        );
        store.record(
            MAIN_ACCOUNT,
            "B",
            Outcome::Already,
            SessionMode::Auto,
            None,
            now,
        );
        store.record(
            MAIN_ACCOUNT,
            "C",
            Outcome::Opened,
            SessionMode::Manual,
            None,
            now,
        );
        store.record(
            MAIN_ACCOUNT,
            "D",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            last_month,
        );
        let stats = store.stats(now);
        assert_eq!(stats.total_participations, 3);
        assert_eq!(stats.this_month, 2);
        assert_eq!(stats.done_this_month, 2);
        assert_eq!(stats.monthly.len(), 12);
        assert_eq!(
            stats.monthly[11],
            MonthCount {
                month: "2026-11".into(),
                count: 2
            }
        );
        assert_eq!(
            stats.monthly[10],
            MonthCount {
                month: "2026-10".into(),
                count: 1
            }
        );
        assert_eq!(stats.monthly[0].month, "2025-12");
    }

    #[test]
    fn each_account_has_its_own_month() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        store.accounts.list.push(Account::new("second", now));
        store.merge_codes(&[("A".into(), "s".into()), ("B".into(), "s".into())], now);
        store.set_status("A", Status::Active, now);
        store.set_status("B", Status::Active, now);
        store.record(
            MAIN_ACCOUNT,
            "A",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            now,
        );
        assert_eq!(store.session_queue(now), vec!["B".to_string()]);
        assert_eq!(store.stats(now).done_this_month, 1);

        store.accounts.active = "second".into();
        assert_eq!(
            store.session_queue(now),
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(store.stats(now).done_this_month, 0);
        assert!(store.active_history(10).is_empty());
        assert!(store
            .giveaway_views()
            .iter()
            .all(|g| g.last_participation.is_none()));
        store.record(
            "second",
            "B",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            now,
        );

        let views = store.account_views(now);
        assert_eq!(
            views.iter().map(|v| v.done_this_month).collect::<Vec<_>>(),
            vec![1, 1]
        );
        assert!(views[1].active && !views[0].active);

        store.forget_account_data("second");
        assert_eq!(
            store.session_queue(now),
            vec!["A".to_string(), "B".to_string()]
        );
        store.accounts.active = MAIN_ACCOUNT.into();
        assert_eq!(store.session_queue(now), vec!["B".to_string()]);
    }

    #[test]
    fn single_account_data_moves_to_the_first_account() {
        let dir = std::env::temp_dir().join(format!("giveaway-ig-migrate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(SETTINGS_FILE), r#"{"accountConnected":true}"#).unwrap();
        fs::write(
            dir.join(GIVEAWAYS_FILE),
            r#"[{"code":"A","status":"active","lastParticipation":"2026-11-02T10:00:00Z","lastOutcome":"participated","addedAt":"2026-11-01T10:00:00Z"}]"#,
        )
        .unwrap();
        fs::write(
            dir.join(HISTORY_FILE),
            r#"[{"code":"A","at":"2026-11-02T10:00:00Z","outcome":"participated","mode":"auto"}]"#,
        )
        .unwrap();
        let store = Store::load(&dir);
        assert!(store.accounts.active().connected);
        assert_eq!(store.accounts.active().id, MAIN_ACCOUNT);
        assert_eq!(
            store.giveaways[0].marks[MAIN_ACCOUNT].outcome,
            Some(Outcome::Participated)
        );
        assert_eq!(store.active_history(5).len(), 1);
        assert!(dir.join(ACCOUNTS_FILE).exists());
        // Les anciens champs ne sont plus écrits.
        store.save_giveaways().unwrap();
        let saved = fs::read_to_string(dir.join(GIVEAWAYS_FILE)).unwrap();
        assert!(!saved.contains("lastParticipation") && saved.contains("marks"));
        let settings = fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(settings.contains("accountConnected"));
        store.save_settings().unwrap();
        let settings = fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(!settings.contains("accountConnected"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_our_accounts_among_winners() {
        use crate::checker::Winner;
        let mut store = Store::in_memory();
        let now = Utc::now();
        {
            let main = store.accounts.get_mut(MAIN_ACCOUNT).unwrap();
            main.profile = Some("gamer-33ecea".into());
            main.name = Some("Michoko".into());
        }
        let mut second = Account::new("second", now);
        second.name = Some("Faerune".into());
        store.accounts.list.push(second);
        store.accounts.list.push(Account::new("unknown", now));
        let winners = vec![
            Winner {
                nickname: "Someone".into(),
                profile: Some("GAMER-33ECEA".into()),
                product_url: Some("https://www.instant-gaming.com/fr/23617-acheter-phantom-blade-zero-digital-deluxe-edition-pc-steam/".into()),
            },
            Winner { nickname: "faerune".into(), profile: Some("gamer-91bf31".into()), product_url: None },
            Winner { nickname: "Michoko".into(), profile: Some("someone-else".into()), product_url: None },
        ];
        let wins = store.record_wins("SUPREMELEADER", &winners, now);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].account, MAIN_ACCOUNT);
        assert_eq!(
            wins[0].product.as_deref(),
            Some("Phantom Blade Zero Digital Deluxe Edition")
        );
        assert_eq!(wins[1].account, "second");
        // Déjà connus : rien de nouveau.
        assert!(store.record_wins("supremeleader", &winners, now).is_empty());
        assert_eq!(store.meta.wins.len(), 2);

        // Faerune choisit son jeu : le gain existant est complété, sans nouvelle alerte.
        let chosen =
            "https://www.instant-gaming.com/fr/20755-acheter-assetto-corsa-rally-pc-steam/";
        let later = vec![Winner {
            nickname: "faerune".into(),
            profile: Some("gamer-91bf31".into()),
            product_url: Some(chosen.into()),
        }];
        assert!(store.record_wins("SUPREMELEADER", &later, now).is_empty());
        assert_eq!(store.meta.wins.len(), 2);
        let faerune = store
            .meta
            .wins
            .iter()
            .find(|w| w.account == "second")
            .unwrap();
        assert_eq!(faerune.product.as_deref(), Some("Assetto Corsa Rally"));

        // Un mois plus tard, Faerune regagne (jeu pas encore choisi) : c'est un nouveau gain.
        let again = vec![
            later[0].clone(),
            Winner {
                nickname: "faerune".into(),
                profile: Some("gamer-91bf31".into()),
                product_url: None,
            },
        ];
        assert_eq!(store.record_wins("SUPREMELEADER", &again, now).len(), 1);
        assert_eq!(store.meta.wins.len(), 3);
    }

    #[test]
    fn readable_game_names() {
        assert_eq!(
            product_name(
                "https://www.instant-gaming.com/en/15628-buy-the-blood-of-dawnwalker-pc-steam/"
            )
            .as_deref(),
            Some("The Blood Of Dawnwalker")
        );
        assert_eq!(
            product_name(
                "https://www.instant-gaming.com/de/9-kaufen-elden-ring-xbox-series-x-s-xbox-one/"
            )
            .as_deref(),
            Some("Elden Ring Xbox Series X S Xbox One")
        );
        assert_eq!(
            product_name("https://www.instant-gaming.com/fr/1-acheter-pc/").as_deref(),
            Some("Pc")
        );
        assert_eq!(
            product_name("https://www.instant-gaming.com/fr/"),
            Some("Fr".into())
        );
    }

    #[test]
    fn new_giveaways_since_last_visit() {
        let mut store = Store::in_memory();
        let earlier = Utc::now() - chrono::Duration::days(2);
        let now = Utc::now();
        store.merge_codes(&[("OLD".into(), "s".into())], earlier);
        store.merge_codes(&[("NEW".into(), "s".into())], now);
        store.set_status("OLD", Status::Active, now);
        store.set_status("NEW", Status::Active, now);
        assert_eq!(store.counts(now).fresh, 0);
        store.meta.giveaways_seen_at = Some(earlier + chrono::Duration::hours(1));
        assert_eq!(store.counts(now).fresh, 1);
    }

    #[test]
    fn repairs_codes_glued_to_the_next_link() {
        let mut store = Store::in_memory();
        let earlier = Utc::now() - chrono::Duration::days(40);
        let now = Utc::now();
        store.merge_codes(
            &[
                ("retroraiderhttps".into(), "a".into()),
                ("HIGHSTYLEDhttps".into(), "a".into()),
                ("HIGHSTYLED".into(), "b".into()),
            ],
            earlier,
        );
        store.record(
            MAIN_ACCOUNT,
            "HIGHSTYLEDhttps",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            now,
        );
        store.record(
            MAIN_ACCOUNT,
            "retroraiderhttps",
            Outcome::Participated,
            SessionMode::Auto,
            None,
            now,
        );
        assert!(store.repair_glued_codes());
        let mut codes: Vec<&str> = store.giveaways.iter().map(|g| g.code.as_str()).collect();
        codes.sort_unstable();
        assert_eq!(codes, vec!["HIGHSTYLED", "retroraider"]);
        let merged = store
            .giveaways
            .iter()
            .find(|g| g.code == "HIGHSTYLED")
            .unwrap();
        assert_eq!(merged.sources, vec!["b".to_string(), "a".to_string()]);
        assert!(merged.marks[MAIN_ACCOUNT].participated_at.is_some());
        assert!(store.history.iter().all(|h| !h.code.ends_with("https")));
        assert!(!store.repair_glued_codes());
    }

    #[test]
    fn damaged_files_are_set_aside_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("giveaway-ig-damaged-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Texte qui n'est pas de l'UTF-8 : illisible, mais gardé de côté.
        let damaged = b"[{\"code\":\"\xff\xfe\"}]".to_vec();
        fs::write(dir.join(HISTORY_FILE), &damaged).unwrap();
        let store = Store::load(&dir);
        assert!(store.history.is_empty());
        store.save_history().unwrap();
        assert_eq!(fs::read(dir.join("history.json.bak")).unwrap(), damaged);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn winner_with_an_accented_profile_is_recognised() {
        let mut store = Store::in_memory();
        store.accounts.get_mut(MAIN_ACCOUNT).unwrap().profile = Some("Michöko-99".into());
        let winners = crate::checker::parse_winners(
            r#"window.giveaway = { winners: [{"nickname":"x","profile_url":"https:\/\/www.instant-gaming.com\/fr\/user\/Mich%C3%B6ko-99"}] }"#,
        );
        assert_eq!(store.record_wins("A", &winners, Utc::now()).len(), 1);
    }

    #[test]
    fn last_months_cross_the_year() {
        let january = Local
            .with_ymd_and_hms(2027, 1, 15, 12, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let months = last_months(january, 3);
        assert_eq!(months, vec![(2026, 11), (2026, 12), (2027, 1)]);
    }

    #[test]
    fn csv_escaping() {
        assert_eq!(csv_field("abc"), "abc");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("giveaway-ig-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const ENTRY: &str =
        r#"{"code":"A","at":"2026-11-02T10:00:00Z","outcome":"participated","mode":"auto"}"#;

    #[test]
    fn a_damaged_file_is_never_overwritten() {
        let dir = temp("damaged");
        let path = dir.join(HISTORY_FILE);
        // Octets invalides (pas de l'UTF-8), puis un autre fichier abîmé : deux copies.
        let mut invalid = format!("[{ENTRY}]").into_bytes();
        invalid[10] = 0xff;
        fs::write(&path, &invalid).unwrap();
        let store = Store::load(&dir);
        assert_eq!(store.damaged, vec![HISTORY_FILE.to_string()]);
        store.save_history().unwrap();
        fs::write(&path, b"[second").unwrap();
        Store::load(&dir).save_history().unwrap();
        assert_eq!(fs::read(dir.join("history.json.bak")).unwrap(), invalid);
        assert_eq!(fs::read(dir.join("history.json.bak2")).unwrap(), b"[second");
        assert!(Store::load(&dir).damaged.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn readable_entries_of_a_damaged_list_are_kept() {
        let dir = temp("entries");
        let path = dir.join(HISTORY_FILE);
        let unknown =
            r#"{"code":"B","at":"2026-11-02T10:00:00Z","outcome":"nouveau","mode":"auto"}"#;
        // Une entrée d'une version plus récente, puis un fichier coupé en pleine écriture.
        for (text, kept) in [
            (format!("[{ENTRY},{unknown}, {ENTRY}]"), 2),
            (format!("[\n  {ENTRY},\n  {ENTRY},\n  {{\"code\":\"C"), 2),
            ("\0\0\0\0".to_string(), 0),
        ] {
            fs::write(&path, text).unwrap();
            assert_eq!(Store::load(&dir).history.len(), kept);
            // Au démarrage suivant, sans rien avoir modifié : toujours là.
            let again = Store::load(&dir);
            assert_eq!(again.history.len(), kept);
            assert!(again.damaged.is_empty());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_edited_with_notepad_is_still_read() {
        let dir = temp("bom");
        fs::write(dir.join(HISTORY_FILE), format!("\u{feff}[{ENTRY}]")).unwrap();
        let store = Store::load(&dir);
        assert_eq!(store.history.len(), 1);
        assert!(store.damaged.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_giveaways_go_last_and_done_ones_after_them() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        for code in ["E1", "DONE", "E2", "C1", "NEW"] {
            store.merge_codes(&[(code.into(), "s".into())], now);
            store.set_status(code, Status::Active, now);
        }
        for (code, outcome) in [
            ("E1", Outcome::Error),
            ("E2", Outcome::Error),
            ("C1", Outcome::Captcha),
            ("DONE", Outcome::Participated),
        ] {
            store.record(MAIN_ACCOUNT, code, outcome, SessionMode::Auto, None, now);
        }
        assert_eq!(store.session_queue(now), vec!["NEW", "E1", "E2", "C1"]);
        store.settings.skip_done_this_month = false;
        assert_eq!(
            store.session_queue(now),
            vec!["NEW", "E1", "E2", "C1", "DONE"]
        );
    }

    #[test]
    fn reopening_a_page_keeps_the_participation() {
        let mut store = Store::in_memory();
        let now = Utc::now();
        store.merge_codes(&[("A".into(), "s".into())], now);
        store.set_status("A", Status::Active, now);
        for (outcome, mode) in [
            (Outcome::Participated, SessionMode::Auto),
            (Outcome::Opened, SessionMode::Manual),
        ] {
            store.record(MAIN_ACCOUNT, "A", outcome, mode, None, now);
        }
        assert!(store.session_queue(now).is_empty());
    }

    #[test]
    fn a_win_is_not_announced_again_in_another_language() {
        use crate::checker::Winner;
        let mut store = Store::in_memory();
        let now = Utc::now();
        store.accounts.get_mut(MAIN_ACCOUNT).unwrap().name = Some("Moi".into());
        let mut wins = |path: &str| {
            let winner = Winner {
                nickname: "Moi".into(),
                profile: None,
                product_url: Some(format!("https://www.instant-gaming.com/{path}")),
            };
            store.record_wins("X", &[winner], now).len()
        };
        assert_eq!(wins("fr/20755-acheter-assetto-corsa-rally-pc-steam/"), 1);
        assert_eq!(wins("en/20755-buy-assetto-corsa-rally-pc-steam/"), 0);
        // Un autre jeu : un autre gain.
        assert_eq!(wins("en/9-buy-elden-ring-pc-steam/"), 1);
        store.forget_account_data(MAIN_ACCOUNT);
        assert!(store.meta.wins.is_empty());
    }

    #[test]
    fn already_entered_on_the_first_days_is_checked_again_once() {
        let day = |d: u32| {
            Local
                .with_ymd_and_hms(2026, 11, d, 12, 0, 0)
                .unwrap()
                .with_timezone(&Utc)
        };
        let mut store = Store::in_memory();
        store.merge_codes(&[("OLD".into(), "s".into())], day(1));
        store.set_status("OLD", Status::Active, day(1));
        let already = |store: &mut Store, at| {
            store.record(
                MAIN_ACCOUNT,
                "OLD",
                Outcome::Already,
                SessionMode::Auto,
                None,
                at,
            )
        };
        already(&mut store, day(1));
        // Pas de nouvelle visite à chaque session pendant les deux premiers jours.
        assert!(store.session_queue(day(1)).is_empty());
        assert!(store.session_queue(day(2)).is_empty());
        // Revérifié à partir du 3, une seule fois.
        assert_eq!(store.session_queue(day(3)), vec!["OLD"]);
        assert_eq!(store.stats(day(3)).done_this_month, 0);
        already(&mut store, day(3));
        assert!(store.session_queue(day(3)).is_empty());
        assert!(store.session_queue(day(28)).is_empty());
        assert_eq!(store.stats(day(28)).done_this_month, 1);
    }

    #[test]
    fn an_entry_made_here_is_doubted_only_ahead_of_utc() {
        use chrono::FixedOffset;
        let at = |month, day, hour, zone: &FixedOffset| {
            zone.with_ymd_and_hms(2026, month, day, hour, 0, 0)
                .unwrap()
                .with_timezone(&Utc)
        };
        let doubt =
            |from, to, zone: &FixedOffset| needs_second_look(Outcome::Participated, from, to, zone);
        // Auckland : le 1er à midi, c'est encore le mois précédent en temps universel.
        let east = FixedOffset::east_opt(13 * 3600).unwrap();
        assert!(!doubt(at(11, 1, 12, &east), at(11, 2, 12, &east), &east));
        assert!(doubt(at(11, 1, 12, &east), at(11, 3, 12, &east), &east));
        assert!(!doubt(at(11, 1, 14, &east), at(11, 3, 12, &east), &east));
        // Los Angeles : le dernier soir du mois n'est pas reproposé en boucle.
        let west = FixedOffset::west_opt(7 * 3600).unwrap();
        assert!(!doubt(at(10, 31, 18, &west), at(10, 31, 19, &west), &west));
        assert!(!doubt(at(11, 1, 0, &west), at(11, 3, 12, &west), &west));
    }

    #[test]
    fn a_damaged_file_is_completed_from_the_latest_backup() {
        use crate::backup::{create, Reason};
        let dir = temp("recover");
        let at = |day| Utc.with_ymd_and_hms(2026, 11, day, 12, 0, 0).unwrap();
        let mut store = Store::load(&dir);
        store.settings.seconds_per_giveaway = 11.0;
        store.accounts.get_mut(MAIN_ACCOUNT).unwrap().name = Some("Panda".into());
        store.meta.last_sync = Some(at(5));
        let codes = ["A", "B", "C"].map(|c| (c.to_string(), "s".to_string()));
        store.merge_codes(&codes, at(1));
        store.find_mut("C").unwrap().ignored = true;
        let done = |store: &mut Store, code: &str, day| {
            store.record(
                MAIN_ACCOUNT,
                code,
                Outcome::Participated,
                SessionMode::Auto,
                None,
                at(day),
            )
        };
        done(&mut store, "A", 5);
        store.history.push(HistoryEntry {
            account: Some("removed".into()),
            ..store.history[0].clone()
        });
        let save = |store: &Store| {
            store.save_settings().unwrap();
            store.save_accounts().unwrap();
            store.save_meta().unwrap();
            store.save_giveaways().unwrap();
            store.save_history().unwrap();
        };
        save(&store);
        create(&dir, None, "2.4.0", Reason::Weekly, at(6)).unwrap();
        store.history.pop();
        done(&mut store, "B", 7);
        save(&store);
        // Sauvegarde plus récente, mais prise quand les fichiers étaient déjà abîmés.
        let history = fs::read_to_string(dir.join(HISTORY_FILE)).unwrap();
        for file in [SETTINGS_FILE, ACCOUNTS_FILE, META_FILE, GIVEAWAYS_FILE] {
            fs::write(dir.join(file), b"\0\0\0\0").unwrap();
        }
        let newer = create(&dir, None, "2.4.1", Reason::Update, at(8)).unwrap();

        for first in [true, false] {
            let store = Store::load(&dir);
            assert_eq!(store.damaged.is_empty(), !first);
            assert_eq!(store.settings.seconds_per_giveaway, 11.0);
            assert_eq!(store.accounts.active().name.as_deref(), Some("Panda"));
            assert_eq!(store.meta.last_sync, Some(at(5)));
            assert_eq!(store.giveaways.len(), 3);
            assert!(store.giveaways.iter().any(|g| g.code == "C" && g.ignored));
            // B : fait après la sauvegarde, connu par l'historique.
            assert!(store.session_queue(at(9)).is_empty());
        }

        // Historique coupé avant B : repris de la sauvegarde la plus récente, sans doublon.
        let cut = history.rfind('{').unwrap();
        fs::write(dir.join(HISTORY_FILE), &history[..cut]).unwrap();
        let codes = |store: &Store| -> Vec<String> {
            store.history.iter().map(|h| h.code.clone()).collect()
        };
        assert_eq!(codes(&Store::load(&dir)), vec!["A", "B"]);
        // Illisible là aussi : la sauvegarde d'avant sert, sans le compte retiré entre-temps.
        for file in [
            dir.join(HISTORY_FILE),
            dir.join("backups").join(&newer.id).join(HISTORY_FILE),
        ] {
            fs::write(file, b"\0\0").unwrap();
        }
        assert_eq!(codes(&Store::load(&dir)), vec!["A"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn another_instant_gaming_account_starts_from_scratch() {
        let at = |day| Utc.with_ymd_and_hms(2026, 11, day, 12, 0, 0).unwrap();
        let mut store = Store::in_memory();
        store.merge_codes(&[("A".into(), "s".into())], at(5));
        store.set_status("A", Status::Active, at(5));
        let sign_in = |store: &mut Store, profile: &str, day| {
            let account = store.accounts.get_mut(MAIN_ACCOUNT).unwrap();
            account.signed_in_as(profile.into(), at(day))
        };
        let enter = |store: &mut Store, day| {
            store.record(
                MAIN_ACCOUNT,
                "A",
                Outcome::Participated,
                SessionMode::Auto,
                None,
                at(day),
            )
        };
        sign_in(&mut store, "first-1a2b", 5);
        enter(&mut store, 6);
        // Déconnexion puis reconnexion au même compte : rien ne change.
        store
            .accounts
            .get_mut(MAIN_ACCOUNT)
            .unwrap()
            .forget_identity();
        sign_in(&mut store, "First-1a2b", 7);
        assert!(store.session_queue(at(8)).is_empty());
        // Autre compte Instant Gaming : il n'a encore participé à rien ce mois-ci.
        store
            .accounts
            .get_mut(MAIN_ACCOUNT)
            .unwrap()
            .forget_identity();
        assert_eq!(store.accounts.active().profile, None);
        sign_in(&mut store, "second-3c4d", 9);
        assert_eq!(store.session_queue(at(10)), vec!["A"]);
        assert_eq!(store.stats(at(10)).done_this_month, 0);
        enter(&mut store, 10);
        assert!(store.session_queue(at(11)).is_empty());
        assert_eq!(store.stats(at(11)).done_this_month, 1);
        assert_eq!(store.history.len(), 2);
    }
}
