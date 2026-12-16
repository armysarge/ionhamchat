// Settings saved as a whole object (audit 2 L34): the window's copy comes from
// the snapshot, which changes only after a save. A second change made before
// then builds on the first change, not on the older snapshot.
export function pendingMerge<T extends object>() {
  let pending: T | null = null;
  return {
    /** The object to save: `change` on top of the newest unsettled save, or of `base`. */
    next(base: T, change: Partial<T>): T {
      const next = { ...(pending ?? base), ...change };
      pending = next;
      return next;
    },
    /** A save finished (either way): once the newest has, build on the snapshot again. */
    settled(saved: T) {
      if (pending === saved) pending = null;
    },
  };
}
