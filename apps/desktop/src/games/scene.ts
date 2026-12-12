import * as THREE from "three";

type Cell = { piece?: string; mark: string; light: boolean };

// Orthographic projection keeps the HTML hit areas aligned on every screen.
export function drawBoard(canvas: HTMLCanvasElement, n: number) {
  const renderer = new THREE.WebGLRenderer({ canvas, alpha: true, antialias: true });
  renderer.setSize(1000, 1000, false);
  const scene = new THREE.Scene();
  const radius = n / 1.84;
  const camera = new THREE.OrthographicCamera(-radius, radius, radius, -radius, 0.1, 60);
  const angle = Math.asin(0.75 / 0.92);
  camera.position.set(0, 20 * Math.sin(angle), 20 * Math.cos(angle));
  camera.lookAt(0, 0, 0);
  const sun = new THREE.DirectionalLight(0xffefd4, 2.4);
  sun.position.set(-5, 9, 4);
  scene.add(sun, new THREE.HemisphereLight(0xffffff, 0x577b90, 1.8));
  const pieces = new THREE.Group();
  scene.add(pieces);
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
  mesh(scene, box(n + 0.12, 0.14, n + 0.12), 0x102438, 0, -0.13);
  for (let i = 0; i < n * n; i++) {
    const row = Math.floor(i / n);
    mesh(
      scene,
      box(0.974, 0.08, 0.974),
      (row + (i % n)) % 2 ? 0x395469 : 0x71939a,
      (i % n) - (n - 1) / 2,
      -0.04,
      row - (n - 1) / 2,
    );
  }
  function clear(group: THREE.Object3D) {
    group.traverse((o) => {
      if (o instanceof THREE.Mesh) o.geometry.dispose();
    });
    group.clear();
  }
  function paint(cells: Cell[]) {
    clear(pieces);
    cells.forEach(({ piece, mark, light }, i) => {
      if (!mark || n === 10) return;
      const g = new THREE.Group();
      pieces.add(g);
      g.position.set((i % n) - (n - 1) / 2, 0, Math.floor(i / n) - (n - 1) / 2 + 0.12);
      const color = n === 3 ? (light ? 0xffae51 : 0x55efeb) : light ? 0xffe9b5 : 0x142136;
      if (!piece) {
        g.position.z -= 0.12;
        if (mark === "X")
          for (const a of [-1, 1]) mesh(g, box(0.82, 0.11, 0.13), color, 0, 0.06).rotation.y = (a * Math.PI) / 4;
        else mesh(g, new THREE.TorusGeometry(0.3, 0.075, 12, 42), color, 0, 0.09).rotation.x = Math.PI / 2;
        return;
      }
      const disc = (top: number, bottom: number, height: number, y: number) =>
        mesh(g, new THREE.CylinderGeometry(top, bottom, height, 24), color, 0, y);
      const h = ({ p: 0.21, r: 0.32, n: 0.28, b: 0.39, q: 0.46, k: 0.5 } as Record<string, number>)[piece];
      disc(0.27, 0.32, 0.1, 0.05);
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
    close() {
      clear(scene);
      materials.forEach((m) => m.dispose());
      renderer.dispose();
    },
  };
}
