<script lang="ts">
  import { untrack } from 'svelte';
  import Galaxy from '../lib/Galaxy.svelte';
  import Icon from '../lib/Icon.svelte';
  import Slider from '../lib/Slider.svelte';
  import type { Star } from '../lib/galaxy';
  import { api, type SessionMode } from '../lib/api';
  import { activeAccount, app, duration, fail, minDelay, saveSettings, stopCheck, t, updateLists, SAFE_MIN_DELAY } from '../lib/state.svelte';

  type Step = 'connect' | 'waiting' | 'check' | 'ready';
  let step = $state<Step>('connect');
  let verifying = $state(false);
  let notConnected = $state(false);
  let mode = $state<SessionMode>('auto');
  let seconds = $state(app.overview?.settings.secondsPerGiveaway ?? SAFE_MIN_DELAY);
  const min = $derived(minDelay(app.overview?.settings));

  const stepIndex = $derived(step === 'connect' || step === 'waiting' ? 0 : step === 'check' ? 1 : 2);
  const connected = $derived(activeAccount()?.connected ?? false);
  const counts = $derived(app.overview?.counts);
  const estimate = $derived.by(() => {
    const queue = counts?.queue ?? 0;
    const pace = Math.max(seconds, min);
    if (mode === 'manual') return queue * pace;
    const limit = app.overview?.settings.sessionLimit ?? 0;
    const count = limit > 0 ? Math.min(queue, limit) : queue;
    return count * (pace + 3);
  });

  async function login() {
    try {
      await api.openLogin();
      step = 'waiting';
      notConnected = false;
    } catch (e) {
      fail(e);
    }
  }

  async function verify() {
    verifying = true;
    notConnected = false;
    try {
      const ok = await api.verifyLogin();
      if (ok) {
        await goCheck();
      } else {
        notConnected = true;
      }
    } catch (e) {
      fail(e);
    } finally {
      verifying = false;
    }
  }

  async function skipAccount() {
    mode = 'manual';
    await saveSettings({ mode: 'manual' });
    await goCheck();
  }

  async function goCheck() {
    step = 'check';
    await updateLists('all');
    mode = activeAccount()?.connected ? 'auto' : 'manual';
    step = 'ready';
  }

  async function finish() {
    await saveSettings({ onboardingDone: true, mode, secondsPerGiveaway: seconds });
    app.screen = 'home';
  }

  const steps = ['onb.step1', 'onb.step2', 'onb.step3'] as const;

  // La galaxie se remplit pendant la première vérification : une étoile par concours ouvert.
  let found = $state<Star[]>([]);
  $effect(() => {
    const check = app.check;
    if (check?.status !== 'active') return;
    untrack(() => {
      if (!found.some((star) => star.code === check.code)) found.push({ code: check.code, state: 'todo' });
    });
  });
</script>

