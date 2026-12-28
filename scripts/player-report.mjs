// What the WebView2 player check records, as plain lines.
//
// `scripts/player-webview2.mjs` samples the window; these functions say what
// the samples mean. They do no I/O, so `just check` covers them on Linux.

/** A video this close to its duration has run out. */
const END_MARGIN_S = 0.05;

/** `currentTime` moving by more than this between two samples is playing. */
const MOVED_S = 0.02;

/** Whether `currentTime` advanced between two samples of a playing video. */
export function moving(first, second) {
  return !second.paused && second.currentTime - first.currentTime > MOVED_S;
}

/** Whether `pause` arrived when the player paused and unloaded its file. */
export function pauseLine(events) {
  const fate = events.includes("pause") ? "fired" : "dropped";
  return `recorded: pause event when the file is unloaded: ${fate}`;
}

const yesNo = (value) => (value ? "yes" : "no");

const sampleLine = (label, s) =>
  `recorded: sample ${label}: visibility=${s.visibility} paused=${s.paused} ` +
  `currentTime=${s.currentTime.toFixed(2)} ended=${s.ended} duration=${s.duration.toFixed(2)}`;

const ranOut = (s) => s.ended || s.currentTime >= s.duration - END_MARGIN_S;

/**
 * The lines for the minimise check, and why it proves nothing if it does.
 *
 * `before` is the sample taken just before minimising; `minimised` and
 * `restored` are two samples each, some time apart. `changes` is what a
 * `visibilitychange` listener added after the player's saw: the player pauses
 * in its own listener, so `paused` is already true there if it was the player,
 * and still false if the browser pauses the video afterwards.
 */
export function minimiseReport({ before, minimised, restored, changes }) {
  const all = [
    ["before minimising", before],
    ["minimised 1", minimised[0]],
    ["minimised 2", minimised[1]],
    ["restored 1", restored[0]],
    ["restored 2", restored[1]],
  ];
  const lines = all.map(([label, sample]) => sampleLine(label, sample));
  const failed = (failure) => ({ lines, failure });

  const over = all.find(([, sample]) => ranOut(sample));
  if (over) return failed(`the recording ran out during the minimise check (sample ${over[0]})`);
  if (before.paused) return failed("the video was not playing just before minimising");
  if (before.visibility !== "visible") {
    return failed(`the page was ${before.visibility}, not visible, just before minimising`);
  }

  const heard = changes.some((change) => change.visibility === "hidden");
  const hidden = minimised.some((sample) => sample.visibility === "hidden");
  lines.push(
    `recorded: page hidden while minimised: ${yesNo(hidden)} ` +
      `(visibilitychange heard: ${yesNo(heard)})`,
  );

  const stopped = !moving(minimised[0], minimised[1]);
  let who = "nothing";
  if (stopped) {
    const byPlayer = changes.some((change) => change.visibility === "hidden" && change.paused);
    who = byPlayer ? "the player" : "the browser";
  }
  lines.push(
    `recorded: playback stopped while minimised: ${yesNo(stopped)}, ` +
      `stopped by: ${who} (the file has no sound)`,
  );

  let resumed = "it never stopped";
  if (stopped) resumed = yesNo(moving(restored[0], restored[1]));
  lines.push(`recorded: playback resumed on restore: ${resumed}`);
  return { lines, failure: null };
}
