import { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { marks, marksOf, Others, titleAt } from "./others";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

const place = (from: number, to: number) => ({ from, to, author: "Anna", date: "2026-01-02" });

function setup() {
  const view = {
    state: EditorState.create({ doc: "uno\ndue\ntre", extensions: marks }),
    dispatch(spec: object) {
      this.state = this.state.update(spec).state;
    },
  };
  const file = { path: "main.tex", clean: true };
  const listed = vi.fn();
  const blocked = vi.fn(() => false);
  const others = new Others({
    view: () => view as unknown as EditorView,
    file: () => file,
    blocked,
    listed,
    here: () => {},
  });
  const lines = () =>
    [1, 2, 3, 4].filter((n) => n <= view.state.doc.lines && titleAt(view.state.doc, view.state.field(marks), view.state.doc.line(n).from));
  return { view, file, others, listed, lines, blocked };
}

test("keeps inside the document the lines it is told", () => {
  const { doc } = EditorState.create({ doc: "a\nb" });
  expect(marksOf([place(0, 9)], doc)[0]).toMatchObject({ from: 0, to: 3 });
});

test("follows the words through the edits", async () => {
  const { view, others, lines } = setup();
  vi.mocked(invoke).mockResolvedValue({ files: ["main.tex"], places: [place(2, 2)] });
  await others.refresh();
  expect(lines()).toEqual([2]);
  view.dispatch({ changes: { from: 4, insert: "nuova\n" } });
  expect(lines()).toEqual([3]);
  view.dispatch({ changes: { from: 9, to: 14 } });
  expect(lines()).toEqual([]);
});

test("asks again when the text changed before the answer", async () => {
  const { view, others, listed, lines } = setup();
  vi.mocked(invoke).mockImplementation(async () => {
    view.dispatch({ changes: { from: 0, insert: "x\n" } });
    return { files: ["main.tex"], places: [place(1, 1)] };
  });
  await others.refresh();
  expect(listed).not.toHaveBeenCalled();
  vi.mocked(invoke).mockResolvedValue({ files: ["main.tex"], places: [place(1, 1)] });
  await vi.advanceTimersByTimeAsync(1000);
  expect(lines()).toEqual([1]);
});

test("drops the answer of a project that is gone, and waits for the text to be saved", async () => {
  const { file, others, listed } = setup();
  vi.mocked(invoke).mockImplementation(async () => {
    others.reset();
    return { files: ["old.tex"], places: [] };
  });
  await others.refresh();
  expect(listed.mock.calls).toEqual([[[], false]]);
  file.clean = false;
  vi.mocked(invoke).mockClear();
  await others.refresh();
  expect(invoke).not.toHaveBeenCalled();
  others.reset();
});

test("reads nothing while the files are being replaced", async () => {
  const { others, blocked } = setup();
  vi.mocked(invoke).mockClear().mockResolvedValue({ files: [], places: [] });
  blocked.mockReturnValueOnce(true);
  await others.refresh();
  expect(invoke).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1000);
  expect(invoke).toHaveBeenCalledOnce();
});

test("keeps one call in flight, and drops an answer that is already old", async () => {
  const { others, listed } = setup();
  const calls: { resolve: (value: unknown) => void; reject: (error: unknown) => void }[] = [];
  vi.mocked(invoke)
    .mockReset()
    .mockImplementation(() => new Promise((resolve, reject) => void calls.push({ resolve, reject })));
  const done = others.refresh();
  others.refresh();
  others.refresh();
  expect(calls).toHaveLength(1);
  calls[0].reject("no");
  await vi.advanceTimersByTimeAsync(0);
  others.reset();
  others.refresh();
  calls[1].resolve({ files: ["old.tex"], places: [] });
  await vi.advanceTimersByTimeAsync(0);
  calls[2].resolve({ files: ["new.tex"], places: [] });
  await done;
  expect(calls).toHaveLength(3);
  expect(listed.mock.calls).toEqual([[[], false], [["new.tex"], false]]);
});
