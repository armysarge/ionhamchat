// The user manual inside the app: `virtual:manual` is manual/manual.html as chapters, made when the
// app is built. Its text and pictures are this repository's own files, never something received.
import { chapters } from "../../manual/render.mjs";
import { hasPicture, manualParts, picture, sourceFiles } from "../../manual/source.mjs";

const NAME = "virtual:manual";
/** Where a picture's address goes, until Vite has named its file. */
const MARK = /@picture:([\w-]+)@/g;

export function manualPlugin() {
  return {
    name: "manual",
    resolveId: (id) => (id === NAME ? `\0${NAME}` : undefined),
    load(id) {
      if (id !== `\0${NAME}`) return;
      for (const f of sourceFiles) this.addWatchFile(f);
      const text = JSON.stringify(chapters({ ...manualParts(), image: (name) => (hasPicture(name) ? `@picture:${name}@` : null) }));
      const names = [...new Set([...text.matchAll(MARK)].map((m) => m[1]))];
      return [
        ...names.map((n, i) => `import p${i} from ${JSON.stringify(picture(n).replaceAll("\\", "/"))};`),
        `const pictures = { ${names.map((n, i) => `${JSON.stringify(n)}: p${i}`).join(", ")} };`,
        `export default JSON.parse(${JSON.stringify(text)}.replace(${MARK}, (_, n) => pictures[n]));`,
      ].join("\n");
    },
  };
}
