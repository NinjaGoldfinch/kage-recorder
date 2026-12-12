/**
 * The note editor over the player: which note it is open on, if any.
 *
 * It sits over the player rather than in the rail, so it works in theatre
 * mode without unfolding anything. Pausing the video is the player's part.
 */

import type { Note, NoteKind } from "../contract/types";
import { addNote, gameReview, updateNote } from "../stores/gameReview.svelte";
import { review } from "../stores/review.svelte";
import { noteStampMs } from "./notes";

export class NoteComposer {
  /** Its game time in ms, and for an edit, the note being rewritten. A new
   *  note carries no `note`. */
  composing = $state<{ tsMs: number; note?: Note } | null>(null);

  /** Opens a new note at the playhead, stamped in game time. Does nothing
   *  without a game review to put it in. */
  openAt = (videoTimeS: number) => {
    if (!gameReview.current) return;
    this.composing = {
      tsMs: noteStampMs(
        videoTimeS,
        gameReview.current.game.recording_offset_ms,
        review.markers,
        review.samples,
      ),
    };
  };

  /** Opens a saved note in the same editor, over the player: the Events tab's
   *  edit button. Here it has the room `n` has, and the rail does not need
   *  scrolling to find it. */
  edit = (note: Note) => {
    this.composing = { tsMs: note.ts_ms, note };
  };

  save = async (kind: NoteKind, body: string) => {
    const open = this.composing;
    if (!open) return;
    const saved = open.note
      ? await updateNote(open.note.id, kind, body)
      : await addNote(open.tsMs, kind, body);
    // The editor may have been closed, or opened on another note, meanwhile.
    if (saved && this.composing === open) this.composing = null;
  };

  cancel = () => {
    this.composing = null;
  };
}
