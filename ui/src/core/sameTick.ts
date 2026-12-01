/**
 * Shares one request between callers that ask for the same thing in the same synchronous run:
 * both panes and the Miller columns showing one folder are told about a change together, and
 * each would read the whole folder again. A later caller (any await, event or timer in
 * between) always gets a request of its own, so no answer is older than its question.
 * Callers must not change the shared result.
 */
export function sameTick<A extends unknown[], R>(
  request: (...args: A) => Promise<R>,
  keyOf: (...args: A) => string,
): (...args: A) => Promise<R> {
  const pending = new Map<string, Promise<R>>();
  return (...args: A) => {
    const key = keyOf(...args);
    let shared = pending.get(key);
    if (!shared) {
      if (!pending.size) queueMicrotask(() => pending.clear());
      shared = request(...args);
      pending.set(key, shared);
    }
    return shared;
  };
}
