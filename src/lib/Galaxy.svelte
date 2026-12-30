<script lang="ts">
  import { onMount } from 'svelte';
  import { AXIS, EXTENT, TILT, discImage, place, sparks, spin, type Star } from './galaxy';
  import { app, starTip } from './state.svelte';

  let { stars, label, grow = false }: {
    stars: Star[];
    label: string;
    /** Chaque nouvelle étoile apparaît avec un éclat (première vérification des listes). */
    grow?: boolean;
  } = $props();

  const animated = $derived(app.overview?.settings.skyAnimation ?? true);
  const accent = $derived(app.overview?.settings.accent ?? '#ffd27a');

  let box = $state<HTMLDivElement>();
  let disc = $state<HTMLCanvasElement>();
  let sky = $state<HTMLCanvasElement>();
  let hover = $state<{ x: number; y: number; star: Star } | null>(null);

  type Dot = { code: string; r: number; angle: number; size: number; state: Star['state']; lit: number; flash: number; x: number; y: number };
  let dots: Dot[] = [];
  let width = 0;
  let height = 0;
  let radius = 0;
  let draw = () => {};

  // Une étoile qui change d'état s'allume en douceur ; à l'ouverture, elles sont déjà dans leur état.
  $effect(() => {
    const before = new Map(dots.map((d) => [d.code, d]));
    dots = stars.map(({ code, state }) => {
      const old = before.get(code);
      const flash = (old ? old.state !== state && state === 'done' : grow) ? 1 : (old?.flash ?? 0);
      return { ...place(code), code, state, lit: old?.lit ?? (state === 'todo' ? 0 : 1), flash, x: 0, y: 0 };
    });
    void accent;
    draw();
  });

  function sprite(color: string) {
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 96;
    const g = canvas.getContext('2d')!;
    g.fillStyle = color;
    g.fillRect(0, 0, 96, 96);
    g.globalCompositeOperation = 'destination-in';
    const fade = g.createRadialGradient(48, 48, 0, 48, 48, 48);
    for (const [stop, alpha] of [[0, 1], [0.12, 0.62], [0.3, 0.2], [0.6, 0.05], [1, 0]]) fade.addColorStop(stop, `rgba(0,0,0,${alpha})`);
    g.fillStyle = fade;
    g.fillRect(0, 0, 96, 96);
    return canvas;
  }

  onMount(() => {
    const still = matchMedia('(prefers-reduced-motion: reduce)');
    const g = sky!.getContext('2d')!;
    let glow = { accent: '', done: sprite('#fff'), todo: sprite('#8fb2ff'), alert: sprite('#ff8f66') };
    let frame = 0;
    let timer: ReturnType<typeof setTimeout>;
    let last = 0;
    let painted = false;
    const cos = Math.cos(AXIS);
    const sin = Math.sin(AXIS);

    draw = () => {
      if (!width) return;
      if (glow.accent !== accent) glow = { ...glow, accent, done: sprite(accent) };
      disc!.style.transform = `translate(-50%, -50%) rotate(${AXIS}rad) scaleY(${TILT}) rotate(${spin.angle}rad)`;
      g.clearRect(0, 0, width, height);
      const zoom = Math.min(1.25, radius / 330);
      const locate = (r: number, angle: number): [number, number] => {
        const u = Math.cos(angle + spin.angle) * r * radius;
        const v = Math.sin(angle + spin.angle) * r * radius * TILT;
        return [width / 2 + u * cos - v * sin, height / 2 + u * sin + v * cos];
      };
      for (const s of sparks) {
        const [x, y] = locate(s.r, s.angle);
        g.fillStyle = s.color;
        g.beginPath();
        g.arc(x, y, s.size * zoom, 0, 7);
        g.fill();
      }
      for (const d of dots) {
        [d.x, d.y] = locate(d.r, d.angle);
        const scale = zoom * d.size;
        if (d.lit < 1) {
          const size = 13 * scale * (1 + 2 * d.flash);
          g.globalAlpha = Math.min(1, 0.8 + d.flash) * (1 - d.lit);
          g.drawImage(glow.todo, d.x - size / 2, d.y - size / 2, size, size);
          g.fillStyle = '#d3dfff';
          g.beginPath();
          g.arc(d.x, d.y, 1.15 * scale, 0, 7);
          g.fill();
        }
        if (d.lit > 0) {
          const now = d.state === 'now' ? 1.5 + 0.35 * Math.sin(performance.now() / 260) : 1;
          const size = 30 * scale * (0.6 + 0.4 * d.lit) * (1 + 1.6 * d.flash) * now;
          g.globalAlpha = d.lit;
          g.drawImage(d.state === 'alert' ? glow.alert : glow.done, d.x - size / 2, d.y - size / 2, size, size);
          g.fillStyle = '#fffaf0';
          g.beginPath();
          g.arc(d.x, d.y, 1.7 * scale * now, 0, 7);
          g.fill();
        }
      }
      g.globalAlpha = 1;
    };

    const target = (d: Dot) => (d.state === 'todo' ? 0 : 1);
    const changing = () => dots.some((d) => d.lit !== target(d) || d.flash > 0 || d.state === 'now');
    const moving = () => animated && !still.matches;
    const step = (time: number) => {
      const dt = Math.min(0.1, (time - last) / 1000);
      last = time;
      for (const d of dots) {
        d.lit = target(d) > d.lit ? Math.min(1, d.lit + dt * 2.5) : Math.max(0, d.lit - dt * 2.5);
        d.flash = Math.max(0, d.flash - dt * 0.9);
      }
      if (moving()) spin.angle += dt * spin.speed;
      draw();
      // L'infobulle suit son étoile.
      const under = hover && dots.find((d) => d.code === hover!.star.code);
      if (under) hover = tip(under);
      wait();
    };
    // 12 images par seconde suffisent à la rotation (3 pixels par seconde au bord), 30 quand une étoile
    // s'allume. Une image n'est demandée que s'il y a quelque chose à dessiner : une boucle
    // requestAnimationFrame réveillerait l'affichage 60 fois par seconde pour rien.
    const wait = () => {
      timer = setTimeout(
        () => {
          if (moving() || changing()) frame = requestAnimationFrame(step);
          else wait();
        },
        changing() ? 25 : 75,
      );
    };

    const resize = new ResizeObserver(() => {
      width = box!.clientWidth;
      height = box!.clientHeight;
      radius = Math.min(width / 2 / EXTENT.x, height / 2 / EXTENT.y);
      const ratio = Math.min(2, devicePixelRatio || 1);
      sky!.width = Math.round(width * ratio);
      sky!.height = Math.round(height * ratio);
      g.setTransform(ratio, 0, 0, ratio, 0, 0);
      const size = Math.min(1600, Math.round(radius * 2 * ratio));
      if (size > 0) {
        const image = discImage(size);
        if (disc!.width !== image.width || !painted) {
          disc!.width = disc!.height = image.width;
          disc!.getContext('2d')?.drawImage(image, 0, 0);
          painted = true;
        }
      }
      disc!.style.width = disc!.style.height = `${radius * 2}px`;
      draw();
    });
    resize.observe(box!);
    wait();
    return () => {
      clearTimeout(timer);
      cancelAnimationFrame(frame);
      resize.disconnect();
      draw = () => {};
    };
  });

  const tip = (d: Dot) => ({ x: d.x, y: d.y, star: { code: d.code, state: d.state } });

  function point(event: PointerEvent) {
    if (!width) return; // les étoiles n'ont pas encore leur place
    const area = box!.getBoundingClientRect();
    const [x, y] = [event.clientX - area.left, event.clientY - area.top];
    let best: Dot | null = null;
    let distance = 14;
    for (const d of dots) {
      const away = Math.hypot(d.x - x, d.y - y);
      if (away < distance) [best, distance] = [d, away];
    }
    hover = best && tip(best);
  }
