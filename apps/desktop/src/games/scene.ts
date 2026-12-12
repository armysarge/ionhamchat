import * as THREE from "three";
import { lightOf, mix, readPalette, type Palette } from "./palette.ts";

export type Cell = {
  radio?: { owner: number; level: number; terrain: string };
  piece?: string;
  mark: string;
  light: boolean;
};

/** A square's outline on the canvas: four corners, each 0 to 1 across and down. */
export type Quad = [number, number][];

/** The chess view: degrees above the board, degrees turned, and the canvas's width over its height. */
export const CHESS_VIEW = { elevation: 48, turn: -20, aspect: 4 / 3 };

/** Half a square's width: the tiles are 0.974 wide on a 1-unit grid. */
const HALF = 0.487;

/**
 * Chess is seen in perspective, from above the player's side and turned a little, so the
 * board and its pieces read as 3D. The camera backs off until the board, with room for the
 * tallest pieces, fits the canvas.
 */
export function chessCamera(n = 8, elevationDeg = CHESS_VIEW.elevation, turnDeg = CHESS_VIEW.turn): THREE.PerspectiveCamera {
  const camera = new THREE.PerspectiveCamera(30, CHESS_VIEW.aspect, 0.1, 200);
  const elevation = (elevationDeg * Math.PI) / 180;
  const turn = (turnDeg * Math.PI) / 180;
  const edge = n / 2 + 0.06;
  const extent = [-edge, edge].flatMap((x) => [-edge, edge].flatMap((z) => [0, 0.75].map((y) => new THREE.Vector3(x, y, z))));
  const place = (distance: number) => {
    camera.clearViewOffset();
    camera.position.set(distance * Math.cos(elevation) * Math.sin(turn), distance * Math.sin(elevation), distance * Math.cos(elevation) * Math.cos(turn));
    camera.lookAt(0, 0, 0);
    camera.updateMatrixWorld();
    camera.updateProjectionMatrix();
    const p = extent.map((v) => v.clone().project(camera));
    const xs = p.map((v) => v.x), ys = p.map((v) => v.y);
    return { x0: Math.min(...xs), x1: Math.max(...xs), y0: Math.min(...ys), y1: Math.max(...ys) };
  };
  // Back off until the board's extent spans 94% of the canvas, then shift the view to centre it.
  let distance = 4 * n;
  for (let k = 0; k < 8; k++) {
    const b = place(distance);
    distance *= Math.max(b.x1 - b.x0, b.y1 - b.y0) / 2 / 0.94;
  }
  const b = place(distance);
  const [w, h] = [1000, 1000 / CHESS_VIEW.aspect];
  camera.setViewOffset(w, h, (((b.x0 + b.x1) / 2) * w) / 2, (-((b.y0 + b.y1) / 2) * h) / 2, w, h);
  camera.updateProjectionMatrix();
  return camera;
}

/** Where each square's top face lands on the canvas, in the board's display order. */
export function cellQuads(camera: THREE.Camera, n: number): Quad[] {
  return Array.from({ length: n * n }, (_, i) => {
    const x = (i % n) - (n - 1) / 2;
    const z = Math.floor(i / n) - (n - 1) / 2;
    return ([[-HALF, -HALF], [HALF, -HALF], [HALF, HALF], [-HALF, HALF]] as const).map(([dx, dz]) => {
      const p = new THREE.Vector3(x + dx, 0, z + dz).project(camera);
      return [(p.x + 1) / 2, (1 - p.y) / 2] as [number, number];
    });
  });
}

