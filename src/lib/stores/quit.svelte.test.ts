import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/**
 * What "Quit" means now that the recorder is a different process.
 *
 * The close button's `quit` option used to end the window and nothing else:
 * the daemon kept recording, kept its tray icon, and the app was visibly still
 * running. The setting said one thing and did another, which is worse than not
 * offering it.
 *
 * **One command.** `quit_app` stops the recorder, if there is one, and ends the
 * window's process; this side asks the question and says what happened.
 */

const call = vi.hoisted(() => vi.fn());
vi.mock("../../bridge", () => ({ call, hasDevCommands: vi.fn(), assetUrl: (p: string) => p }));
const toast = vi.hoisted(() => vi.fn());
const clearToast = vi.hoisted(() => vi.fn());
vi.mock("./toast.svelte", () => ({ toast, clearToast }));

let quit: typeof import("./quit.svelte");

beforeEach(async () => {
  vi.resetModules();
  call.mockReset();
  toast.mockReset();
  clearToast.mockReset();
  quit = await import("./quit.svelte");
});

afterEach(() => {
  quit.setQuitAsker(null);
});

const ENDING = { outcome: "ending" };
const RECORDING = { outcome: "recordingInFlight" };
const forces = () => call.mock.calls.map((c) => c[1].force);

describe("quitting with nothing recording", () => {
  it("asks the window's process once", async () => {
    call.mockResolvedValueOnce(ENDING);
    await quit.quitEverything();

    expect(call.mock.calls).toEqual([["quit_app", { force: false }]]);
    expect(toast).not.toHaveBeenCalled();
  });

  it("never asks when the daemon did not refuse", async () => {
    const ask = vi.fn().mockResolvedValue(true);
    quit.setQuitAsker(ask);
    call.mockResolvedValueOnce(ENDING);

    await quit.quitEverything();
    expect(ask).not.toHaveBeenCalled();
  });
});

describe("quitting mid-recording", () => {
  it("asks, and stops when the answer is no", async () => {
    // The daemon refuses rather than putting up its own modal: a `MessageBoxW`
    // with no owner window can appear *behind* the window the person just
    // clicked.
    const ask = vi.fn().mockResolvedValue(false);
    quit.setQuitAsker(ask);
    call.mockResolvedValueOnce(RECORDING);

    await quit.quitEverything();

    expect(ask).toHaveBeenCalledOnce();
    expect(forces()).toEqual([false]);
  });

  it("asks the daemon again with the answer rather than trusting the first reply", async () => {
    // A game can end between the question and the click, and the daemon
    // deciding twice is cheaper than this side deciding once.
    quit.setQuitAsker(vi.fn().mockResolvedValue(true));
    call.mockResolvedValueOnce(RECORDING).mockResolvedValueOnce(ENDING);

    await quit.quitEverything();

    expect(forces()).toEqual([false, true]);
  });

  it("asks the person again when the recorder was lost and asks again", async () => {
    const ask = vi.fn().mockResolvedValue(true);
    quit.setQuitAsker(ask);
    call
      .mockResolvedValueOnce(RECORDING)
      .mockResolvedValueOnce(RECORDING)
      .mockResolvedValueOnce(ENDING);

    await quit.quitEverything();

    expect(ask).toHaveBeenCalledTimes(2);
    expect(forces()).toEqual([false, true, true]);
  });

  it("refuses to quit when there is nothing to ask with", async () => {
    // No dialog means no way to ask, and quitting anyway would end a recording
    // nobody agreed to lose.
    call.mockResolvedValueOnce(RECORDING);
    await quit.quitEverything();
    expect(forces()).toEqual([false]);
  });
});

describe("while the recorder is starting", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("says it is waiting after a second, until the answer comes", async () => {
    vi.useFakeTimers();
    let answer: (value: unknown) => void = () => {};
    call.mockReturnValueOnce(
      new Promise((resolve) => {
        answer = resolve;
      }),
    );
    const quitting = quit.quitEverything();
    const waiting = "Waiting for the recorder, then Kage will quit.";

    await vi.advanceTimersByTimeAsync(999);
    expect(toast).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(toast).toHaveBeenCalledWith(waiting, "info", { stay: true });
    expect(clearToast).not.toHaveBeenCalled();

    answer(ENDING);
    await quitting;
    expect(clearToast).toHaveBeenCalledWith(waiting);
  });

  it("says so when the wait runs out", async () => {
    call.mockResolvedValueOnce({ outcome: "stillStarting" });
    await quit.quitEverything();
    expect(toast).toHaveBeenCalledWith(
      expect.stringContaining("the recorder is still starting"),
      "error",
    );
  });

  it("does nothing on a second Quit until the first has finished", async () => {
    let answer: (value: boolean) => void = () => {};
    quit.setQuitAsker(
      () =>
        new Promise((resolve) => {
          answer = resolve;
        }),
    );
    call.mockResolvedValueOnce(RECORDING);
    const first = quit.quitEverything();
    await vi.waitFor(() => expect(call).toHaveBeenCalledOnce());

    await quit.quitEverything();
    expect(call).toHaveBeenCalledOnce();

    answer(false);
    await first;
    call.mockResolvedValueOnce(ENDING);
    await quit.quitEverything();
    expect(call).toHaveBeenCalledTimes(2);
  });
});

describe("when it does not work", () => {
  it("says so rather than leaving a window that appears to ignore its own close button", async () => {
    call.mockResolvedValueOnce({ outcome: "somethingElse" });
    await quit.quitEverything();

    expect(toast).toHaveBeenCalledWith(
      "The recorder would not stop, so nothing was quit.",
      "error",
    );
  });

  it("reports a failure with its reason", async () => {
    call.mockRejectedValueOnce("they are from different builds");
    await quit.quitEverything();
    expect(toast).toHaveBeenCalledWith(expect.stringContaining("different builds"), "error");
  });
});
