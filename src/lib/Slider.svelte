<script lang="ts">
  // Curseur en secondes : la partie choisie est colorée, comme la barre du mois.
  let {
    id,
    min,
    max,
    value = $bindable(),
    onchange,
  }: { id: string; min: number; max: number; value: number; onchange?: () => void } = $props();

  const done = $derived(max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0);
</script>

<input {id} type="range" {min} {max} step="1" bind:value {onchange} style:--done={done} />

<style>
  input {
    --thumb: 16px;
    --track: linear-gradient(var(--accent), var(--accent)) 0 / calc(var(--thumb) / 2 + (100% - var(--thumb)) * var(--done)) 100% no-repeat var(--groove);
    appearance: none;
    width: 100%;
    height: 24px;
    margin: 0;
    background: transparent;
    cursor: pointer;
  }
  input::-webkit-slider-runnable-track {
    height: 4px;
    border-radius: 2px;
    background: var(--track);
  }
  input::-webkit-slider-thumb {
    appearance: none;
    width: var(--thumb);
    height: var(--thumb);
    margin-top: -6px;
    border-radius: 50%;
    background: var(--ink);
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.5);
  }
  input:focus-visible {
    outline-offset: 4px;
    border-radius: var(--r-small);
  }
</style>
