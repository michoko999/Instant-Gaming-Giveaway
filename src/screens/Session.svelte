<script lang="ts">
  import Avatar from '../lib/Avatar.svelte';
  import Galaxy from '../lib/Galaxy.svelte';
  import Icon from '../lib/Icon.svelte';
  import { api, type Outcome, type SessionAction } from '../lib/api';
  import {
    accountName,
    activeAccount,
    app,
    clockTime,
    controlSession as control,
    duration,
    endMulti,
    fail,
    monthStars,
    nextAccountNow,
    shortMessage,
    t,
  } from '../lib/state.svelte';

  const s = $derived(app.session);
  const manual = $derived(s?.mode === 'manual');
  const paused = $derived(s?.state === 'paused');
  const needsLogin = $derived(s?.state === 'login');

  function showPage() {
    api.showIgWindow().catch(fail);
  }

  // Raccourcis clavier : Espace = pause / reprise, Échap = arrêter, → = passer.
  function keys(event: KeyboardEvent) {
    if (!s || event.ctrlKey || event.altKey || event.metaKey) return;
    const target = event.target as HTMLElement | null;
    if (target && (target.closest('input, textarea, select') || target.isContentEditable)) return;
    // Une touche gardée enfoncée ne compte qu'une fois (sinon « → » passerait toute la liste).
    const act = (action: SessionAction) => {
      event.preventDefault();
      if (!event.repeat) control(action);
    };
    if (event.key === ' ' || event.code === 'Space') act(paused || needsLogin ? 'resume' : 'pause');
    else if (event.key === 'Escape') act('stop');
    else if (event.key === 'ArrowRight') act('skip');
  }

  // Série « tous les comptes » : compte en cours, compte suivant pendant la pause.
  const run = $derived(app.multi);
  const accountOf = (id: string | undefined) => (app.overview?.accounts ?? []).find((a) => a.id === id);
  const nextAccount = $derived(run ? accountOf(run.ids[run.index + 1]) : undefined);
  const lastResult = $derived(run?.results.at(-1));

  const icon: Record<Outcome, 'check' | 'minus-circle' | 'alert' | 'skip' | 'external'> = {
    participated: 'check',
    already: 'minus-circle',
    opened: 'external',
    captcha: 'alert',
    login: 'alert',
    ended: 'minus-circle',
    skipped: 'skip',
    error: 'alert',
  };
  const tone: Record<Outcome, string> = {
    participated: 'var(--accent)',
    already: 'var(--blue)',
    opened: 'var(--accent)',
    captcha: 'var(--coral)',
    login: 'var(--coral)',
    ended: 'var(--faint)',
    skipped: 'var(--faint)',
    error: 'var(--coral)',
  };

  const sent = $derived((s?.participated ?? 0) + (manual ? (s?.opened ?? 0) : 0));

  // Chaque étoile s'allume dès que son concours est fait.
  const stars = $derived(monthStars());
</script>

<svelte:window onkeydown={keys} />

