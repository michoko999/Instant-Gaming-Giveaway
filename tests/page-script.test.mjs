// Script injecté dans la page Instant Gaming (src-tauri/src/page_script.js), essayé dans un vrai
// navigateur sur de fausses pages. Aucune requête ne part vers le vrai site.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, describe, it } from 'node:test';
import { launch, serve } from './browser.mjs';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const TEMPLATE = read('src-tauri/src/page_script.js');
const CHECKER = read('src-tauri/src/checker.rs');
// Phrases « concours terminé », dans les langues du site : (langue, terminé, en cours).
const MARKERS = CHECKER.slice(CHECKER.indexOf('MARKERS'), CHECKER.indexOf('];'));
const ENDED = [...MARKERS.matchAll(/\(\s*"(?:fr|en|de|es|it|pl|pt)",\s*"([^"]+)"/g)].map((m) => m[1]);

/** Même remplacement que `build_script` dans automation.rs. */
const script = (mode, code) =>
  TEMPLATE.replaceAll('__TOKEN__', '"jeton"')
    .replaceAll('__MODE__', JSON.stringify(mode))
    .replaceAll('__CODE__', JSON.stringify(code))
    .replaceAll('__ENDED__', JSON.stringify(ENDED))
    .replaceAll('__HOST__', 'giveaway-ig.invalid');

const SITE = 'http://www.instant-gaming.com';
const user = (logged) => `<script>window.user = { isAuthenticated: ${logged} };</script>`;

/** Fausse page de concours. */
function giveaway({ logged = true, done = false, button = true, click = 'enter()', extra = '', title = 'Gagne un jeu' } = {}) {
  return `<h1>${title}</h1>${user(logged)}
    <script>
      window.clicks = 0;
      window.igPopin = { showWarning() {} };
      window.giveaway = { isParticipating: ${done} };
      const enter = () => setTimeout(() => (window.giveaway.isParticipating = true), 500);
    </script>
    <div id="giveaway-app"><div class="participate-actions">
      ${button ? `<button class="validate" onclick="window.clicks++; ${click}">Participer</button>` : ''}
    </div></div>${extra}`;
}

// Chaque test a son propre dossier de pages, choisi par le cookie `test`.
const tests = new Map();
let server;
let browser;
before(async () => {
  server = await serve((url, request) => {
    const pages = tests.get(/test=(\d+)/.exec(request.headers.cookie)?.[1]) ?? {};
    const page = pages[url.pathname] ?? '<h1>Ailleurs</h1>';
    if (page.redirect) return { status: 302, headers: { location: page.redirect } };
    return { headers: { 'content-type': 'text/html; charset=utf-8' }, body: page };
  });
  browser = await launch(server);
});
after(async () => {
  await browser?.close();
  server?.close();
});

/** Ouvre une page avec le script injecté à chaque chargement, comme dans l'application. */
async function open({ mode = 'auto', code = 'TEST', path = `/fr/giveaway/${code}`, pages = {} }) {
  const id = String(tests.size + 1);
  tests.set(id, { [path]: giveaway(), ...pages });
  const context = await browser.newContext();
  await context.addCookies([{ name: 'test', value: id, url: SITE }]);
  const page = await context.newPage();
  const reports = [];
  // L'application lit le rapport et annule le changement de page.
  await context.route('https://giveaway-ig.invalid/**', (route) => {
    reports.push(Object.fromEntries(new URL(route.request().url()).searchParams));
    return route.fulfill({ status: 204 });
  });
  page.on('load', () => page.evaluate(script(mode, code)).catch(() => {}));
  await page.goto(SITE + path);
  return {
    page,
    reports,
    /** Premier rapport du script (`undefined` si rien n'arrive à temps). */
    async report(ms = 8000) {
      for (const end = Date.now() + ms; Date.now() < end && !reports.length; ) await page.waitForTimeout(50);
      return reports[0] && { kind: reports[0].k, message: reports[0].m };
    },
    clicks: () => page.evaluate(() => window.clicks),
    close: () => context.close(),
  };
}

/** Un test : ouvre la page, vérifie, ferme. */
const check = (name, options, run) =>
  it(name, { timeout: 40_000 }, async () => {
    const tab = await open(options);
    try {
      await run(tab);
    } finally {
      await tab.close();
    }
  });
const kind = async (tab, expected, message) => assert.deepEqual(await tab.report(), { kind: expected, message });
const P = '/fr/giveaway/TEST';

it('connaît la phrase « terminé » des sept langues', () => assert.equal(ENDED.length, 7));

describe('mode automatique', { concurrency: 6 }, () => {
  check('participe, une seule fois, et le confirme', {}, async (tab) => {
    await kind(tab, 'participated');
    assert.equal(await tab.clicks(), 1);
    assert.deepEqual([tab.reports[0].c, tab.reports[0].t], ['TEST', 'jeton']);
  });
  check('déjà inscrit : ne clique pas', { pages: { [P]: giveaway({ done: true }) } }, async (tab) => {
    await kind(tab, 'already');
    assert.equal(await tab.clicks(), 0);
  });
  for (const phrase of ENDED) {
    check(`terminé : « ${phrase} »`, { pages: { [P]: giveaway({ button: false, title: phrase }) } }, (tab) => kind(tab, 'ended'));
  }
  check(
    'terminé, affiché en majuscules par la page',
    { pages: { [P]: giveaway({ button: false, title: `<span style="text-transform: uppercase">${ENDED[0]}</span>` }) } },
    (tab) => kind(tab, 'ended'),
  );
  check('renvoyé vers l’accueil : terminé', { pages: { [P]: { redirect: '/fr/' }, '/fr/': user(true) } }, (tab) => kind(tab, 'ended', 'redirect'));
  check('déconnecté : demande la connexion sans cliquer', { pages: { [P]: giveaway({ logged: false }) } }, async (tab) => {
    await kind(tab, 'login');
    assert.equal(await tab.clicks(), 0);
  });
  check('renvoyé vers la connexion', { pages: { [P]: { redirect: '/fr/user/login' }, '/fr/user/login': user(false) } }, (tab) => kind(tab, 'login'));
  check('page de maintenance : pas « terminé »', { pages: { [P]: { redirect: '/fr/' }, '/fr/': '<h1>Maintenance</h1>' } }, (tab) => kind(tab, 'unreachable'));
  check('bouton introuvable', { pages: { [P]: giveaway({ button: false }) } }, (tab) => kind(tab, 'nobutton'));
  check('avertissement du site', { pages: { [P]: giveaway({ click: `window.igPopin.showWarning({ message: 'Doucement' })` }) } }, (tab) =>
    kind(tab, 'error', 'Doucement'),
  );

  const captcha = (style) => `<iframe src="https://www.google.com/recaptcha/api2/bframe?k=x" style="width:400px;height:580px;${style}"></iframe>`;
  check('captcha affiché', { pages: { [P]: giveaway({ click: '', extra: captcha('') }) } }, (tab) => kind(tab, 'captcha'));
  check('captcha affiché, page défilée', { pages: { [P]: giveaway({ click: '', extra: `${captcha('')}<div style="height:3000px"></div>` }) } }, async (tab) => {
    await tab.page.evaluate(() => window.scrollTo(0, 2500));
    await kind(tab, 'captcha');
  });
  check(
    'captcha invisible du site : la participation est attendue',
    { pages: { [P]: giveaway({ extra: `<div style="visibility:hidden;position:absolute;top:-10000px">${captcha('')}</div>${captcha('visibility:hidden')}` }) } },
    (tab) => kind(tab, 'participated'),
  );

  check('arrêté avant le clic : ne clique pas', {}, async (tab) => {
    await tab.page.evaluate(() => (window.__giveawayIgStop = true));
    await kind(tab, 'cancelled');
    assert.equal(await tab.clicks(), 0);
  });
  check('arrêté juste après le clic : la participation est confirmée', {}, async (tab) => {
    await tab.page.waitForFunction(() => window.clicks === 1);
    await tab.page.evaluate(() => (window.__giveawayIgStop = true));
    await kind(tab, 'participated');
  });
});

describe('mode manuel', { concurrency: 6 }, () => {
  check('ne clique jamais, et voit la participation faite par l’utilisateur', { mode: 'watch' }, async (tab) => {
    assert.equal(await tab.report(2500), undefined);
    assert.equal(await tab.clicks(), 0);
    await tab.page.click('button.validate');
    await kind(tab, 'participated');
  });
  check('quitter la page du concours ne le termine pas', { mode: 'watch', pages: { '/fr/jeu': user(true), '/fr/giveaway/AUTRE': giveaway({ title: ENDED[0] }) } }, async (tab) => {
    for (const path of ['/fr/jeu', '/fr/giveaway/AUTRE']) {
      await tab.page.waitForTimeout(500);
      await tab.page.goto(SITE + path);
    }
    assert.equal(await tab.report(1500), undefined);
  });
  check('concours renvoyé vers l’accueil : terminé', { mode: 'watch', pages: { [P]: { redirect: '/fr/' }, '/fr/': user(true) } }, (tab) =>
    kind(tab, 'ended', 'redirect'),
  );
  check('page d’un service de connexion : le script ne fait rien', { mode: 'watch' }, async (tab) => {
    await tab.page.goto('http://accounts.example.com/login');
    assert.equal(await tab.report(1500), undefined);
  });
});

describe('vérification du compte', { concurrency: 6 }, () => {
  const header = `<div class="login-container"><a href="/fr/user/Pseudo%20Test" class="user"><span class="avatar"><img alt="Pseudo Test" src="/photo.jpg"></span></a></div>`;
  check('connecté : pseudo, photo et profil', { mode: 'probe', path: '/fr/', pages: { '/fr/': user(true) + header } }, async (tab) => {
    const { kind: got, message } = await tab.report();
    assert.equal(got, 'connected');
    assert.deepEqual(JSON.parse(message), { name: 'Pseudo Test', avatar: `${SITE}/photo.jpg`, profile: 'Pseudo Test' });
  });
  check('déconnecté', { mode: 'probe', path: '/fr/', pages: { '/fr/': user(false) } }, (tab) => kind(tab, 'login'));
  check('page de maintenance : on ne conclut rien', { mode: 'probe', path: '/fr/', pages: { '/fr/': '<h1>Maintenance</h1>' } }, (tab) => kind(tab, 'unreachable'));
});
