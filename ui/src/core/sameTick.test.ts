import { describe, expect, it } from "vitest";
import { sameTick } from "./sameTick";

const counting = () => {
  const calls: string[] = [];
  const list = sameTick(
    async (path: string, hidden: boolean) => {
      calls.push(`${path} ${hidden}`);
      return [calls.length];
    },
    (path, hidden) => JSON.stringify([path, hidden]),
  );
  return { calls, list };
};

describe("sameTick", () => {
  it("asks once for callers in the same run and gives each the answer", async () => {
    const { calls, list } = counting();
    const [a, b, c] = await Promise.all([list("/a", false), list("/a", false), list("/a", false)]);
    expect(calls).toEqual(["/a false"]);
    expect(a).toBe(b);
    expect(b).toBe(c);
  });

  it("keeps different questions apart", async () => {
    const { calls, list } = counting();
    await Promise.all([list("/a", false), list("/a", true), list("/b", false)]);
    expect(calls).toEqual(["/a false", "/a true", "/b false"]);
  });

  it("asks again as soon as anything came in between, also while the first is still running", async () => {
    const calls: number[] = [];
    const never = sameTick(() => {
      calls.push(1);
      return new Promise<void>(() => {});
    }, () => "same");
    void never();
    await Promise.resolve();
    void never();
    await new Promise((done) => setTimeout(done, 0));
    void never();
    expect(calls).toHaveLength(3);
  });

  it("hands a failure to every caller and forgets it", async () => {
    let calls = 0;
    const fails = sameTick(async () => {
      calls++;
      throw new Error("gone");
    }, () => "same");
    const both = await Promise.allSettled([fails(), fails()]);
    expect(both.map((r) => r.status)).toEqual(["rejected", "rejected"]);
    expect(calls).toBe(1);
    await expect(fails()).rejects.toThrow("gone");
    expect(calls).toBe(2);
  });
});
