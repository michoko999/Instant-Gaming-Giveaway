// Traductions : mêmes clés, mêmes {variables} et formes du pluriel lisibles dans toutes les langues.
// Lancer avec `npm test` (Node lit directement les fichiers TypeScript).
import { test } from 'node:test';
import assert from 'node:assert/strict';

const LANGS = ['fr', 'en', 'es', 'de', 'pt', 'it', 'pl'];
const dicts = Object.fromEntries(
  await Promise.all(LANGS.map(async (lang) => [lang, (await import(`../src/lib/i18n/${lang}.ts`))[lang]])),
);
const variables = (text) => [...new Set(Array.from(text.matchAll(/\{(\w+)\}/g), (m) => m[1]))].sort();

for (const lang of LANGS) {
  test(`traductions : ${lang}`, () => {
    assert.deepEqual(Object.keys(dicts[lang]).sort(), Object.keys(dicts.fr).sort());
    for (const [key, text] of Object.entries(dicts[lang])) {
      assert.ok(text.trim(), `${key} est vide`);
      const forms = text.split('|');
      assert.ok(forms.length <= 2, `${key} : « singulier|pluriel », deux formes au plus`);
      for (const form of forms) assert.ok(form.trim(), `${key} : forme vide`);
      assert.deepEqual(variables(text), variables(dicts.fr[key]), `${key} : variables différentes du français`);
    }
  });
}