<div class="page">
  <section class="stage">
    <div class="map">
      <Galaxy stars={found} grow label={t('legend.active', { n: found.length })} />
    </div>
    <div class="text">
      <ol class="steps" aria-label={t('onb.steps')}>
        {#each steps as key, i (key)}
          <li aria-current={i === stepIndex ? 'step' : undefined} class:done={i < stepIndex}>
            <span class="num">
              {#if i < stepIndex}<Icon name="check" size={13} />{:else}{i + 1}{/if}
            </span>
            {t(key)}
          </li>
        {/each}
      </ol>

      {#if step === 'connect' || step === 'waiting'}
        <div class="head">
          <h1 class="title-xl">{t('onb.titleA')} {t('onb.titleB')}</h1>
          <p class="muted lead">{t('onb.lead')}</p>
        </div>

        {#if step === 'connect'}
          <div class="actions">
            <button type="button" class="btn btn-primary btn-lg" onclick={login}>
              <Icon name="login" />
              {t('onb.login')}
            </button>
            <button type="button" class="btn btn-quiet" onclick={skipAccount}>{t('onb.skip')}</button>
          </div>
        {:else}
          <div class="waiting glass">
            <p>{t('onb.waiting')}</p>
            {#if notConnected}<p class="warn">{t('onb.notConnected')}</p>{/if}
            <div class="row">
              <button type="button" class="btn btn-primary" onclick={verify} disabled={verifying}>
                {#if verifying}<span class="spin"><Icon name="refresh" size={16} /></span>{t('onb.verifying')}{:else}<Icon
                    name="check"
                    size={16}
                  />{t('onb.done')}{/if}
              </button>
              <button type="button" class="btn" onclick={login} disabled={verifying}>
                <Icon name="external" size={16} />
                {t('onb.login')}
              </button>
              <button type="button" class="btn btn-quiet" onclick={skipAccount} disabled={verifying}>{t('onb.skip')}</button>
            </div>
          </div>
        {/if}

        <ul class="safe">
          <li><span class="ico"><Icon name="lock" /></span>{t('onb.safe1')}</li>
          <li><span class="ico"><Icon name="monitor" /></span>{t('onb.safe2')}</li>
          <li><span class="ico"><Icon name="logout" /></span>{t('onb.safe3')}</li>
        </ul>
      {:else if step === 'check'}
        <div class="head">
          <h1 class="title-xl">{t('onb.checkTitle')}</h1>
          <p class="muted lead">{t('onb.checkLead')}</p>
        </div>
        {@const c = app.check}
        <div class="advance">
          <div class="meter" role="progressbar" aria-valuemin="0" aria-valuemax={c?.total ?? 0} aria-valuenow={c?.done ?? 0} aria-label={t('onb.checkTitle')}>
            <span style="width:{c && c.total > 0 ? (c.done / c.total) * 100 : 0}%"></span>
          </div>
          <span class="muted">
            {#if c}<strong>{c.done}</strong> {t('ring.of', { n: c.total })}{:else}{t('onb.fetching')}{/if}
          </span>
        </div>
        {#if c}
          <ul class="legend">
            <li class="tag tag-todo">{t('legend.active', { n: c.active })}</li>
            <li class="tag tag-ended">{t('legend.ended', { n: c.ended })}</li>
            <li class="tag tag-coral">{t('legend.unknown', { n: c.unknown })}</li>
          </ul>
          <button type="button" class="btn btn-quiet flush" onclick={stopCheck}>{t('check.stop')}</button>
        {/if}
      {:else}
        <div class="head">
          {#if (counts?.queue ?? 0) > 0}
            <h1 class="title-xl">{t('home.titleA', { n: counts?.queue ?? 0 })} {t('home.titleB')}</h1>
            <p class="muted lead">{t('onb.readyLead')}</p>
          {:else}
            <h1 class="title-xl">{t('home.emptyA')} {t('home.emptyB')}</h1>
            <p class="muted lead">{t('home.leadEmpty')} {t('onb.readyLead')}</p>
          {/if}
        </div>
        <div class="choices glass">
          <div class="choice">
            <span class="label">{t('set.mode')}</span>
            <div class="seg">
              <button type="button" aria-pressed={mode === 'auto'} disabled={!connected} onclick={() => (mode = 'auto')}>
                {t('set.modeAuto')}
              </button>
              <button type="button" aria-pressed={mode === 'manual'} onclick={() => (mode = 'manual')}>{t('set.modeManual')}</button>
            </div>
            {#if !connected}<span class="faint small">{t('home.connectHint')}</span>{/if}
          </div>
          <div class="choice">
            <label class="label between" for="onb-delay">{t('set.delay')} <span class="num-inline">{seconds} s</span></label>
            <Slider id="onb-delay" {min} max={15} bind:value={seconds} />
            {#if (counts?.queue ?? 0) > 0}
              <span class="faint small">{duration(estimate)}</span>
            {/if}
          </div>
        </div>
        <button type="button" class="btn btn-primary btn-lg" onclick={finish}>
          {t('onb.finish')}
        </button>
      {/if}

      <p class="faint small foot">{t('footer.notAffiliated')}</p>
    </div>
  </section>
</div>

<style>
  .page {
    max-width: 1440px;
    min-height: 100%;
    margin: 0 auto;
    padding: 28px 46px;
    display: flex;
    flex-direction: column;
  }
  .stage > .text {
    max-width: 560px;
    gap: 24px;
  }
  .steps {
    list-style: none;
    margin: 0 0 12px;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px 22px;
    font-size: 14px;
  }
  .steps li {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--faint);
  }
  .steps li[aria-current='step'] {
    color: var(--ink);
  }
  .num {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 1px solid var(--line-strong);
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 12px;
  }
  .steps li[aria-current='step'] .num,
  .steps li.done .num {
    border: 0;
    background: var(--accent);
    color: var(--on-accent);
    font-weight: 600;
  }
  .head {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  h1 {
    font-size: clamp(38px, 4.4vw, 56px);
  }
  .lead {
    margin: 0;
    max-width: 480px;
    font-size: 16px;
    text-wrap: pretty;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .actions .btn-quiet,
  .flush {
    margin-left: -18px;
  }
  .waiting {
    width: 100%;
    padding: 18px 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .waiting p {
    margin: 0;
  }
  .warn {
    color: var(--coral);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .safe {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .safe li {
    display: flex;
    align-items: baseline;
    gap: 12px;
    padding: 5px 0;
    color: var(--muted);
  }
  .ico {
    flex: none;
    display: flex;
    align-self: center;
    color: var(--accent);
  }
  .advance {
    width: 100%;
    max-width: 460px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  strong {
    font-weight: 600;
    color: var(--ink);
  }
  .legend {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px 20px;
  }
  .choices {
    width: 100%;
    padding: 18px 22px;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 20px;
  }
  .choice {
    display: flex;
    flex-direction: column;
    gap: 10px;
    align-items: flex-start;
  }
  .num-inline {
    font-weight: 500;
    color: var(--ink);
  }
  .between {
    width: 100%;
    display: flex;
    align-items: baseline;
    justify-content: space-between;
  }
  .small {
    font-size: 13px;
  }
  .foot {
    margin: 0;
  }
</style>
