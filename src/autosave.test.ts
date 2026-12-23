import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { Autosave } from "./autosave";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

/** A disk that refuses a save when its content is not the expected one, like the Rust side. */
function disk(content: string) {
  const it = {
    content,
    write: vi.fn(async (_path: string, text: string, expected: string) => {
      await new Promise((done) => setTimeout(done, 100));
      if (it.content !== expected) throw "changed";
      it.content = text;
    }),
  };
  return it;
}

test("saves by itself, even if the user never stops typing", async () => {
  const d = disk("");
  const file = new Autosave("a.tex", "", d.write, () => {});
  for (let i = 1; i <= 15; i++) {
    file.changed(() => "x".repeat(i));
    await vi.advanceTimersByTimeAsync(100);
  }
  expect(d.content).not.toBe("");
  await vi.advanceTimersByTimeAsync(2000);
  expect(d.content).toBe("x".repeat(15));
});

test("flush also saves what is typed during a write, one write at a time", async () => {
  const d = disk("");
  const file = new Autosave("a.tex", "", d.write, () => {});
  file.changed(() => "one");
  const first = file.flush();
  await vi.advanceTimersByTimeAsync(50);
  file.changed(() => "one two");
  const second = file.flush();
  await vi.runAllTimersAsync();
  expect(await Promise.all([first, second])).toEqual([true, true]);
  expect(d.content).toBe("one two");
  expect(d.write).toHaveBeenCalledTimes(2);
});

test("a refused save keeps the text and says so, then discard lets go", async () => {
  const d = disk("");
  const report = vi.fn();
  const file = new Autosave("a.tex", "", d.write, report);
  d.content = "by Marco";
  file.changed(() => "mine");
  const result = file.flush();
  await vi.runAllTimersAsync();
  expect(await result).toBe(false);
  expect(report).toHaveBeenLastCalledWith({ error: "changed" });
  expect([d.content, file.text, file.clean]).toEqual(["by Marco", "mine", false]);
  file.discard();
  expect(await file.flush()).toBe(true);
  expect(d.content).toBe("by Marco");
});
