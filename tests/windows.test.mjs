// La vraie application sous Windows (WebView2), pilotée de l'extérieur : elle s'ouvre, reprend les
// données de la version que les utilisateurs ont déjà, et s'affiche correctement.
//   APP      : exe à essayer
//   OLD_APP  : dernier exe publié
//   SHOTS    : dossier où enregistrer les captures (facultatif)
// Aucun site n'est contacté : listes et mises à jour automatiques coupées, proxy inexistant.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { chromium } from 'playwright-core';

const { APP, OLD_APP, SHOTS } = process.env;
const NOWHERE = 'http://127.0.0.1:9';
const DAY = 864e5;
const at = (days) => new Date(Date.now() - days * DAY).toISOString();
const running = new Set();
const PORT = 9400;
// WebView2 ignore les variables d'environnement d'une application lancée en administrateur (c'est le
// cas sur GitHub) : le port de pilotage passe par le registre, pour cet exe seulement.
const KEY = 'HKLM\\Software\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments';
const powershell = (command) => execFileSync('powershell', ['-NoProfile', '-Command', command], { encoding: 'utf8' });
if (SHOTS) mkdirSync(SHOTS, { recursive: true });

before(() => {
  const value = `--remote-debugging-port=${PORT} --proxy-server=${NOWHERE}`;
  execFileSync('reg', ['add', KEY, '/v', 'GiveawayIG.exe', '/t', 'REG_SZ', '/d', value, '/f'], { stdio: 'ignore' });
});

after(() => {
  execFileSync('reg', ['delete', KEY, '/v', 'GiveawayIG.exe', '/f'], { stdio: 'ignore' });
  for (const child of running) execFileSync('taskkill', ['/F', '/T', '/PID', String(child.pid)], { stdio: 'ignore' });
});

/** Dossier neuf, avec des données si demandé (celles d'un utilisateur : réglages, compte, historique). */
function folder(withData) {
  const dir = mkdtempSync(join(tmpdir(), 'giveaway-ig-'));
  const data = join(dir, 'GiveawayIG-data');
  mkdirSync(data);
  const save = (name, value) => writeFileSync(join(data, name), JSON.stringify(value));
  const quiet = { language: 'fr', syncOnStart: false, checkUpdates: false, skyAnimation: false };
  if (!withData) {
    save('settings.json', quiet);
    return dir;
  }
  const codes = Array.from({ length: 60 }, (_, i) => `CONCOURS${i}`);
  const done = codes.slice(0, 20).map((code, i) => ({ code, at: at(i < 8 ? 0 : 40 + i), outcome: 'participated', mode: 'auto' }));
  save('settings.json', { ...quiet, onboardingDone: true, secondsPerGiveaway: 13, sessionLimit: 25 });
  save('accounts.json', { active: 'main', list: [{ id: 'main', name: 'Camille', connected: true, addedAt: at(90) }] });
  save('history.json', done);
  save('giveaways.json', codes.map((code, i) => ({
    code, status: 'active', addedAt: at(90), checkedAt: at(1),
    ...(done[i] && { lastParticipation: done[i].at, lastOutcome: 'participated' }),
  })));
  return dir;
}

/** Lance l'exe dans ce dossier et donne sa page. */
async function open(exe, dir) {
  const file = join(dir, 'GiveawayIG.exe');
  copyFileSync(exe, file);
  const child = spawn(file, [], { cwd: dir, stdio: 'ignore', env: { ...process.env, HTTP_PROXY: NOWHERE, HTTPS_PROXY: NOWHERE } });
  running.add(child);
  const ended = new Promise((resolve) => child.once('exit', resolve)).then(() => running.delete(child));
  let browser;
  for (let i = 0; !browser; i++) {
    assert.ok(running.has(child), `${exe} s'est fermé tout seul`);
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${PORT}`).catch(() => null);
    if (!browser && i >= 60) {
      desktop('echec-bureau');
      const lines = powershell('Get-CimInstance Win32_Process -Filter "Name=\'msedgewebview2.exe\'" | ForEach-Object CommandLine');
      assert.fail(`fenêtre WebView2 introuvable\n${lines.split('\n').filter((line) => !line.includes('--type=')).join('\n') || 'WebView2 non lancé'}`);
    }
    if (!browser) await sleep(500);
  }
  const context = browser.contexts()[0];
  const page = context.pages()[0] ?? (await context.waitForEvent('page', { timeout: 20000 }));
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.locator('h1').first().waitFor({ timeout: 30000 });
  const invoke = (command, args = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [command, args]);
  /** Comme un clic sur la croix ; l'application doit s'arrêter d'elle-même. */
  const close = async () => {
    execFileSync('taskkill', ['/PID', String(child.pid)], { stdio: 'ignore' });
    const stopped = await Promise.race([ended.then(() => true), sleep(15000, false)]);
    await browser.close().catch(() => {});
    assert.ok(stopped, 'l’application reste ouverte après un clic sur la croix');
    // Le port doit être libre avant de lancer l'application suivante.
    for (let i = 0; i < 40 && (await fetch(`http://127.0.0.1:${PORT}/json/version`).catch(() => null)); i++) await sleep(250);
  };
  return { page, invoke, close, errors };
}

