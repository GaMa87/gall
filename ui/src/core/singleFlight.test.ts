import { describe, expect, it, vi } from "vitest";
import { singleFlight } from "./singleFlight";

describe("singleFlight", () => {
  it("ignores a second start while the first operation runs", async () => {
    const gate = singleFlight();
    let finish: () => void = () => {};
    const op = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
    const first = gate.run(op);
    expect(gate.active).toBe(true);
    await expect(gate.run(op)).resolves.toBeUndefined();
    expect(op).toHaveBeenCalledTimes(1);
    finish();
    await first;
    expect(gate.active).toBe(false);
  });

  it("opens again after a failure", async () => {
    const gate = singleFlight();
    await expect(gate.run(() => Promise.reject(new Error("no")))).rejects.toThrow("no");
    expect(gate.active).toBe(false);
    await expect(gate.run(async () => 7)).resolves.toBe(7);
  });
});
