<script module lang="ts">
  import type { HistoryEntry } from '../lib/api';
  // Dernier historique affiché : l'écran s'ouvre rempli, puis se met à jour.
  let shown: { account: string | undefined; entries: HistoryEntry[] } | null = null;
</script>

{#snippet count(text: string, n: number)}
  {text.split(String(n))[0]}<strong>{n}</strong>{text.split(String(n))[1]}
{/snippet}

<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import MonthChart from '../lib/MonthChart.svelte';
  import { api, type Outcome } from '../lib/api';
  import { accountName, activeAccount, app, clockTime, dateTime, fail, shortMessage, t, toast } from '../lib/state.svelte';

  const known = shown?.account === activeAccount()?.id ? shown?.entries : undefined;
  let entries = $state<HistoryEntry[]>(known ?? []);
  // Gains repérés (tous comptes), du plus récent au plus ancien.
  const wins = $derived([...(app.overview?.meta.wins ?? [])].reverse());
  const accountOf = (id: string) => (app.overview?.accounts ?? []).find((a) => a.id === id);
  let loaded = $state(known !== undefined);

  // Historique du compte actif : rechargé quand on change de compte.
  const accountId = $derived(activeAccount()?.id);
  $effect(() => {
    const account = accountId;
    api
      .history(1000)
      .then((list) => {
        entries = list;
        shown = { account, entries: list };
      })
      .catch(fail)
      .finally(() => (loaded = true));
  });

  const groups = $derived.by(() => {
    const map = new Map<string, HistoryEntry[]>();
    for (const e of entries) {
      const day = new Date(e.at).toLocaleDateString(app.lang, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
      const list = map.get(day) ?? [];
      list.push(e);
      map.set(day, list);
    }
    return [...map.entries()];
  });

  const stats = $derived(app.overview?.stats);

  async function exportCsv() {
    try {
      const path = await api.exportHistory();
      if (path) toast(t('hist.exported', { path }));
    } catch (e) {
      fail(e);
    }
  }

  const total = $derived(stats?.totalParticipations ?? 0);
  const month = $derived(stats?.thisMonth ?? 0);
  const left = $derived(app.overview?.counts.queue ?? 0);

  const tag: Record<Outcome, string> = {
    participated: '',
    opened: '',
    already: 'tag-todo',
    captcha: 'tag-coral',
    login: 'tag-coral',
    error: 'tag-coral',
    ended: 'tag-ended',
    skipped: 'tag-ended',
  };
</script>

<div class="page">
  <header class="head">
    <div>
      <h1>{t('hist.title')}</h1>
      <p class="muted">
        {@render count(t('hist.total', { n: total }), total)},
        {@render count(t('hist.month', { n: month }), month)},
        {@render count(t('hist.remaining', { n: left }), left)}
      </p>
    </div>
    <button type="button" class="btn btn-sm" onclick={exportCsv} disabled={entries.length === 0}>
      <Icon name="download" size={16} />{t('hist.export')}
    </button>
  </header>

  {#if wins.length > 0}
    <section class="wins glass" aria-labelledby="wins-title">
      <h2 id="wins-title" class="label">{t('win.history')}</h2>
      {#each wins as w (w.account + w.code + (w.productUrl ?? '') + w.detectedAt)}
        <div class="win">
          <span class="trophy"><Icon name="trophy" size={20} /></span>
          <span class="what">
            <span class="game">{w.product ?? t('win.someGame')}</span>
            <span class="faint small detail">
              <span class="code">{w.code}</span><span>{accountName(accountOf(w.account))}</span><span>{dateTime(w.detectedAt)}</span>
            </span>
          </span>
          {#if w.productUrl}
            <button type="button" class="btn btn-sm btn-quiet" onclick={() => w.productUrl && api.openExternal(w.productUrl).catch(fail)}>
              <Icon name="external" size={14} />{t('win.see')}
            </button>
          {/if}
        </div>
      {/each}
    </section>
  {/if}

  {#if stats && stats.totalParticipations > 0}
    <MonthChart data={stats.monthly} />
  {/if}

  {#if loaded && entries.length === 0}
    <p class="faint empty">{t('hist.empty')}</p>
  {/if}

  {#if groups.length > 0}
    <div class="log glass">
      {#each groups as [day, list] (day)}
        <section>
          <h2 class="label">{day}</h2>
          {#each list as e (e.at + e.code)}
            <div class="item">
              <span class="faint small time">{clockTime(e.at)}</span>
              <span class="code">{e.code}</span>
              <span class="result">
                <span class="tag {tag[e.outcome]}">{t(`outcome.${e.outcome}`)}</span>
                {#if e.message}<span class="faint small">{shortMessage(e.message)}</span>{/if}
              </span>
              <span class="faint small">{e.mode === 'auto' ? t('hist.auto') : t('hist.manual')}</span>
            </div>
          {/each}
        </section>
      {/each}
    </div>
  {/if}
</div>

<style>
  .page {
    max-width: 1000px;
    margin: 0 auto;
    padding: 8px 30px 40px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .head p {
    margin: 4px 0 0;
  }
  strong {
    font-weight: 600;
    color: var(--ink);
  }
  .wins {
    padding: 16px 20px 8px;
    border-color: color-mix(in srgb, var(--accent) 40%, transparent);
  }
  .win {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 10px 0;
  }
  .win + .win {
    border-top: 1px solid var(--line);
  }
  .trophy {
    flex: none;
    display: inline-flex;
    color: var(--accent);
  }
  .win .what {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .game {
    font-weight: 500;
  }
  .detail {
    display: flex;
    flex-wrap: wrap;
    column-gap: 14px;
  }
  .log {
    padding: 0 20px 8px;
  }
  .log h2 {
    padding: 18px 0 10px;
    color: var(--ink);
  }
  .log h2::first-letter {
    text-transform: uppercase;
  }
  .log section + section h2 {
    padding-top: 28px;
  }
  .item {
    display: grid;
    grid-template-columns: 84px minmax(0, 1fr) minmax(0, 1.6fr) auto;
    align-items: center;
    gap: 14px;
    min-height: 44px;
    padding: 4px 0;
    border-top: 1px solid var(--line);
  }
  .item .code {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .result {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    column-gap: 14px;
  }
  /* Chiffres de même largeur : les heures s'alignent. */
  .time {
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .small {
    font-size: 13px;
  }
  .empty {
    text-align: center;
    padding: 40px 0;
    margin: 0;
  }
</style>
