// Exécuté dans la page avant l'interface : remplace la partie Rust par des réponses toutes faites.
// `__ui.replies[commande]` : réponse d'une commande ; `__ui.emit(nom, contenu)` : événement.
(() => {
  const now = new Date().toISOString();
  const account = (id, name, active) => ({ id, name, avatar: null, profileUrl: null, connected: true, active, doneThisMonth: 12, queue: 5 });
  const source = (name, builtin) => ({ id: name, name, url: `https://example.com/un-dossier/avec-une-adresse/plutot-longue/${name}.csv`, kind: 'csv', enabled: true, builtin });
  const overview = {
    accounts: [account('main', 'Un-Pseudo-Plutôt-Long-Pour-Voir', true), account('b2', 'Autre', false)],
    settings: {
      language: window.__lang ?? 'fr', mode: 'auto', secondsPerGiveaway: 8, skipDoneThisMonth: true, safeMode: true, sessionLimit: 40,
      showIgWindow: false, accent: '#FFD27A', skyAnimation: false, syncOnStart: false, checkUpdates: false, onboardingDone: true,
      sources: [source('premiere', true), source('deuxieme', true), source('perso', false)],
    },
    counts: { total: 246, active: 128, ended: 100, unknown: 18, ignored: 2, queue: 87, fresh: 12 },
    stats: {
      totalParticipations: 412, thisMonth: 41, doneThisMonth: 41,
      monthly: Array.from({ length: 12 }, (_, i) => ({ month: `2026-${String(i + 1).padStart(2, '0')}`, count: i * 9 })),
    },
    meta: {
      lastSync: now, lastCheck: now, lastSession: null, seenMonth: null, giveawaysSeenAt: null,
      wins: [{ account: 'main', code: 'UNCONCOURS', product: 'Un jeu au titre vraiment très long, édition complète', productUrl: 'https://example.com/jeu', detectedAt: now, seen: false }],
    },
    version: '0.0.0', dataDir: 'C:\\Users\\quelquun\\Documents\\GiveawayIG\\GiveawayIG-data', portable: true, setup: 'portable',
    sessionRunning: false, session: null, busy: false, damagedFiles: [],
  };
  const giveaways = Array.from({ length: 30 }, (_, i) => ({
    code: `CONCOURSASSEZLONG${i}`, status: ['active', 'ended', 'unknown'][i % 3], checkedAt: now, lastParticipation: i % 2 ? now : null,
    lastOutcome: null, sources: [], addedAt: now, ignored: i === 5,
  }));
  const history = giveaways.map(({ code }, i) => ({
    code, at: new Date(Date.now() - i * 6e7).toISOString(), outcome: ['participated', 'already', 'error', 'captcha'][i % 4], mode: 'auto',
    message: i % 4 === 2 ? 'button-not-found' : undefined,
  }));
  const backups = ['weekly', 'update', 'restore'].map((reason) => ({ id: reason, createdAt: now, fromVersion: '2.1.0', toVersion: '2.2.0', reason }));
  const callbacks = {};
  const listeners = {};
  let next = 0;
  const ui = (window.__ui = {
    overview,
    calls: [],
    replies: {
      get_overview: () => structuredClone(ui.overview),
      list_giveaways: () => giveaways,
      get_history: () => history,
      list_backups: () => backups,
      // Comme Tauri, qui envoie du JSON à Rust.
      save_settings: ({ settings }) => (ui.overview.settings = JSON.parse(JSON.stringify(settings))),
      start_session: () => 5,
      session_control: () => { throw 'no-session'; },
    },
    /** Réponse d'une commande laissée en attente ; appeler le résultat pour répondre. */
    hold(command) {
      let answer;
      const promise = new Promise((resolve) => (answer = resolve));
      ui.replies[command] = () => promise;
      return answer;
    },
    emit: (event, payload) => (listeners[event] ?? []).forEach((id) => callbacks[id]({ event, id: 1, payload })),
  });
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    transformCallback: (callback) => ((callbacks[++next] = callback), next),
    async invoke(command, args) {
      if (command === 'plugin:event|listen') return (listeners[args.event] ??= []).push(args.handler);
      ui.calls.push([command, args]);
      return ui.replies[command]?.(args) ?? null;
    },
  };
})();
