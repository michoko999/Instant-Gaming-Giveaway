// Interface construite (dossier dist, après `npm run build`), essayée dans un vrai navigateur avec une
// fausse partie Rust (ui-mock.js) : mise en page dans toutes les langues, et comportements sensibles.
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { after, before, describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import { launch, serve } from './browser.mjs';

const DIST = fileURLToPath(new URL('../dist/', import.meta.url));
const MOCK = readFileSync(new URL('./ui-mock.js', import.meta.url), 'utf8');
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png', '.woff2': 'font/woff2', '.woff': 'font/woff', '.svg': 'image/svg+xml' };

const PROGRESS = {
  state: 'running', mode: 'auto', index: 12, total: 40, current: 'CONCOURSASSEZLONG12', participated: 9, already: 2, opened: 0, ended: 0,
  errors: 1, skipped: 0, pending: 1, remainingSecs: 320, countdown: null,
};
const SUMMARY = {
  startedAt: '2026-01-10T10:00:00Z', finishedAt: '2026-01-10T10:20:00Z', mode: 'auto', total: 40, participated: 30, already: 4, opened: 0,
  ended: 1, errors: 2, skipped: 0, pending: ['CONCOURSASSEZLONG1'], stopped: true, stopReason: 'captcha', limited: 40,
};
const CHECKED = { total: 9, active: 5, ended: 3, unknown: 1, blocked: false, offline: false, cancelled: false, changed: false };

let server;
let browser;
before(async () => {
  assert.ok(existsSync(join(DIST, 'index.html')), 'lancer `npm run build` avant');
  server = await serve((url) => {
    const file = join(DIST, url.pathname === '/' ? 'index.html' : url.pathname);
    if (!file.startsWith(DIST) || !existsSync(file)) return { status: 404 };
    return { headers: { 'content-type': TYPES[extname(file)] ?? 'application/octet-stream' }, body: readFileSync(file) };
  });
  browser = await launch(server);
});
after(async () => {
  await browser?.close();
  server?.close();
});

/** Ouvre l'interface. `prepare` est exécuté dans la page juste avant elle, pour changer les réponses. */
async function open({ lang = 'fr', size = [1280, 860], prepare, arg } = {}) {
  const page = await browser.newPage({ viewport: { width: size[0], height: size[1] }, locale: lang });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.addInitScript({ content: `window.__lang = ${JSON.stringify(lang)};\n${MOCK}` });
  if (prepare) await page.addInitScript(prepare, arg);
  await page.goto('http://app.test/');
  await page.waitForSelector('.content button');
  return { page, errors };
}
const behaviour = (name, options, run) =>
  it(name, { timeout: 30_000 }, async () => {
    const { page, errors } = await open(options);
    try {
      await run(page);
      assert.deepEqual(errors, []);
    } finally {
      await page.close();
    }
  });
const goto = (page, index) => page.locator('nav button').nth(index).click();
const toast = async (page) => (await page.locator('.toast span').innerText({ timeout: 4000 })).trim();
const calls = (page, command) => page.evaluate((c) => window.__ui.calls.filter(([name]) => name === c).map(([, args]) => args), command);

/** Passe la souris sur toute la galaxie ; donne ce que dit chaque étoile. */
const galaxy = (page) =>
  page.evaluate(async () => {
    // La galaxie prend sa taille à la première image dessinée.
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    const map = document.querySelector('.galaxy');
    const { left, top, width, height } = map.getBoundingClientRect();
    const seen = {};
    for (let y = 0; y < height; y += 6) {
      for (let x = 0; x < width; x += 6) {
        map.dispatchEvent(new PointerEvent('pointermove', { clientX: left + x, clientY: top + y, bubbles: true }));
        await Promise.resolve();
        const text = map.querySelector('.tip')?.textContent;
        if (text) seen[text.split(/\s:/)[0]] = text.split(': ')[1];
      }
    }
    return seen;
  });

/** Éléments qui dépassent de la fenêtre, ou page qui défile de côté. */
const overflow = () => {
  const found = [];
  for (const element of document.querySelectorAll('button, h1, h2, p, input, select, .chip, .tag, dd, dt, label, .code')) {
    const { left, right, width } = element.getBoundingClientRect();
    if (width && (right > innerWidth + 1 || left < -1)) found.push(`${element.tagName} « ${(element.innerText || element.id).slice(0, 30)} »`);
  }
  const content = document.querySelector('.content');
  if (content.scrollWidth > content.clientWidth + 1) found.push('défilement horizontal');
  return found;
};

describe('mise en page', { concurrency: 7 }, () => {
  for (const lang of ['fr', 'en', 'es', 'de', 'it', 'pt', 'pl']) {
    it(`rien ne dépasse (${lang})`, { timeout: 60_000 }, async () => {
      for (const size of [[1280, 860], [1000, 700], [720, 520]]) {
        const { page, errors } = await open({ lang, size });
        const look = async (screen) => {
          await page.waitForTimeout(350);
          assert.deepEqual(await page.evaluate(overflow), [], `${screen}, ${size.join('×')}`);
        };
        await look('accueil');
        await page.evaluate(() => {
          window.__ui.replies.sync_lists = () => ({ sources: [], added: 0 });
          window.__ui.hold('check_giveaways');
        });
        await page.locator('button.refresh').first().click();
        await page.evaluate(() => window.__ui.emit('check-progress', { done: 128, total: 246, active: 90, ended: 30, unknown: 8, code: 'A', status: 'active' }));
        await look('accueil, pendant une vérification');
        for (const [index, screen] of [[1, 'concours'], [2, 'historique'], [3, 'paramètres']]) {
          await goto(page, index);
          await look(screen);
        }
        for (const state of ['running', 'login']) {
          await page.evaluate((p) => window.__ui.emit('session-progress', p), { ...PROGRESS, state });
          await look(`session (${state})`);
        }
        await page.evaluate((s) => window.__ui.emit('session-finished', s), SUMMARY);
        await look('bilan');
        assert.deepEqual(errors, []);
        await page.close();
      }
    });
  }
});

describe('comportement', { concurrency: 6 }, () => {
  behaviour('démarrage en échec : « Réessayer » ouvre l’application', { prepare: () => {
    window.__ui.normal = window.__ui.replies.get_overview;
    window.__ui.replies.get_overview = () => { throw 'internal-lock'; };
  } }, async (page) => {
    await page.evaluate(() => (window.__ui.replies.get_overview = window.__ui.normal));
    await page.locator('.loading button').click();
    await page.waitForSelector('nav button');
  });

  // Un parent à moitié transparent (fondu d'entrée…) empêche le navigateur de flouter le ciel derrière
  // les panneaux : ils paraissent transparents, puis le flou arrive d'un coup.
  behaviour('les panneaux sont flous dès l’ouverture d’un onglet', {}, async (page) => {
    for (const index of [1, 2, 3, 0]) {
      const seen = await page.evaluate((i) => {
        document.querySelectorAll('nav button')[i].click();
        return new Promise((resolve) => requestAnimationFrame(() => {
          const panels = [...document.querySelectorAll('.content .glass')];
          const wrong = [];
          for (const panel of panels) {
            if (getComputedStyle(panel).backdropFilter === 'none') wrong.push(`${panel.className} : pas de flou`);
            for (let parent = panel.parentElement; parent; parent = parent.parentElement) {
              const { opacity, filter, backdropFilter, maskImage, clipPath, mixBlendMode } = getComputedStyle(parent);
              const animated = parent.getAnimations().flatMap((a) => a.effect.getKeyframes()).some((k) => 'opacity' in k || 'filter' in k);
              const plain = [filter, backdropFilter, maskImage, clipPath].every((v) => v === 'none') && mixBlendMode === 'normal';
              if (opacity !== '1' || animated || !plain) wrong.push(`${panel.className} dans ${parent.className}`);
            }
          }
          resolve({ panels: panels.length, wrong });
        }));
      }, index);
      assert.ok(seen.panels > 0, `onglet ${index} sans panneau`);
      assert.deepEqual(seen.wrong, [], `onglet ${index}`);
    }
  });

  behaviour('un onglet s’ouvre en haut de page, même si le précédent était défilé', {}, async (page) => {
    await goto(page, 3);
    await page.evaluate(() => document.querySelector('.content').scrollTo(0, 500));
    assert.equal(await page.evaluate(() => document.querySelector('.content').scrollTop), 500);
    await goto(page, 2);
    await page.locator('.log .item').first().waitFor();
    assert.equal(await page.evaluate(() => document.querySelector('.content').scrollTop), 0);
  });

  behaviour('les listes sont déjà là quand on revient sur leur onglet', {}, async (page) => {
    await goto(page, 1);
    await page.locator('.list .item').first().waitFor();
    await goto(page, 0);
    await page.evaluate(() => window.__ui.hold('list_giveaways'));
    await goto(page, 1);
    assert.ok((await page.locator('.list .item').count()) > 0);
  });

  behaviour('changer de compte ne montre pas la liste de l’autre compte', {}, async (page) => {
    await goto(page, 2);
    await page.locator('.log .item').first().waitFor();
    await goto(page, 0);
    await page.evaluate(() => {
      for (const account of window.__ui.overview.accounts) account.active = !account.active;
      window.__ui.hold('get_history');
    });
    await page.locator('.account').click();
    await page.locator('.menu .item[aria-checked="false"]').click();
    await page.waitForTimeout(200);
    await goto(page, 2);
    assert.equal(await page.locator('.log .item').count(), 0);
  });

  behaviour('galaxie : une étoile par concours actif, dorée seulement s’il est fait ce mois-ci', { prepare: () => {
    const at = (days) => new Date(Date.now() - days * 864e5).toISOString();
    const one = (code, status, lastOutcome, lastParticipation, ignored = false) => ({
      code, status, lastOutcome, lastParticipation, ignored, checkedAt: at(0), sources: [], addedAt: at(90),
    });
    window.__ui.replies.list_giveaways = () => [
      one('FAIT', 'active', 'participated', at(0)), one('DEJA', 'active', 'already', at(0)), one('ANCIEN', 'active', 'participated', at(40)),
      one('JAMAIS', 'active', null, null), one('RATE', 'active', 'error', at(0)), one('FINI', 'ended', 'participated', at(0)),
      one('IGNORE', 'active', null, null, true),
    ];
  } }, async (page) => {
    await page.locator('.legend').waitFor();
    assert.deepEqual(await galaxy(page), { FAIT: 'fait ce mois-ci', DEJA: 'fait ce mois-ci', ANCIEN: 'à faire', JAMAIS: 'à faire', RATE: 'à faire' });
  });

  behaviour('galaxie : pendant une session, chaque étoile suit le résultat de son concours', { prepare: () => {
    const now = new Date().toISOString();
    window.__ui.replies.list_giveaways = () => ['UN', 'DEUX', 'TROIS', 'QUATRE'].map((code) => ({
      code, status: 'active', lastOutcome: null, lastParticipation: null, ignored: false, checkedAt: now, sources: [], addedAt: now,
    }));
  } }, async (page) => {
    await page.locator('.legend').waitFor();
    await page.evaluate((progress) => {
      window.__ui.emit('session-progress', { ...progress, current: 'TROIS' });
      for (const [code, outcome] of [['UN', 'participated'], ['DEUX', 'captcha']]) {
        window.__ui.emit('session-log', { code, outcome, at: new Date().toISOString(), message: null, mode: 'auto' });
      }
    }, PROGRESS);
    await page.locator('.journal li').nth(1).waitFor();
    assert.deepEqual(await galaxy(page), { UN: 'fait ce mois-ci', DEUX: 'à vérifier', TROIS: 'participation en cours', QUATRE: 'à faire' });
  });

  behaviour('deux réglages changés coup sur coup sont gardés tous les deux', {}, async (page) => {
    await goto(page, 3);
    await page.waitForSelector('input.switch');
    await page.evaluate(() => {
      const save = window.__ui.replies.save_settings;
      window.__ui.replies.save_settings = async (args) => {
        await new Promise((resolve) => setTimeout(resolve, 200));
        return save(args);
      };
      window.__ui.before = structuredClone(window.__ui.overview.settings);
      for (const input of [...document.querySelectorAll('input.switch')].slice(0, 2)) input.click();
    });
    await page.waitForFunction(() => window.__ui.calls.filter(([c]) => c === 'save_settings').length === 2);
    await page.waitForTimeout(400);
    const changed = await page.evaluate(() => {
      const { before, overview: { settings } } = window.__ui;
      return Object.keys(before).filter((key) => JSON.stringify(before[key]) !== JSON.stringify(settings[key])).length;
    });
    assert.equal(changed, 2);
  });

  behaviour('deux sources désactivées coup sur coup le sont toutes les deux', {}, async (page) => {
    await goto(page, 3);
    await page.evaluate(() => {
      const save = window.__ui.replies.save_settings;
      window.__ui.replies.save_settings = async (args) => {
        await new Promise((resolve) => setTimeout(resolve, 200));
        return save(args);
      };
      for (const name of ['premiere', 'deuxieme']) document.querySelector(`input.switch[aria-label="${name}"]`).click();
    });
    await page.waitForTimeout(900);
    assert.deepEqual(await page.evaluate(() => window.__ui.overview.settings.sources.map((s) => s.enabled)), [false, false, true]);
  });

  behaviour('le même compte Instant Gaming connecté deux fois est signalé', { prepare: () => {
    for (const account of window.__ui.overview.accounts) account.profileUrl = 'https://www.instant-gaming.com/fr/user/le-meme';
    window.__ui.replies.verify_login = () => true;
  } }, async (page) => {
    await goto(page, 3);
    await page.getByRole('button', { name: 'Vérifier', exact: false }).first().click();
    assert.match(await toast(page), /même compte Instant Gaming que «\sAutre\s»/);
  });

  behaviour('« → » gardée enfoncée ne passe qu’un seul concours', {}, async (page) => {
    await page.evaluate((p) => {
      window.__ui.replies.session_control = () => null;
      window.__ui.emit('session-progress', p);
    }, PROGRESS);
    await page.getByText('CONCOURSASSEZLONG12').first().waitFor();
    for (let i = 0; i < 4; i++) await page.keyboard.down('ArrowRight');
    await page.keyboard.up('ArrowRight');
    assert.deepEqual(await calls(page, 'session_control'), [{ action: 'skip' }]);
  });

  behaviour('Espace gardé enfoncé sur « Pause » met en pause une seule fois', {}, async (page) => {
    await page.evaluate((p) => {
      window.__ui.replies.session_control = () => null;
      window.__ui.emit('session-progress', p);
    }, PROGRESS);
    await page.getByRole('button', { name: 'Pause' }).focus();
    for (let i = 0; i < 4; i++) await page.keyboard.down('Space');
    await page.keyboard.up('Space');
    assert.deepEqual(await calls(page, 'session_control'), [{ action: 'pause' }]);
  });

  behaviour('une source en panne est signalée, avec son nom', { prepare: () => {
    window.__ui.replies.sync_lists = () => ({ added: 0, sources: [{ id: 'a', name: 'premiere', ok: true, count: 3 }, { id: 'b', name: 'perso', ok: false, error: 'net-timeout', count: 0 }] });
    window.__ui.replies.check_giveaways = () => ({});
  } }, async (page) => {
    await page.locator('button.refresh').first().click();
    assert.match(await toast(page), /perso/);
  });

  for (const [what, expected] of [['offline', /ne répond pas/], ['blocked', /ralentir/], ['cancelled', /Vérification arrêtée/]]) {
    behaviour(`vérification terminée avant la fin (${what}) : c’est dit`, {
      arg: { ...CHECKED, [what]: true },
      prepare: (report) => {
        window.__ui.replies.sync_lists = () => ({ added: 0, sources: [] });
        window.__ui.replies.check_giveaways = () => report;
      },
    }, async (page) => {
      await page.locator('button.refresh').first().click();
      assert.match(await toast(page), expected);
    });
  }

  behaviour('« Arrêter la vérification » apparaît seulement pendant une vérification', { prepare: () => {
    window.__ui.replies.sync_lists = () => ({ added: 0, sources: [] });
    window.__ui.answer = window.__ui.hold('check_giveaways');
  } }, async (page) => {
    const stop = page.getByRole('button', { name: 'Arrêter la vérification' });
    assert.equal(await stop.count(), 0);
    await page.locator('button.refresh').first().click();
    await stop.click();
    assert.equal((await calls(page, 'cancel_check')).length, 1);
    await page.evaluate((report) => window.__ui.answer(report), { ...CHECKED, cancelled: true });
    await stop.waitFor({ state: 'detached' });
  });

  behaviour('session disparue : « Arrêter » ramène à l’accueil', {}, async (page) => {
    await page.locator('.content .btn-primary.btn-lg').click();
    await page.getByRole('button', { name: 'Arrêter' }).click();
    await page.waitForSelector('nav button');
  });

  behaviour('interface rechargée pendant une session : elle est retrouvée', {
    arg: { ...PROGRESS, state: 'paused' },
    prepare: (progress) => Object.assign(window.__ui.overview, { session: progress, sessionRunning: true }),
  }, async (page) => {
    await page.getByText('CONCOURSASSEZLONG12').first().waitFor();
    await page.getByRole('button', { name: 'Reprendre' }).waitFor();
  });

  behaviour('fichier abîmé : l’utilisateur est prévenu', { prepare: () => (window.__ui.overview.damagedFiles = ['history.json']) }, async (page) => {
    assert.match(await toast(page), /history\.json/);
  });

  behaviour('données impossibles à écrire : l’utilisateur est prévenu', {}, async (page) => {
    await page.evaluate(() => window.__ui.emit('save-failed'));
    assert.ok((await toast(page)).length > 10);
  });

  behaviour('les sauvegardes disent pourquoi elles ont été faites', {}, async (page) => {
    await goto(page, 3);
    const labels = await page.locator('.backup .faint').allInnerTexts();
    assert.deepEqual(labels, ['Copie de la semaine', 'Avant le passage à la version 2.2.0', 'Avant une restauration']);
  });
});
