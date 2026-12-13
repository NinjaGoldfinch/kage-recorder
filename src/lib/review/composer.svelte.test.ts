import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Note } from "../contract/types";

/** The note editor over the player: what it opens on, and when it closes. */

const gameReview = vi.hoisted(() => ({
  current: null as null | { game: { recording_offset_ms: number | null } },
}));
const addNote = vi.hoisted(() => vi.fn());
const updateNote = vi.hoisted(() => vi.fn());
vi.mock("../stores/gameReview.svelte", () => ({ gameReview, addNote, updateNote }));
vi.mock("../stores/review.svelte", () => ({ review: { markers: [], samples: [] } }));

import { NoteComposer } from "./composer.svelte";

const note: Note = { id: 7, game_id: 1, ts_ms: 61000, kind: "good", body: "nice", created_at: 1 };

let composer: NoteComposer;

beforeEach(() => {
  addNote.mockReset();
  updateNote.mockReset();
  gameReview.current = { game: { recording_offset_ms: null } };
  composer = new NoteComposer();
});

describe("opening at the playhead", () => {
  it("stamps the note in milliseconds", () => {
    composer.openAt(12.3456);
    expect(composer.composing).toEqual({ tsMs: 12346 });
  });

  it("stamps through the game's stored offset", () => {
    gameReview.current = { game: { recording_offset_ms: 5000 } };
    composer.openAt(30);
    expect(composer.composing?.tsMs).toBe(35000);
  });

  it("does nothing without a game review", () => {
    gameReview.current = null;
    composer.openAt(12);
    expect(composer.composing).toBeNull();
  });
});

describe("editing", () => {
  it("opens on the saved note, at its own time", () => {
    composer.edit(note);
    expect(composer.composing).toEqual({ tsMs: 61000, note });
  });
});

describe("saving", () => {
  it("adds a new note and closes", async () => {
    addNote.mockResolvedValue({ ...note });
    composer.openAt(12);
    await composer.save("mistake", "late");

    expect(addNote).toHaveBeenCalledWith(12000, "mistake", "late");
    expect(composer.composing).toBeNull();
  });

  it("updates an edited note and closes", async () => {
    updateNote.mockResolvedValue(true);
    composer.edit(note);
    await composer.save("note", "better");

    expect(updateNote).toHaveBeenCalledWith(7, "note", "better");
    expect(addNote).not.toHaveBeenCalled();
    expect(composer.composing).toBeNull();
  });

  it("stays open when the save fails, so the text is not lost", async () => {
    addNote.mockResolvedValue(null);
    composer.openAt(12);
    await composer.save("note", "x");
    expect(composer.composing).toEqual({ tsMs: 12000 });

    updateNote.mockResolvedValue(false);
    composer.edit(note);
    await composer.save("note", "x");
    expect(composer.composing).toEqual({ tsMs: 61000, note });
  });

  it("does not close an editor opened after the save began", async () => {
    let finish: (v: boolean) => void = () => {};
    updateNote.mockReturnValue(new Promise<boolean>((r) => (finish = r)));
    composer.edit(note);
    const saving = composer.save("note", "x");
    composer.cancel();
    composer.edit(note);
    finish(true);
    await saving;
    expect(composer.composing).toEqual({ tsMs: 61000, note });
  });

  it("does nothing when nothing is open", async () => {
    await composer.save("note", "x");
    expect(addNote).not.toHaveBeenCalled();
    expect(updateNote).not.toHaveBeenCalled();
  });
});

describe("cancelling", () => {
  it("closes without saving", () => {
    composer.edit(note);
    composer.cancel();
    expect(composer.composing).toBeNull();
    expect(updateNote).not.toHaveBeenCalled();
  });
});
