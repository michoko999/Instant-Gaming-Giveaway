// Script injecté dans la fenêtre Instant Gaming. Les mots en majuscules entre doubles soulignés sont
// remplacés par `automation.rs`. Testé dans un navigateur par `tests/page-script.test.mjs`.
(() => {
  const TOKEN = __TOKEN__;
  if (window.__giveawayIg === TOKEN) return;
  window.__giveawayIg = TOKEN;
  const MODE = __MODE__;
  const CODE = __CODE__;
  const ENDED = __ENDED__;
  let done = false;
  const report = (kind, message) => {
    if (done) return;
    done = true;
    const u = new URL('https://__HOST__/report');
    u.searchParams.set('k', kind);
    u.searchParams.set('c', CODE);
    u.searchParams.set('t', TOKEN);
    if (message) u.searchParams.set('m', String(message).slice(0, 600));
    window.location.assign(u.toString());
  };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const text = () => (document.body ? document.body.innerText : '');
  // Sans tenir compte des majuscules : `innerText` suit la mise en forme de la page.
  const ended = () => { const page = text().toLowerCase(); return ENDED.some((e) => page.includes(e.toLowerCase())); };
  // Posé par l'application quand l'utilisateur arrête ou passe : ne plus cliquer.
  const stopped = () => window.__giveawayIgStop === true;
  const root = () => document.getElementById('giveaway-app');
  const vm = () => { const el = root(); return el && el.__vue__ ? el.__vue__ : null; };
  const loggedOut = () => {
    // `window.user.isAuthenticated` est présent sur toutes les pages du site.
    if (window.user && typeof window.user.isAuthenticated === 'boolean') return !window.user.isAuthenticated;
    return typeof window.signup_url === 'string' && window.signup_url.length > 0;
  };
  // Vraie page du site, et non une page d'erreur du navigateur (site injoignable), de maintenance
  // ou de vérification : sans cela, une coupure de réseau passerait pour un concours terminé.
  const web = /^https?:$/.test(location.protocol);
  const onSite = web && /(^|\.)instant-gaming\.com$/i.test(location.hostname);
  const realPage = () => onSite && (loggedOut() || !!(window.user && window.user.isAuthenticated === true));
  // Pseudo et photo du compte connecté, lus dans l'en-tête du site (`.login-container .user`).
  const identity = () => {
    const clean = (v) => (typeof v === 'string' ? v.replace(/\s+/g, ' ').trim() : '');
    const u = window.user || {};
    const box = document.querySelector('.login-container .user') || document.querySelector('.login-container');
    const img = box ? box.querySelector('.avatar img, img.ig-avatar, img') : null;
    const holder = box ? box.querySelector('.avatar') : null;
    const link = document.querySelector('.login-container a[href*="/user/"]');
    let avatar = img ? img.getAttribute('data-src') || img.currentSrc || img.getAttribute('src') || '' : '';
    try { avatar = avatar ? new URL(avatar, location.href).href : ''; } catch (e) { avatar = ''; }
    if (/\/themes\//.test(avatar) || /^data:/.test(avatar)) avatar = '';
    let profile = '';
    const href = link ? link.getAttribute('href') || '' : '';
    const m = href.match(/\/user\/([^/?#]+)/);
    if (m) { try { profile = decodeURIComponent(m[1]); } catch (e) { profile = m[1]; } }
    const name = [u.username, u.nickname, u.name, u.custom_rname,
      img && img.getAttribute('alt'), holder && holder.getAttribute('title'),
      link && link.getAttribute('title'), profile].map(clean).find((v) => v && v.length <= 60) || '';
    return JSON.stringify({ name, avatar, profile });
  };
  const connectedReport = () => {
    if (loggedOut()) { report('login'); return; }
    const who = identity();
    const { name, profile } = JSON.parse(who);
    if (realPage() || (onSite && (name || profile))) report('connected', who);
    else report('unreachable');
  };
  const participating = () => {
    const v = vm();
    if (v && v.isParticipating) return true;
    return !!(window.giveaway && window.giveaway.isParticipating);
  };
  // Un captcha invisible garde sa fenêtre dans la page, masquée et loin au-dessus : seule une
  // vérification vraiment affichée compte.
  const shown = (el) => {
    const box = el.getBoundingClientRect();
    return box.width > 50 && box.height > 50 && box.bottom + window.scrollY > 0 &&
      getComputedStyle(el).visibility !== 'hidden';
  };
  const captchaVisible = () => Array.from(document.querySelectorAll('iframe')).some((f) =>
    /recaptcha\/api2\/bframe|recaptcha\/enterprise\/bframe|hcaptcha|challenges\.cloudflare/.test(f.src || '') && shown(f));
  const findButton = () =>
    document.querySelector('#giveaway-app .participate-actions button.validate') ||
    Array.from(document.querySelectorAll('#giveaway-app button')).find((b) =>
      /particip|teilnehm|partecip|weź udział|wez udzial/i.test(b.innerText || ''));

  // Mode manuel : la page du concours s'est déjà affichée dans cette fenêtre. La quitter (pour se
  // connecter, voir un jeu, un autre concours…) ne veut pas dire que le concours est terminé.
  const SEEN = 'giveaway-ig-seen';
  const seen = () => { try { return sessionStorage.getItem(SEEN) === TOKEN; } catch (e) { return false; } };
  const markSeen = () => { try { sessionStorage.setItem(SEEN, TOKEN); } catch (e) { /* stockage bloqué */ } };

  (async () => {
    const page = (location.pathname.match(/\/giveaway\/([^/]+)/i) || [])[1];
    const elsewhere = (page || '').toLowerCase() !== CODE.toLowerCase();
    if (MODE === 'watch' && web && (!onSite || (elsewhere && seen()))) return;
    if (!page) {
      if (MODE === 'probe') connectedReport();
      else if (loggedOut()) report('login');
      else if (realPage()) report('ended', 'redirect');
      else report('unreachable');
      return;
    }
    if (MODE === 'watch') markSeen();
    // Délais mesurés en temps réel (et non en nombre de tours) pour rester justes même si
    // le navigateur ralentit les minuteries de la page.
    const loadDeadline = Date.now() + 15000;
    while (Date.now() < loadDeadline) {
      if (stopped() || ended() || (root() && (window.giveaway || findButton()))) break;
      await sleep(250);
    }
    if (MODE === 'probe') { connectedReport(); return; }
    if (ended()) { report('ended'); return; }
    if (loggedOut()) { report('login'); return; }
    if (participating()) { report('already'); return; }
    if (MODE === 'watch') {
      // Mode manuel : le bouton est amené au centre et entouré, c'est toi qui cliques.
      let marked = false;
      for (;;) {
        if (!marked) {
          const b = findButton();
          if (b) {
            marked = true;
            b.scrollIntoView({ block: 'center', behavior: 'smooth' });
            b.style.outline = '3px solid #FFD27A';
            b.style.outlineOffset = '4px';
          }
        }
        await sleep(400);
        if (participating()) { report('participated'); return; }
      }
    }
    const button = findButton();
    if (!button) { report(captchaVisible() ? 'captcha' : 'nobutton'); return; }
    let warning = null;
    try {
      if (window.igPopin && typeof window.igPopin.showWarning === 'function') {
        const original = window.igPopin.showWarning.bind(window.igPopin);
        window.igPopin.showWarning = (options) => {
          warning = (options && options.message) || 'warning';
          return original(options);
        };
      }
    } catch (e) { /* page différente de celle attendue */ }
    // Laisse la page finir de se charger avant de cliquer.
    await sleep(1500);
    if (stopped()) { report('cancelled'); return; }
    button.scrollIntoView({ block: 'center' });
    button.click();
    const clickDeadline = Date.now() + 15000;
    while (Date.now() < clickDeadline) {
      await sleep(250);
      if (participating()) { report('participated'); return; }
      if (warning) { report('error', warning); return; }
      if (captchaVisible()) { report('captcha'); return; }
    }
    report(captchaVisible() ? 'captcha' : 'timeout');
  })();
})();