// Every colour comes from the theme (readPalette), so Night Red stays red and High Contrast stays stark.
// The other boards use an orthographic view, so a plain grid of HTML squares lies over them; chess is
// in perspective, and its squares are shaped from cellQuads.
export function drawBoard(canvas: HTMLCanvasElement, n: number) {
  const renderer = new THREE.WebGLRenderer({ canvas, alpha: true, antialias: true });
  renderer.setSize(1000, n === 8 ? 1000 / CHESS_VIEW.aspect : 1000, false);
  const scene = new THREE.Scene();
  const tilted = n === 8;
  let camera: THREE.Camera;
  if (tilted) camera = chessCamera(n);
  else {
    const radius = n / 1.84;
    const flat = new THREE.OrthographicCamera(-radius, radius, radius, -radius, 0.1, 60);
    const angle = Math.asin(0.75 / 0.92);
    flat.position.set(0, 20 * Math.sin(angle), 20 * Math.cos(angle));
    flat.lookAt(0, 0, 0);
    camera = flat;
  }
  // The lights take the theme's brighter colour (lightOf), so no light the theme lacks (blue under Night Red) reaches the board.
  const sun = new THREE.DirectionalLight(0, 2.4);
  sun.position.set(-5, 9, 4);
  const rim = new THREE.DirectionalLight(0, 1.7);
  rim.position.set(4, 2, -5);
  const sky = new THREE.HemisphereLight(0, 0, 1.8);
  scene.add(rim, sun, sky);
  const tiles = new THREE.Group();
  const pieces = new THREE.Group();
  scene.add(tiles, pieces);
  let shown = "";
  const materials = new Map<number, THREE.MeshStandardMaterial>();
  function mesh(group: THREE.Object3D, geo: THREE.BufferGeometry, color: number, x = 0, y = 0, z = 0) {
    if (!materials.has(color))
      materials.set(color, new THREE.MeshStandardMaterial({ color, roughness: 0.48, metalness: 0.12 }));
    const obj = new THREE.Mesh(geo, materials.get(color));
    obj.position.set(x, y, z);
    group.add(obj);
    return obj;
  }
  const box = (x: number, y: number, z: number) => new THREE.BoxGeometry(x, y, z);
  /** The board itself, rebuilt only when the theme changes. */
  function lay(c: Palette) {
    const key = JSON.stringify(c);
    if (key === shown) return;
    shown = key;
    clear(tiles);
    materials.forEach((m) => m.dispose());
    materials.clear();
    const light = lightOf(c);
    sun.color.setHex(light);
    rim.color.setHex(light);
    sky.color.setHex(light);
    sky.groundColor.setHex(c.board);
    mesh(tiles, box(n + 0.12, 0.14, n + 0.12), mix(c.board, c.canvas, 0.5), 0, -0.13);
    const land = mix(c.success, c.square, 0.6);
    for (let i = 0; i < n * n; i++) {
      const row = Math.floor(i / n);
      mesh(
        tiles,
        box(0.974, 0.08, 0.974),
        n === 5
          ? [0, 4, 20, 24].includes(i)
            ? c.board
            : i === 12
              ? mix(c.warning, c.square, 0.5)
              : land
          : n === 7
            ? row === 0
              ? c.board
              : c.square
            : (row + (i % n)) % 2
              ? c.board
              : c.square,
        (i % n) - (n - 1) / 2,
        -0.04,
        row - (n - 1) / 2,
      );
    }
  }
  function clear(group: THREE.Object3D) {
    group.traverse((o) => {
      if (o instanceof THREE.Mesh) o.geometry.dispose();
    });
    group.clear();
  }
  function paint(cells: Cell[], c: Palette = readPalette()) {
    lay(c);
    clear(pieces);
    cells.forEach(({ piece, mark, light, radio }, i) => {
      if (radio) {
        const g = new THREE.Group();
        pieces.add(g);
        g.position.set((i % 7) - 3, 0, Math.floor(i / 7) - 3);
        const hill = radio.terrain === "H";
        const height = hill ? 0.16 : 0.04;
        const tint = radio.owner === 0 ? mix(c.p1, c.board, 0.5) : radio.owner === 1 ? mix(c.p2, c.board, 0.5) : c.square;
        mesh(g, box(0.96, height, 0.96), tint, 0, height / 2);
        const mast = light ? c.p1 : c.p2;
        if (radio.level) {
          const h = 0.32 + radio.level * 0.14;
          mesh(g, new THREE.CylinderGeometry(0.04, 0.15, h, 6), c.mark, 0, height + h / 2);
          for (let k = 0; k < radio.level; k++)
            mesh(g, box(0.5 - k * 0.1, 0.055, 0.075), mast, 0, height + h - 0.12 * k);
          mesh(g, new THREE.SphereGeometry(0.065, 8, 6), mast, 0, height + h + 0.08);
        } else if (hill) {
          mesh(g, new THREE.ConeGeometry(0.37, 0.45, 5), mix(c.mark, c.square, 0.5), 0, height + 0.22);
        } else if (radio.terrain === "F") {
          for (const x of [-0.19, 0.15]) mesh(g, new THREE.ConeGeometry(0.2, 0.47, 6), c.success, x, 0.26, x);
        }
        return;
      }
      if (n === 7 && i >= 7)
        mesh(
          pieces,
          new THREE.CylinderGeometry(0.41, 0.41, 0.03, 36),
          c.board,
          (i % 7) - 3,
          0.02,
          Math.floor(i / 7) - 3,
        );
      if (!mark || n === 10) return;
      const g = new THREE.Group();
      pieces.add(g);
      g.position.set((i % n) - (n - 1) / 2, 0, Math.floor(i / n) - (n - 1) / 2 + 0.12);
      const color = light ? c.p1 : c.p2;
      if (n === 5 || n === 7) {
        g.position.z -= 0.12;
        if (mark === "X" || mark === "O") {
          const tint = mark === "X" ? c.p1 : c.p2;
          mesh(g, new THREE.CylinderGeometry(0.36, 0.38, 0.14, 36), tint, 0, 0.1);
          if (mark === "X") {
            for (const a of [-1, 1]) mesh(g, box(0.43, 0.04, 0.08), c.board, 0, 0.18).rotation.y = (a * Math.PI) / 4;
          } else mesh(g, new THREE.TorusGeometry(0.17, 0.04, 8, 32), c.board, 0, 0.18).rotation.x = Math.PI / 2;
        } else if (mark === "W") {
          mesh(g, box(0.12, 0.32, 0.12), mix(c.warning, c.canvas, 0.6), 0, 0.16);
          mesh(g, new THREE.ConeGeometry(0.33, 0.6, 7), mix(c.success, c.canvas, 0.35), 0, 0.48);
          mesh(g, new THREE.ConeGeometry(0.23, 0.38, 7), c.success, 0, 0.68);
        } else if (mark === "M") {
          mesh(g, new THREE.DodecahedronGeometry(0.3), mix(c.mark, c.board, 0.55), 0, 0.19);
          mesh(g, new THREE.DodecahedronGeometry(0.18), mix(c.mark, c.board, 0.3), 0.19, 0.11, 0.17);
        } else if (mark === "F") {
          for (const x of [-0.16, 0.16]) mesh(g, new THREE.SphereGeometry(0.18, 12, 10), c.danger, x, 0.17, 0.1);
          mesh(g, new THREE.SphereGeometry(0.17, 12, 10), mix(c.danger, c.warning, 0.5), 0, 0.23, -0.12);
        } else if (mark === "C") {
          mesh(g, new THREE.ConeGeometry(0.44, 0.55, 4), c.mark, 0, 0.28).rotation.y = Math.PI / 4;
          mesh(g, box(0.16, 0.2, 0.18), c.board, 0, 0.1, 0.18);
        }
        return;
      }
      if (!piece) {
        g.position.z -= 0.12;
        if (mark === "X")
          for (const a of [-1, 1]) mesh(g, box(0.82, 0.11, 0.13), color, 0, 0.06).rotation.y = (a * Math.PI) / 4;
        else mesh(g, new THREE.TorusGeometry(0.3, 0.075, 12, 42), color, 0, 0.09).rotation.x = Math.PI / 2;
        return;
      }
      g.scale.y = 0.83;
      const disc = (top: number, bottom: number, height: number, y: number) =>
        mesh(g, new THREE.CylinderGeometry(top, bottom, height, 24), color, 0, y);
      const h = ({ p: 0.21, r: 0.32, n: 0.28, b: 0.39, q: 0.46, k: 0.5 } as Record<string, number>)[piece];
      disc(0.27, 0.32, 0.1, 0.05);
      // The second player's pieces carry a dark ring: sides are told apart by more than colour
      // (Night Red and Amber Terminal have little room between their two player colours).
      if (!light) mesh(g, new THREE.TorusGeometry(0.27, 0.035, 8, 36), c.board, 0, 0.1).rotation.x = Math.PI / 2;
      disc(0.12, 0.24, h, 0.1 + h / 2);
      disc(0.19, 0.18, 0.06, h + 0.1);
      const y = h + 0.21;
      if (piece === "r") {
        disc(0.24, 0.2, 0.18, y);
        for (const x of [-0.16, 0, 0.16]) mesh(g, box(0.09, 0.12, 0.3), color, x, y + 0.1);
      } else if (piece === "n") {
        mesh(g, box(0.23, 0.32, 0.24), color, 0, y).rotation.z = -0.3;
        mesh(g, box(0.38, 0.16, 0.21), color, -0.08, y + 0.1).rotation.z = 0.28;
        mesh(g, new THREE.ConeGeometry(0.08, 0.18, 6), color, 0.08, y + 0.22);
      } else if (piece === "k") {
        mesh(g, box(0.085, 0.34, 0.09), color, 0, y + 0.04);
        mesh(g, box(0.27, 0.08, 0.09), color, 0, y + 0.1);
      } else if (piece === "q") {
        disc(0.24, 0.12, 0.2, y);
        for (const x of [-0.16, 0, 0.16]) mesh(g, new THREE.SphereGeometry(0.06), color, x, y + 0.12);
      } else {
        const head = mesh(g, new THREE.SphereGeometry(0.16), color, 0, y + 0.03);
        if (piece === "b") {
          head.scale.set(0.9, 1.45, 0.9);
          head.rotation.z = 0.35;
        }
      }
    });
    renderer.render(scene, camera);
  }
  return {
    paint,
    /** The squares' outlines when the view is in perspective (chess); null for the grid-aligned boards. */
    quads: tilted ? cellQuads(camera, n) : null,
    close() {
      clear(tiles);
      clear(pieces);
      materials.forEach((m) => m.dispose());
      renderer.dispose();
      if (!renderer.getContext().isContextLost()) renderer.forceContextLoss();
    },
  };
}
