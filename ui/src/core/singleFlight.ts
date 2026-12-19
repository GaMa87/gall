/** One operation at a time. The flag is set before the first await, so a key held down (or a
 *  second click that lands before React re-renders a disabled button) cannot start the same
 *  operation twice. */
export function singleFlight() {
  let active = false;
  return {
    /** An operation is under way. */
    get active() {
      return active;
    },
    /** Runs `f` unless another operation is under way; then resolves to `undefined`
     *  without calling it. */
    async run<T>(f: () => Promise<T>): Promise<T | undefined> {
      if (active) return undefined;
      active = true;
      try {
        return await f();
      } finally {
        active = false;
      }
    },
  };
}
