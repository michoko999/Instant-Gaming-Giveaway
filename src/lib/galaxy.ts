// La galaxie du mois : chaque concours est une étoile, à une place qui ne change jamais (tirée de son
// code). Le bras et la poussière sont dessinés une fois ; seules les étoiles sont redessinées.

/** todo : pas encore fait ce mois-ci · done : fait · alert : à terminer à la main · now : en cours. */
export type StarState = 'todo' | 'done' | 'alert' | 'now';
export interface Star {
  code: string;
  state: StarState;
}

/** Inclinaison du disque et de son grand axe, comme la Voie lactée du fond. */
export const TILT = 0.52;
export const AXIS = -0.44;
/** Largeur et hauteur occupées pour un rayon de 1. */
export const EXTENT = {
  x: Math.hypot(Math.cos(AXIS), TILT * Math.sin(AXIS)),
  y: Math.hypot(Math.sin(AXIS), TILT * Math.cos(AXIS)),
};

const PITCH = Math.tan(0.33);
const TAU = Math.PI * 2;

function random(seed: number): () => number {
  let a = seed | 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const gauss = (rnd: () => number) => (rnd() + rnd() + rnd() + rnd() - 2) * 0.86;
/** Angle d'un bras à la distance r du centre. */
const arm = (r: number, index: number) => index * Math.PI + Math.log(Math.max(r, 0.02) / 0.09) / PITCH;

function hash(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** Place d'un concours dans le disque : distance au centre (0 à 1), angle, éclat propre. */
export function place(code: string): { r: number; angle: number; size: number } {
  const rnd = random(hash(code));
  const r = 0.16 + 0.8 * Math.pow(rnd(), 0.8);
  const side = rnd() < 0.5 ? 0 : 1;
  const angle = rnd() < 0.72 ? arm(r, side) + (gauss(rnd) * 0.42) / Math.sqrt(r) : rnd() * TAU;
  return { r, angle, size: 0.75 + rnd() * 0.6 };
}

function blob(g: CanvasRenderingContext2D, x: number, y: number, radius: number, color: string, alpha: number) {
  const light = g.createRadialGradient(x, y, 0, x, y, radius);
  light.addColorStop(0, `rgba(${color},${alpha})`);
  light.addColorStop(0.5, `rgba(${color},${alpha * 0.32})`);
  light.addColorStop(1, `rgba(${color},0)`);
  g.fillStyle = light;
  g.fillRect(x - radius, y - radius, radius * 2, radius * 2);
}

/** Rotation, gardée d'un écran à l'autre : la galaxie ne saute pas quand on change d'onglet. */
export const spin = { angle: 0, speed: TAU / 900 };

/** Bras, poussière et cœur, vus de face. Dessinés une seule fois par taille (à 10 % près). */
let disc: HTMLCanvasElement | null = null;
export function discImage(size: number): HTMLCanvasElement {
  if (!disc || Math.abs(disc.width - size) > size * 0.1) {
    disc = document.createElement('canvas');
    paintDisc(disc, size);
  }
  return disc;
}

/** Les bras se fondent dans le noir vers le bord, sans bout visible. */
const fade = (r: number) => Math.pow(Math.max(0, 1 - r * 0.98), 0.75);

/** Angle d'une étoile de poussière : surtout le long des bras, le reste partout. */
function scatter(r: number, i: number, rnd: () => number) {
  const kind = rnd();
  if (kind > 0.74 || r < 0.12) return rnd() * TAU;
  return arm(r, i % 2) + (kind > 0.6 ? Math.PI / 2 : 0) + (gauss(rnd) * 0.46) / Math.sqrt(r + 0.12);
}
const tint = (r: number, rnd: () => number) => (r < 0.24 + rnd() * 0.16 ? '255,226,186' : rnd() < 0.04 ? '255,168,170' : '196,212,255');

/** Poussière la plus brillante : redessinée à chaque image, pour rester ronde. */
export const sparks = (() => {
  const rnd = random(90210);
  return Array.from({ length: 700 }, (_, i) => {
    const r = Math.min(1, -Math.log(1 - 0.965 * rnd()) * 0.3);
    const m = Math.pow(rnd(), 3);
    return { r, angle: scatter(r, i, rnd), size: 0.55 + 0.75 * m, color: `rgba(${tint(r, rnd)},${((0.22 + 0.6 * m) * (0.25 + 0.85 * fade(r))).toFixed(3)})` };
  });
})();

function paintDisc(canvas: HTMLCanvasElement, size: number) {
  canvas.width = canvas.height = size;
  const g = canvas.getContext('2d');
  if (!g) return;
  const rnd = random(4207);
  const R = size / 2;
  const at = (r: number, angle: number): [number, number] => [R + Math.cos(angle) * r * R, R + Math.sin(angle) * r * R];
  g.globalCompositeOperation = 'lighter';
  // Lumière diffuse des bras, plus froide vers l'extérieur.
  blob(g, R, R, R * 0.98, '110,140,225', 0.2);
  for (let i = 0; i < 560; i++) {
    const r = 0.08 + 0.84 * rnd();
    const minor = i % 5 === 0 ? Math.PI / 2 : 0;
    const inCore = r < 0.28;
    const [x, y] = at(r, inCore ? rnd() * TAU : arm(r, i % 2) + minor + (gauss(rnd) * 0.34) / Math.sqrt(r + 0.2));
    blob(g, x, y, R * (0.08 + 0.12 * rnd()), inCore ? '255,214,168' : '132,162,240', 0.062 * fade(r));
  }
  blob(g, R, R, R * 0.52, '255,206,150', 0.34);
  // Traînées sombres sur le bord intérieur des bras.
  g.globalCompositeOperation = 'destination-out';
  for (let i = 0; i < 520; i++) {
    const r = 0.12 + 0.62 * rnd();
    const [x, y] = at(r, arm(r, i % 2) + 0.52 + gauss(rnd) * 0.2);
    blob(g, x, y, R * (0.012 + 0.036 * rnd()), '0,0,0', 0.17);
  }
  g.globalCompositeOperation = 'lighter';
  blob(g, R, R, R * 0.2, '255,226,184', 0.4);
  // Étoiles lointaines, trop petites pour qu'on voie qu'elles sont aplaties avec le disque.
  for (let i = 0; i < 26000; i++) {
    const r = Math.min(1, -Math.log(1 - 0.965 * rnd()) * 0.3);
    const [x, y] = at(r, scatter(r, i, rnd));
    g.fillStyle = `rgba(${tint(r, rnd)},${(0.1 + 0.24 * rnd()) * (0.18 + 0.95 * fade(r))})`;
    const d = size / 1000;
    g.fillRect(x - d / 2, y - d / 2, d, d);
  }
}
