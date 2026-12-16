// A switch the operator flipped asks the core to change; if the core refuses
// or fails, the switch goes back to where it was, so it never shows a setting
// the station does not have (audit 2 M16: PSK Reporter could read "off" while
// still reporting).

/** Apply the switch's new position; on failure put it back and return the error. */
export async function changeSwitch(e: Event | { target: { checked: boolean } }, apply: (on: boolean) => Promise<unknown>): Promise<unknown> {
  const input = e.target as { checked: boolean };
  const on = input.checked;
  try {
    await apply(on);
    return null;
  } catch (err) {
    input.checked = !on;
    return err;
  }
}
