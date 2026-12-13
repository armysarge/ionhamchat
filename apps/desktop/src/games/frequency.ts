export const terrain = [...["..F.H..", ".H..F..", "..F..H.", ".F.H.F.", ".H..F..", "..F..H.", "..H.F.."].join("")];
export const coord = (i: number) => String.fromCharCode(65 + (i % 7)) + (1 + Math.floor(i / 7));
export const conditions = [0, 1, 0, -1, 0, 1, -1, 0, 1, 0];
export const costs = { L: 2, S: 4, U: 3, P: 0 };
type Site = { owner: number; level: number };
export type Network = {
  sites: (Site | null)[];
  power: number[];
  points: number[];
  turn: number;
};
export function startNetwork(): Network {
  const sites = Array<Site | null>(49).fill(null);
  sites[21] = { owner: 0, level: 2 };
  sites[27] = { owner: 1, level: 2 };
  return { sites, power: [4, 4], points: [0, 0], turn: 0 };
}
export const round = (s: Network) => Math.min(conditions.length - 1, Math.floor(s.turn / 2));

// Strongest path from any friendly transmitter. Only integers cross the simulation.
function signal(s: Network, owner: number) {
  const values = s.sites.map((site, i) =>
    site?.owner === owner ? 1 + site.level + conditions[round(s)] + Number(terrain[i] === "H") : 0,
  );
  const queue = values.flatMap((v, i) => (v ? [i] : []));
  for (let k = 0; k < queue.length; k++) {
    const i = queue[k];
    for (const j of [i - 7, i + 7, i - 1, i + 1]) {
      if (j < 0 || j >= 49 || Math.abs((j % 7) - (i % 7)) > 1) continue;
      const v = values[i] - (terrain[j] === "F" ? 2 : 1);
      if (v > values[j]) {
        values[j] = v;
        queue.push(j);
      }
    }
  }
  return values;
}
export function coverage(s: Network) {
  const signals = [signal(s, 0), signal(s, 1)];
  const totals = [0, 0];
  const owners = signals[0].map((v, i) => {
    const other = signals[1][i];
    if (v === other) return -1;
    const winner = v > other ? 0 : 1;
    totals[winner]++;
    return winner;
  });
  return { signals, owners, totals };
}
export function actions(s: Network, i: number, area = coverage(s)) {
  const player = s.turn % 2;
  if (i < 0 || i >= 49 || !Number.isInteger(i) || s.turn >= conditions.length * 2) return [];
  const site = s.sites[i];
  const choices = site
    ? site.owner === player && site.level < 3
      ? ["U" as const]
      : []
    : area.signals[player][i] > 0
      ? ["L" as const, "S" as const]
      : [];
  return choices.filter((a) => costs[a] <= s.power[player]);
}
export function radioTurn(s: Network, a: string) {
  if (s.turn >= conditions.length * 2) return false;
  const player = s.turn % 2;
  if (a === "P") s.power[player] += 2;
  else {
    if (!/^[LSU][0-9]{2}$/.test(a)) return false;
    const i = Number(a.slice(1));
    const op = a[0] as "L" | "S" | "U";
    if (!actions(s, i).includes(op)) return false;
    s.power[player] -= costs[op];
    if (op === "U") s.sites[i]!.level++;
    else s.sites[i] = { owner: player, level: op === "L" ? 1 : 2 };
  }
  if (player === 1) {
    const { totals } = coverage(s);
    for (const p of [0, 1]) {
      s.points[p] += totals[p];
      if (s.turn + 1 < conditions.length * 2) s.power[p] += 2;
    }
  }
  s.turn++;
  return true;
}