{#if run && run.waiting !== null}
  <div class="page interlude">
    <section class="pause-card glass" aria-live="polite">
      <span class="muted">{t('multi.step', { n: run.index + 1, total: run.ids.length })}</span>
      <h1>
        {t('multi.doneA', { name: accountName(accountOf(lastResult?.id)) })}
        {t('multi.doneB', { n: lastResult?.summary.participated ?? 0 })}
      </h1>
      <div class="next">
        <Avatar account={nextAccount} size={44} />
        <span class="muted">{t('multi.next', { name: accountName(nextAccount), n: run.waiting })}</span>
      </div>
      <div class="row">
        <button type="button" class="btn btn-primary" onclick={nextAccountNow}><Icon name="next" size={16} />{t('multi.nextNow')}</button>
        <button type="button" class="btn btn-quiet" onclick={endMulti}><Icon name="stop" size={14} />{t('multi.stop')}</button>
      </div>
    </section>
  </div>
{:else if s}
  <div class="page">
    <header class="top">
      <div class="title">
        <img src="/panda.png" alt="" class="logo" />
        <span class="name">{manual ? t('session.titleManual') : t('session.titleAuto')}</span>
        <span class="state" class:warn={needsLogin} class:still={paused}>
          <span class="dot" class:pulse={!paused && !needsLogin}></span>
          {needsLogin ? t('session.login') : paused ? t('session.paused') : t('session.running')}
        </span>
        {#if !manual && app.overview?.settings.safeMode}
          <span class="safe"><Icon name="shield" size={14} />{t('session.safe')}</span>
        {/if}
        {#if (app.overview?.accounts.length ?? 0) > 1}
          <span class="for">
            <Avatar account={activeAccount()} size={22} />{accountName(activeAccount())}
            {#if run}<span class="faint">{t('multi.step', { n: run.index + 1, total: run.ids.length })}</span>{/if}
          </span>
        {/if}
      </div>
      <div class="row">
        {#if paused || needsLogin}
          <button type="button" class="btn" onclick={() => control('resume')}><Icon name="play" size={14} />{t('session.resume')}</button>
        {:else}
          <button type="button" class="btn" onclick={() => control('pause')}><Icon name="pause" size={14} />{t('session.pause')}</button>
        {/if}
        <button type="button" class="btn btn-quiet" onclick={() => control('stop')}><Icon name="stop" size={14} />{t('session.stop')}</button>
      </div>
    </header>

    {#if needsLogin}
      <div class="banner glass">
        <Icon name="alert" />
        <span>{t('session.loginBanner')}</span>
        <button type="button" class="btn btn-sm" onclick={showPage}>{t('session.showPage')}</button>
        <button type="button" class="btn btn-sm btn-coral" onclick={() => control('resume')}>{t('session.resume')}</button>
      </div>
    {/if}

    <div class="body">
      <section class="progress" aria-label={t('session.current')}>
        <div class="map">
          <Galaxy {stars} label={`${s.index} / ${s.total}`} />
        </div>

        <div class="current">
          <span class="muted">{manual ? t('session.currentManual') : t('session.current')}</span>
          <h1 class="code">
            {s.current ?? t('session.starting')}
            {#if s.current && !paused}
              <span class="dots" aria-hidden="true"><span class="pulse"></span><span class="pulse d2"></span><span class="pulse d3"></span></span>
            {/if}
          </h1>
          <div class="meter" role="progressbar" aria-valuemin="0" aria-valuemax={s.total} aria-valuenow={s.index} aria-label={t('session.current')}>
            <span style="width:{s.total > 0 ? (s.index / s.total) * 100 : 0}%"></span>
          </div>
          <div class="between">
            <span><strong>{s.index}</strong> {t('ring.of', { n: s.total })}</span>
            {#if manual && s.countdown !== null}
              <span class="muted">{t('session.countdown', { n: s.countdown })}</span>
            {:else}
              <span class="muted">{t('session.remaining', { duration: duration(s.remainingSecs) })}</span>
            {/if}
          </div>
          <div class="between">
            <ul class="tally">
              <li class="tag">{t('session.participated', { n: sent })}</li>
              <li class="tag tag-todo">{t('session.already', { n: s.already })}</li>
              {#if s.pending > 0}<li class="tag tag-coral">{s.pending} {t('session.pending')}</li>{/if}
            </ul>
            <div class="row">
              <button type="button" class="btn btn-sm btn-quiet" onclick={() => control('skip')}><Icon name="skip" size={14} />{t('session.skip')}</button>
              {#if manual}
                <button type="button" class="btn btn-primary" onclick={() => control('next')}><Icon name="next" size={16} />{t('session.next')}</button>
              {/if}
            </div>
          </div>
        </div>
      </section>

      <section class="journal glass" aria-labelledby="journal-title">
        <div class="between">
          <h2 id="journal-title">{t('session.journal')}</h2>
          <button type="button" class="btn btn-sm" onclick={showPage}><Icon name="eye" size={16} />{t('session.showPage')}</button>
        </div>
        <ol>
          {#each app.logs as entry (entry.at + entry.code)}
            <li>
              <span class="time">{clockTime(entry.at)}</span>
              <span class="ico" style="color:{tone[entry.outcome]}"><Icon name={icon[entry.outcome]} /></span>
              <span class="what">
                <span class="code">{entry.code}</span>
                <span class="small" style="color:{entry.outcome === 'captcha' || entry.outcome === 'error' ? 'var(--coral)' : 'var(--muted)'}">
                  {t(`outcome.${entry.outcome}`)}{entry.message ? ` (${shortMessage(entry.message)})` : ''}
                </span>
              </span>
            </li>
          {:else}
            <li class="faint small">{t('session.starting')}</li>
          {/each}
        </ol>
        <p class="faint small note">{t('session.pendingNote')}</p>
        <p class="faint small note keys">{t('session.keys')}</p>
      </section>
    </div>
  </div>
{/if}

<style>
  .interlude {
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .pause-card {
    max-width: 560px;
    padding: 36px 40px;
    border-radius: 20px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .pause-card h1 {
    font-size: 34px;
    line-height: 1.1;
  }
  .next {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .keys {
    margin-top: 2px;
  }
  .for {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 14px;
    color: var(--muted);
  }
  .page {
    max-width: 1320px;
    margin: 0 auto;
    padding: 20px 30px 36px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-height: 100%;
  }
  .top {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
  }
  .title {
    display: flex;
    align-items: center;
    gap: 14px;
  }
  .logo {
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: #fff;
    object-fit: cover;
  }
  .name {
    font-size: 19px;
    font-weight: 600;
    letter-spacing: -0.02em;
    line-height: 1;
  }
  .state {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    height: 28px;
    padding: 0 12px;
    border-radius: var(--r-small);
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
    font-size: 14px;
    font-weight: 500;
  }
  .state .dot {
    width: 7px;
    height: 7px;
    background: currentColor;
  }
  .state.warn {
    background: color-mix(in srgb, var(--coral) 16%, transparent);
    color: var(--coral);
  }
  .state.still {
    background: var(--groove);
    color: var(--muted);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .safe {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 14px;
    color: var(--muted);
  }
  .banner {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    padding: 12px 14px 12px 20px;
    border-color: color-mix(in srgb, var(--coral) 35%, transparent);
    background: color-mix(in srgb, var(--coral) 10%, rgba(12, 15, 38, 0.6));
    color: var(--coral);
  }
  .banner span {
    flex: 1;
    min-width: 240px;
    color: var(--ink);
  }
  .body {
    flex: 1;
    display: flex;
    flex-wrap: wrap;
    align-items: stretch;
    gap: 24px 48px;
  }
  .progress {
    flex: 1 1 460px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .map {
    flex: 1;
    min-height: clamp(170px, 34vh, 300px);
    margin: 0 -20px;
  }
  .current {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .current .code {
    display: flex;
    align-items: center;
    gap: 14px;
    margin-bottom: 4px;
    font-size: 40px;
    font-weight: 600;
    line-height: 1.1;
    letter-spacing: -0.005em;
    overflow-wrap: anywhere;
  }
  strong {
    font-weight: 600;
  }
  .tally {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px 20px;
  }
  .dots {
    display: inline-flex;
    gap: 4px;
  }
  .dots span {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--accent);
  }
  .dots .d2 {
    animation-delay: 0.2s;
  }
  .dots .d3 {
    animation-delay: 0.4s;
  }
  .journal {
    flex: 1 1 440px;
    align-self: stretch;
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 20px 24px;
    min-height: 420px;
    max-height: calc(100vh - 130px);
  }
  .between {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: 6px 12px;
  }
  h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    flex: 1;
    overflow-y: auto;
  }
  ol li {
    display: flex;
    align-items: center;
    gap: 14px;
    min-height: 56px;
    border-bottom: 1px solid var(--line);
  }
  .time {
    min-width: 64px;
    font-size: 13px;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    color: var(--faint);
  }
  .ico {
    width: 22px;
    display: flex;
    justify-content: center;
  }
  .what {
    flex: 1;
    display: flex;
    flex-direction: column;
    line-height: 1.35;
    min-width: 0;
  }
  .small {
    font-size: 13px;
  }
  .note {
    margin: 0;
  }
</style>