</script>

<div class="galaxy" bind:this={box} role="img" aria-label={label} onpointermove={point} onpointerleave={() => (hover = null)}>
  <canvas class="disc" bind:this={disc} aria-hidden="true"></canvas>
  <span class="core" aria-hidden="true"></span>
  <canvas class="stars" bind:this={sky} aria-hidden="true"></canvas>
  {#if hover}
    <span class="ring" style:left="{hover.x}px" style:top="{hover.y}px"></span>
    <span class="tip" style:left="{hover.x}px" style:top="{hover.y}px">{starTip(hover.star)}</span>
  {/if}
</div>

<style>
  .galaxy {
    position: relative;
    width: 100%;
    height: 100%;
  }
  canvas {
    position: absolute;
    display: block;
  }
  .disc {
    left: 50%;
    top: 50%;
  }
  .stars {
    inset: 0;
    width: 100%;
    height: 100%;
  }
  .core {
    pointer-events: none;
    position: absolute;
    left: 50%;
    top: 50%;
    width: 30%;
    aspect-ratio: 1.55;
    transform: translate(-50%, -50%) rotate(-25deg);
    background: radial-gradient(closest-side, rgba(255, 244, 224, 0.95), rgba(255, 222, 172, 0.5) 14%, rgba(255, 200, 140, 0.16) 42%, transparent);
  }
  .ring {
    position: absolute;
    width: 18px;
    height: 18px;
    margin: -9px;
    border: 1px solid var(--ink);
    border-radius: 50%;
    pointer-events: none;
  }
  .tip {
    position: absolute;
    z-index: 2;
    transform: translate(-50%, calc(-100% - 14px));
    padding: 5px 10px;
    border-radius: var(--r-small);
    background: rgba(16, 19, 40, 0.96);
    border: 1px solid var(--line-strong);
    font-size: 13px;
    white-space: nowrap;
    pointer-events: none;
  }
</style>
