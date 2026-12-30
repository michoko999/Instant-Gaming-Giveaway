<script lang="ts">
  import Galaxy from '../lib/Galaxy.svelte';
  import Icon from '../lib/Icon.svelte';
  import Slider from '../lib/Slider.svelte';
  import { api } from '../lib/api';
  import {
    ackWins,
    activeAccount,
    app,
    duration,
    fail,
    loadGiveaways,
    minDelay,
    monthStars,
    multiCandidates,
    refresh,
    saveSettings,
    since,
    startAllAccounts,
    startSession,
    stopCheck,
    t,
    updateLists,
    winText,
    SAFE_MIN_DELAY,
  } from '../lib/state.svelte';

  const o = $derived(app.overview);
  const counts = $derived(o?.counts);
  const settings = $derived(o?.settings);
  const connected = $derived(activeAccount()?.connected ?? false);
  const queue = $derived(counts?.queue ?? 0);
  const busy = $derived(app.syncing || app.checking);
  const last = $derived(o?.meta.lastSession ?? null);

  const min = $derived(minDelay(settings));
  let seconds = $state(SAFE_MIN_DELAY);
  $effect(() => {
    seconds = settings?.secondsPerGiveaway ?? SAFE_MIN_DELAY;
  });

  // Estimation d'une session automatique (avec la limite par session).
  const estimate = $derived.by(() => {
    const limit = settings?.sessionLimit ?? 0;
    const count = limit > 0 ? Math.min(queue, limit) : queue;
    return count * (Math.max(seconds, min) + 3);
  });
  const monthDone = $derived(o?.stats.doneThisMonth ?? 0);
  const monthTotal = $derived(monthDone + queue);

  const headline = $derived.by(() => {
    if (queue > 0) return { a: t('home.titleA', { n: queue }), b: t('home.titleB') };
    if ((counts?.active ?? 0) > 0) return { a: t('home.doneA'), b: t('home.doneB') };
    return { a: t('home.emptyA'), b: t('home.emptyB') };
  });

  const lead = $derived.by(() => {
    if (queue === 0) return (counts?.active ?? 0) > 0 ? t('home.leadDone') : t('home.leadEmpty');
    return connected ? t('home.leadAuto') : t('home.connectHint');
  });

  // La galaxie suit la liste des concours, relue à chaque changement des compteurs.
  const stars = $derived(monthStars());
  $effect(() => {
    if (o) loadGiveaways().catch(() => {});
  });

  // Gains pas encore vus, et bandeau « nouveau mois » (une fois par mois, si rien n'est encore fait).
  const unseenWins = $derived((o?.meta.wins ?? []).filter((w) => !w.seen));
  const firstWin = $derived(unseenWins[0]);
  const thisMonth = $derived(o?.stats.monthly.at(-1)?.month);
  const showMonth = $derived(
    queue > 0 && (o?.stats.doneThisMonth ?? 0) === 0 && (o?.stats.totalParticipations ?? 0) > 0 && o?.meta.seenMonth !== thisMonth,
  );
  async function dismissMonth() {
    try {
      await api.dismissMonth();
      await refresh();
    } catch (e) {
      fail(e);
    }
  }

  // Tous les comptes d'un coup : à partir de deux comptes connectés qui ont des concours à faire.
  const multi = $derived(multiCandidates());

  const syncLine = $derived(
    o?.meta.lastSync ? t('home.synced', { when: since(o.meta.lastSync), n: counts?.total ?? 0 }) : t('home.neverSynced'),
  );
</script>

