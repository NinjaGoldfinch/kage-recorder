/**
 * What "Quit" means, now that the recorder is a different process. WS3, #136.
 *
 * The close button's `quit` option used to end the window and nothing else.
 * The daemon kept recording, kept its tray icon, and the app was visibly still
 * running: the setting said one thing and did another, which is worse than not
 * offering it.
 *
 * ## One command, in the window's own process
 *
 * `quit_app` stops the recorder, if there is one, then ends this process. It
 * is not two calls from here, because with no recorder there is nothing to
 * send the first one to, and only that process knows whether one is starting.
 *
 * ## The question belongs in this window
 *
 * The daemon has a confirmation of its own for tray Quit, a `MessageBoxW` with
 * no owner window. That is right for a tray click and wrong for this one: a
 * modal with no owner can appear *behind* the window the person just clicked,
 * and they would be looking at a window that had stopped responding to its own
 * close button. So the daemon refuses instead, answers `recordingInFlight`,
 * and the dialog below is the one that asks.
 */

import { call } from "../../bridge";
import { clearToast, toast } from "./toast.svelte";

/** What `quit_app` answered. Mirrors `ui::quit::Outcome::payload`. */
type QuitOutcome =
  | { outcome: "ending" }
  | { outcome: "recordingInFlight" }
  | { outcome: "stillStarting" };

const WAITING = "Waiting for the recorder, then Kage will quit.";
const STILL_STARTING =
  "Kage did not quit because the recorder is still starting. It may be updating your library. Try again in a few minutes.";

/** A second Quit does nothing until the first has finished. */
let quitting = false;

/**
 * Who asks the question.
 *
 * `QuitDialog.svelte` owns the `<dialog>` since WS4.6 and registers itself
 * here on mount. A `null` asker means no way to ask, and quitting anyway would
 * end a recording nobody agreed to lose, so it answers "no".
 */
let asker: (() => Promise<boolean>) | null = null;

export function setQuitAsker(ask: (() => Promise<boolean>) | null) {
  asker = ask;
}

function askAboutTheRecording(): Promise<boolean> {
  return asker?.() ?? Promise.resolve(false);
}

async function askToQuit(force: boolean): Promise<QuitOutcome> {
  const slow = setTimeout(() => toast(WAITING, "info", { stay: true }), 1000);
  try {
    return await call<QuitOutcome>("quit_app", { force });
  } finally {
    clearTimeout(slow);
    clearToast(WAITING);
  }
}

/**
 * The whole flow, from the close button to a process that is gone.
 *
 * Exported for `main.ts` to hang off the `quit-requested` event that `lib.rs`
 * raises when the close action is `quit`.
 */
export async function quitEverything() {
  if (quitting) return;
  quitting = true;
  try {
    let answer = await askToQuit(false);

    // A loop, because a recorder lost while being asked to stop is replaced by
    // one that asks its own question.
    while (answer.outcome === "recordingInFlight") {
      if (!(await askAboutTheRecording())) return;
      // Asked again with the person's answer rather than trusting the first
      // reply: a game can end between the question and the click, and the
      // daemon deciding twice is cheaper than this side deciding once.
      answer = await askToQuit(true);
    }

    if (answer.outcome === "stillStarting") {
      toast(STILL_STARTING, "error");
    } else if (answer.outcome !== "ending") {
      toast("The recorder would not stop, so nothing was quit.", "error");
    }
  } catch (err) {
    // Reported rather than swallowed: the window is still here, the close
    // button appears to have done nothing, and the reason is the only thing
    // that makes that intelligible.
    toast(`Could not quit: ${err}`, "error");
  } finally {
    quitting = false;
  }
}
