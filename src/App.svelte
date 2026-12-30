<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Sky from './lib/Sky.svelte';
  import TopBar from './lib/TopBar.svelte';
  import Icon from './lib/Icon.svelte';
  import { api, events } from './lib/api';
  import { app, boot, fail, refreshOnNewDay, t } from './lib/state.svelte';
  import Onboarding from './screens/Onboarding.svelte';
  import Home from './screens/Home.svelte';
  import Session from './screens/Session.svelte';
  import Recap from './screens/Recap.svelte';
  import Giveaways from './screens/Giveaways.svelte';
  import History from './screens/History.svelte';
  import Settings from './screens/Settings.svelte';

  let bootFailed = $state(false);
  async function start() {
    bootFailed = false;
    try {
      await boot();
    } catch (e) {
      bootFailed = true;
      fail(e);
    }
  }

  onMount(() => {
    start();
    const timer = setInterval(refreshOnNewDay, 60_000);
    return () => clearInterval(timer);
  });

  // Chaque écran s'ouvre en haut de page, même si le précédent était défilé.
  let content = $state<HTMLElement>();
  $effect.pre(() => {
    void app.screen;
    tick().then(() => content?.scrollTo(0, 0));
  });

  const withNav = $derived(['home', 'giveaways', 'history', 'settings'].includes(app.screen));

  // Mise à jour en un clic : téléchargement vérifié, remplacement de l'exe puis redémarrage.
  let installing = $state(false);
  let percent = $state(0);

  async function installUpdate() {
    if (installing) return;
    installing = true;
    percent = 0;
    const stop = await events.updateProgress((p) => {
      if (p.total > 0) percent = Math.min(100, Math.floor((p.received * 100) / p.total));
    });
    try {
      // En cas de succès, l'application se ferme et la nouvelle version démarre.
      await api.installUpdate();
    } catch (e) {
      fail(e);
      installing = false;
    } finally {
      stop();
    }
  }
</script>

<Sky animated={app.overview?.settings.skyAnimation ?? true} />

<div class="shell">
  {#if withNav}
    <TopBar />
    {#if app.update}
      <div class="update glass">
        <Icon name="download" size={18} />
        {#if installing}
          <span aria-live="polite">
            {percent < 100 ? t('update.downloading', { version: app.update.latest ?? '', percent }) : t('update.restarting')}
          </span>
          <span class="meter" aria-hidden="true"><span style:width="{percent}%"></span></span>
        {:else}
          <span>{t('update.available', { version: app.update.latest ?? '' })}</span>
          {#if app.update.canInstall}
            <button type="button" class="btn btn-sm btn-quiet" onclick={() => app.update?.url && api.openExternal(app.update.url).catch(fail)}>
              {t('update.notes')}
            </button>
            <button type="button" class="btn btn-sm btn-primary" onclick={installUpdate}>
              {t('update.install')}
            </button>
          {:else if app.update.manager === 'scoop'}
            <span class="faint small">{t('update.scoop')} <code>scoop update giveaway-ig</code></span>
          {:else}
            <button type="button" class="btn btn-sm" onclick={() => app.update?.url && api.openExternal(app.update.url).catch(fail)}>
              {t('update.open')}
            </button>
          {/if}
          <button type="button" class="btn btn-sm btn-quiet icon-btn" aria-label={t('common.close')} onclick={() => (app.update = null)}>
            <Icon name="close" size={14} />
          </button>
        {/if}
      </div>
    {/if}
  {/if}

  <main class="content" bind:this={content}>
    {#if app.screen === 'loading'}
      <div class="loading">
        {#if bootFailed}
          <button type="button" class="btn btn-lg" onclick={start}><Icon name="refresh" size={16} />{t('common.retry')}</button>
        {:else}
          <span>{t('common.loading')}</span>
        {/if}
      </div>
    {:else if app.screen === 'onboarding'}
      <Onboarding />
    {:else if app.screen === 'home'}
      <Home />
    {:else if app.screen === 'session'}
      <Session />
    {:else if app.screen === 'recap'}
      <Recap />
    {:else if app.screen === 'giveaways'}
      <Giveaways />
    {:else if app.screen === 'history'}
      <History />
    {:else if app.screen === 'settings'}
      <Settings />
    {/if}
  </main>
</div>

{#if app.toast}
  <div class="toast glass" class:error={app.toast.tone === 'error'} role={app.toast.tone === 'error' ? 'alert' : 'status'}>
    <span>{app.toast.text}</span>
    <button type="button" class="btn btn-sm btn-quiet icon-btn" aria-label={t('common.close')} onclick={() => (app.toast = null)}>
      <Icon name="close" size={14} />
    </button>
  </div>
{/if}

<style>
  .shell {
    position: relative;
    z-index: 1;
    height: 100%;
    display: flex;
    flex-direction: column;
  }
  .content {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    /* Place de la barre de défilement toujours gardée : rien ne se décale d'un onglet à l'autre. */
    scrollbar-gutter: stable both-edges;
  }
  .loading {
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 22px;
    color: var(--muted);
  }
  .update {
    margin: 0 40px 8px;
    padding: 8px 8px 8px 18px;
    display: flex;
    align-items: center;
    gap: 12px;
    border-radius: 14px;
    color: var(--accent);
    font-size: 15px;
  }
  .update > span:not(.meter) {
    flex: 1;
    color: var(--ink);
  }
  .update .meter {
    flex: 0 0 180px;
    margin-right: 12px;
  }
  .toast {
    position: fixed;
    z-index: 10;
    left: 50%;
    bottom: 24px;
    transform: translateX(-50%);
    max-width: min(640px, calc(100% - 48px));
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 10px 10px 20px;
    border-radius: 14px;
    background: rgba(16, 22, 46, 0.95);
    font-size: 15px;
  }
  .toast.error {
    border-color: color-mix(in srgb, var(--coral) 45%, transparent);
  }
</style>