<div class="page">
  {#if firstWin}
    <section class="banner win glass" role="status">
      <span class="badge"><Icon name="trophy" size={24} /></span>
      <span class="what">
        <strong>{unseenWins.length > 1 ? t('win.titleMany', { n: unseenWins.length }) : t('win.title')}</strong>
        {#each unseenWins.slice(0, 3) as w (w.account + w.code + (w.productUrl ?? ''))}
          <span class="muted small">{winText(w)}</span>
        {/each}
        <span class="faint small">{t('win.hint')}</span>
      </span>
      {#if firstWin.productUrl}
        <button type="button" class="btn btn-sm" onclick={() => firstWin?.productUrl && api.openExternal(firstWin.productUrl).catch(fail)}>
          <Icon name="external" size={14} />{t('win.see')}
        </button>
      {/if}
      <button type="button" class="btn btn-sm btn-primary" onclick={ackWins}>{t('win.ok')}</button>
    </section>
  {/if}

  {#if showMonth}
    <section class="banner glass" role="status">
      <span class="badge moon"><Icon name="moon" size={24} /></span>
      <span class="what">
        <strong>{t('month.title')}</strong>
        <span class="muted small">{t('month.text', { n: queue })}</span>
      </span>
      <button type="button" class="btn btn-sm btn-quiet icon-btn" aria-label={t('common.close')} onclick={dismissMonth}>
        <Icon name="close" size={14} />
      </button>
    </section>
  {/if}

  <section class="stage">
    <div class="map">
      <Galaxy {stars} label={`${t('galaxy.done', { n: monthDone })}, ${t('galaxy.todo', { n: queue })}`} />
    </div>

    <div class="text">
      <h1 class="title-xl">{headline.a} {headline.b}</h1>
      <p class="muted lead">{lead}</p>

      {#if queue > 0}
        <div class="row">
          {#if connected}
            <button type="button" class="btn btn-primary btn-lg" onclick={() => startSession('auto')} disabled={busy}>
              <Icon name="play" size={16} />
              {t('home.startAuto')}
            </button>
          {:else}
            <button type="button" class="btn btn-primary btn-lg" onclick={() => (app.screen = 'settings')}>
              <Icon name="login" />
              {t('home.connect')}
            </button>
          {/if}
          <button type="button" class="btn btn-lg" onclick={() => startSession('manual')} disabled={busy}>
            {t('home.startManual')}
          </button>
        </div>
        <span class="faint small">{t('home.estimate', { duration: duration(estimate) })}</span>
      {/if}

      <div class="more">
        {#if queue > 0 && multi.length >= 2}
          <button type="button" class="btn btn-quiet" onclick={startAllAccounts} disabled={busy}>
            <Icon name="users" size={16} />{t('home.startAll', { n: multi.length })}
          </button>
        {/if}
        <div class="sync">
          <button type="button" class="btn btn-quiet refresh" onclick={() => updateLists('all')} disabled={busy}>
            <span class:spin={busy} class="spin-wrap"><Icon name="refresh" size={16} /></span>
            {#if app.checking && app.check}
              {t('home.checking', { done: app.check.done, total: app.check.total })}
            {:else if busy}
              {t('home.refreshing')}
            {:else}
              {t('home.refresh')}
            {/if}
          </button>
          {#if app.checking}
            <button type="button" class="btn btn-quiet refresh" onclick={stopCheck}>
              <Icon name="stop" size={16} />{t('check.stop')}
            </button>
          {:else if !busy}
            <span class="faint small">{syncLine}</span>
          {/if}
        </div>
      </div>
    </div>

    {#if stars.length > 0}
      <div class="legend">
        <p class="muted small">{t('galaxy.hint')}</p>
        <p><span class="tag">{t('galaxy.tipDone')}</span><span class="tag tag-todo">{t('galaxy.tipTodo')}</span></p>
      </div>
    {/if}
  </section>

  <div class="cells glass">
    <section class="cell">
      <h2 class="label">{t('home.lastSession')}</h2>
      {#if last?.finishedAt}
        <p class="value">{since(last.finishedAt)}</p>
        <p class="muted small">{t('home.lastSessionDetail', { n: last.participated + last.opened, e: last.errors })}</p>
      {:else}
        <p class="value">{t('home.noSession')}</p>
      {/if}
    </section>

    <section class="cell">
      <label class="label" for="home-rhythm">{t('home.rhythm')}</label>
      <p class="value">{seconds} s {t('home.perGiveaway')}</p>
      <Slider id="home-rhythm" {min} max={15} bind:value={seconds} onchange={() => saveSettings({ secondsPerGiveaway: Number(seconds) })} />
    </section>

    <section class="cell" title={t('home.monthHint')}>
      <h2 class="label">{t('home.month')}</h2>
      <p class="value">{t('home.monthDone', { done: monthDone, total: monthTotal })}</p>
      <div class="meter" role="progressbar" aria-valuemin="0" aria-valuemax={monthTotal} aria-valuenow={monthDone} aria-label={t('home.month')}>
        <span style="width:{monthTotal > 0 ? (monthDone / monthTotal) * 100 : 0}%"></span>
      </div>
    </section>
  </div>
</div>

<style>
  .page {
    max-width: 1440px;
    min-height: 100%;
    margin: 0 auto;
    padding: 8px 46px 40px;
    display: flex;
    flex-direction: column;
    gap: 24px;
  }
  .banner {
    position: relative;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 14px 16px 14px 20px;
    animation: igopen 0.2s ease-out;
  }
  .banner .what {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .banner strong {
    font-weight: 600;
  }
  .badge {
    flex: none;
    display: inline-flex;
    color: var(--accent);
  }
  .badge.moon {
    color: var(--blue);
  }
  .win {
    border-color: color-mix(in srgb, var(--accent) 50%, transparent);
  }
  .lead {
    margin: 0;
    max-width: 440px;
    font-size: 16px;
    text-wrap: pretty;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }
  /* Actions secondaires : leur icône s'aligne sur le bord du texte au-dessus. */
  .more {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    margin-left: -12px;
  }
  .more .btn {
    height: 38px;
    padding: 0 12px;
  }
  .sync .btn {
    padding-right: 6px;
  }
  .sync {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    column-gap: 2px;
  }
  .sync > span {
    padding-left: 12px;
  }
  .spin-wrap {
    display: inline-flex;
  }
  .legend {
    position: absolute;
    right: 0;
    bottom: 0;
    max-width: 300px;
    text-align: right;
    pointer-events: none;
  }
  .legend p {
    margin: 0;
  }
  .legend .tag + .tag {
    margin-left: 18px;
  }
  .legend .small {
    margin-bottom: 6px;
    text-wrap: balance;
  }
  .cell {
    display: grid;
    grid-template-columns: auto 1fr;
    align-content: center;
    grid-template-rows: auto 24px;
    align-items: center;
    gap: 4px 16px;
    padding: 13px 22px;
  }
  .cell p {
    margin: 0;
  }
  .cell > :global(:last-child:not(.value)) {
    grid-column: 1 / -1;
  }
  .value {
    font-weight: 500;
    text-align: right;
  }
  .value::first-letter {
    text-transform: uppercase;
  }
  .small {
    font-size: 14px;
  }
  @media (max-width: 980px) {
    .legend {
      display: none;
    }
  }
  @media (max-width: 860px) {
    .cells {
      grid-auto-flow: row;
    }
    .cells > * + * {
      border-left: 0;
      border-top: 1px solid var(--line);
    }
  }
</style>