const shot = async (page, name) => {
  const image = await page.screenshot({ timeout: 20000 });
  if (SHOTS) writeFileSync(join(SHOTS, `${name}.png`), image);
  return image;
};

/** Photo de l'écran entier : ce que verrait une personne, cadre de la fenêtre compris. */
function desktop(name) {
  if (!SHOTS) return;
  powershell(`Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    [System.Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $image.Save('${resolve(SHOTS, `${name}.png`)}')`);
}

/** Part de points nettement différents entre deux captures. */
const difference = (page, images) =>
  page.evaluate(async (sources) => {
    const [a, b] = await Promise.all(sources.map(async (source) => {
      const image = new Image();
      image.src = `data:image/png;base64,${source}`;
      await image.decode();
      const canvas = new OffscreenCanvas(image.width, image.height).getContext('2d');
      canvas.drawImage(image, 0, 0);
      return canvas.getImageData(0, 0, image.width, image.height).data;
    }));
    let changed = 0;
    for (let i = 0; i < a.length; i += 4) {
      if (Math.max(Math.abs(a[i] - b[i]), Math.abs(a[i + 1] - b[i + 1]), Math.abs(a[i + 2] - b[i + 2])) > 8) changed += 1;
    }
    return changed / (a.length / 4);
  }, images.map((image) => image.toString('base64')));

const facts = async ({ invoke }) => {
  const { settings, accounts, counts, stats, damagedFiles } = await invoke('get_overview');
  const history = await invoke('get_history');
  return {
    seconds: settings.secondsPerGiveaway,
    limit: settings.sessionLimit,
    language: settings.language,
    accounts: accounts.map(({ id, name, connected }) => ({ id, name, connected })),
    counts: [counts.total, counts.active, counts.ended, counts.unknown, counts.queue],
    total: stats.totalParticipations,
    done: stats.doneThisMonth,
    damaged: damagedFiles?.length ?? 0,
    history: history.map(({ code, at, outcome }) => `${code} ${at} ${outcome}`),
  };
};

test('mise à jour : les données de la version publiée sont gardées, puis chaque écran s’affiche', async (t) => {
  const dir = folder(true);
  const old = await open(OLD_APP, dir);
  const before = await facts(old);
  await shot(old.page, '0-version-publiee');
  await old.close();
  assert.equal(before.history.length, 20);
  assert.equal(before.seconds, 13);

  const app = await open(APP, dir);
  const { page } = app;
  await t.test('historique, réglages, compte et concours identiques', async () => {
    assert.deepEqual(await facts(app), before);
  });

  desktop('1-bureau');
  await t.test('police et galaxie affichées', async () => {
    await page.locator('.galaxy .stars').waitFor();
    await page.evaluate(() => document.fonts.ready);
    assert.ok(await page.evaluate(() => [...document.fonts].some((font) => /TASA Orbiter/.test(font.family) && font.status === 'loaded')));
    const drawn = await page.evaluate(() => [...document.querySelectorAll('.galaxy canvas')].map((canvas) => {
      const { data } = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height);
      return data.some((value) => value > 0);
    }));
    assert.deepEqual(drawn, [true, true]);
  });

  for (const [index, name] of ['accueil', 'concours', 'historique', 'parametres'].entries()) {
    await t.test(`${name} : flou dès l'ouverture`, async () => {
      const tabs = page.locator('nav button');
      await tabs.nth(index === 0 ? 1 : 0).click();
      await sleep(400);
      await tabs.nth(index).click();
      const first = await shot(page, `${index + 1}-${name}-ouverture`);
      await sleep(900);
      const settled = await shot(page, `${index + 1}-${name}`);
      assert.match(await page.locator('.content .glass').first().evaluate((panel) => getComputedStyle(panel).backdropFilter), /blur/);
      const share = await difference(page, [first, settled]);
      assert.ok(share < 0.002, `${(share * 100).toFixed(2)} % de l'image change après l'ouverture`);
    });
  }

  await t.test('aucune erreur, et la croix ferme l’application', async () => {
    assert.deepEqual(app.errors, []);
    await app.close();
  });
});

test('premier lancement, sans données', async () => {
  const app = await open(APP, folder(false));
  await shot(app.page, '5-premier-lancement');
  assert.ok(await app.page.locator('.steps').isVisible());
  assert.deepEqual(app.errors, []);
  await app.close();
});
