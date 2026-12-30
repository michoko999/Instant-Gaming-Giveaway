<script lang="ts">
  import Avatar from '../lib/Avatar.svelte';
  import Galaxy from '../lib/Galaxy.svelte';
  import Icon from '../lib/Icon.svelte';
  import { api } from '../lib/api';
  import { accountName, activeAccount, app, duration, fail, loadGiveaways, monthStars, refresh, t } from '../lib/state.svelte';

  const s = $derived(app.summary ?? app.overview?.meta.lastSession ?? null);
  const seconds = $derived(
    s?.startedAt && s?.finishedAt ? (new Date(s.finishedAt).getTime() - new Date(s.startedAt).getTime()) / 1000 : 0,
  );
  const detail = $derived({
    total: s ? s.participated + s.already + s.opened + s.ended + s.errors + s.skipped + s.pending.length : 0,
    duration: duration(seconds),
    already: s?.already ?? 0,
    pending: s?.pending.length ?? 0,
  });
  const manualOnly = $derived(s ? s.mode === 'manual' && s.participated === 0 : false);

  // Après une série « tous les comptes » : résultats par compte.
  const perAccount = $derived(
    app.multiResults.map((r) => ({ ...r, account: (app.overview?.accounts ?? []).find((a) => a.id === r.id) })),
  );

  /** Ouvre la page d'un concours, avec le compte concerné. */
  async function open(code: string, accountId?: string) {
    try {
      if (accountId && activeAccount()?.id !== accountId) {
        await api.switchAccount(accountId);
        await refresh();
      }
      await api.openGiveaway(code);
    } catch (e) {
      fail(e);
    }
  }

  async function goHome() {
    await refresh().catch(() => {});
    app.screen = 'home';
  }

  const stars = $derived(monthStars());
  $effect(() => {
    if (app.overview) loadGiveaways().catch(() => {});
  });
</script>

{#if s}
  <div class="page">
    <section class="stage">
    <div class="map">
      <Galaxy {stars} label={t('recap.detail', detail)} />
    </div>

    <div class="text">
      <img src="/panda.png" alt="" class="panda" />
      <div class="head">
        <h1 class="title-xl">
          <span>{s.stopped ? t('recap.stoppedA') : t('recap.titleA')}</span>
          {#if manualOnly}
            {t('recap.openedB', { n: s.opened })} {t('recap.openedC')}
          {:else}
            {t('recap.titleB', { n: s.participated })} {t('recap.titleC', { n: s.participated })}
          {/if}
        </h1>
        <p class="muted">{t('recap.detail', detail)}</p>
      </div>

      {#if s.stopReason}
        <p class="notice glass">
          <Icon name="shield" size={18} />
          <span>{t(s.stopReason === 'warning' ? 'recap.stopWarning' : s.stopReason === 'captcha' ? 'recap.stopCaptcha' : 'recap.stopErrors')}</span>
        </p>
      {:else if s.limited > 0 && !s.stopped}
        <p class="notice glass">
          <Icon name="shield" size={18} />
          <span>{t('recap.limited', { n: s.limited })}</span>
        </p>
      {/if}

      {#if perAccount.length > 0}
        <section class="accounts glass" aria-label={t('multi.results')}>
          {#each perAccount as r (r.id)}
            <div class="acc">
              <Avatar account={r.account} size={30} />
              <span class="name">{accountName(r.account)}</span>
              <span class="muted small">
                {t('multi.result', { n: r.summary.participated, already: r.summary.already })}{r.summary.stopped ? ` (${t('multi.stopped')})` : ''}
              </span>
            </div>
          {/each}
        </section>
        {#each perAccount as r (r.id)}
          {#each r.summary.pending as code (r.id + code)}
            <section class="pending glass">
              <span class="coral"><Icon name="alert" size={20} /></span>
              <span class="what">
                <span class="code">{code}</span>
                <span class="muted small">{accountName(r.account)}</span>
                <span class="muted small">{t('recap.pendingHint')}</span>
              </span>
              <button type="button" class="btn btn-coral" onclick={() => open(code, r.id)}>{t('recap.openPage')}</button>
            </section>
          {/each}
        {/each}
      {:else}
        {#each s.pending as code (code)}
          <section class="pending glass">
            <span class="coral"><Icon name="alert" size={20} /></span>
            <span class="what">
              <span class="code">{code}</span>
              <span class="muted small">{t('recap.pendingHint')}</span>
            </span>
            <button type="button" class="btn btn-coral" onclick={() => open(code)}>{t('recap.openPage')}</button>
          </section>
        {/each}
      {/if}

      <div class="row">
        <button type="button" class="btn btn-primary btn-lg" onclick={goHome}>{t('recap.home')}</button>
        <button type="button" class="btn btn-lg" onclick={() => (app.screen = 'history')}>{t('recap.history')}</button>
      </div>
    </div>
    </section>
  </div>
{/if}

<style>
  .page {
    max-width: 1440px;
    min-height: 100%;
    margin: 0 auto;
    padding: 32px 46px;
    display: flex;
    flex-direction: column;
  }
  .panda {
    /* Taille réelle de l'image : elle serait floue en plus grand. */
    width: 84px;
    height: 84px;
    border-radius: 50%;
    background: #fff;
    object-fit: cover;
  }
  .head {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  h1 {
    font-size: clamp(38px, 4.4vw, 56px);
  }
  h1 span {
    display: block;
  }
  .head p {
    margin: 0;
    font-size: 16px;
  }
  .accounts {
    width: 100%;
    padding: 6px 20px;
    display: flex;
    flex-direction: column;
  }
  .acc {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 0;
  }
  .acc + .acc {
    border-top: 1px solid var(--line);
  }
  .acc .name {
    flex: 1;
    font-weight: 500;
  }
  .notice {
    margin: 0;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 14px 20px;
  }
  .notice :global(svg) {
    color: var(--accent);
  }
  .pending {
    width: 100%;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 14px;
    padding: 12px 12px 12px 20px;
    border-color: color-mix(in srgb, var(--coral) 30%, transparent);
    background: color-mix(in srgb, var(--coral) 9%, rgba(10, 14, 32, 0.6));
  }
  .coral {
    color: var(--coral);
    display: flex;
  }
  .what {
    flex: 1;
    min-width: 160px;
    display: flex;
    flex-direction: column;
    line-height: 1.4;
  }
  .small {
    font-size: 14px;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }
</style>
