/// <reference types="vite/client" />
declare module "*.vue" {
  import type { DefineComponent } from "vue";
  const component: DefineComponent<object, object, unknown>;
  export default component;
}
/** The user manual, made from manual/manual.html when the app is built (manualPlugin.mjs). */
declare module "virtual:manual" {
  const chapters: import("./manual.ts").Chapter[];
  export default chapters;
}
