// The form for a planned contact (PlanForm.vue): one for the whole window,
// opened from the Planned page, the station menu, or an offer.
import { reactive } from "vue";
import type { PlanView } from "./bindings/PlanView";

export const planForm = reactive({
  open: false,
  /** A net has a name, and nobody to agree with. */
  net: false,
  /** Filled in on opening; "" to ask for it. */
  peer: "",
  /** Their proposal that is answered with another time. */
  replaces: null as PlanView | null,
});

export const planWith = (peer: string) => Object.assign(planForm, { open: true, net: false, peer, replaces: null });
export const planNet = () => Object.assign(planForm, { open: true, net: true, peer: "", replaces: null });
export const planAnother = (p: PlanView) => Object.assign(planForm, { open: true, net: false, peer: p.peer, replaces: p });
export const closePlanForm = () => (planForm.open = false);
