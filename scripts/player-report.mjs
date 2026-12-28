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
 * Who stopped the video as the page hid. The player pauses in its own
 * `visibilitychange` listener, so it was the player if a listener that runs
 * before it saw the video playing and one that runs after it saw it paused.
 * Anything else is the browser, which pauses a silent video by itself later.
 */
function stoppedBy(changes) {
  const saw = (at, paused) =>
    changes.some((c) => c.at === at && c.visibility === "hidden" && c.paused === paused);
  return saw("first", false) && saw("last", true) ? "the player" : "the browser";
}

/**
 * The lines for one trip of the window out of sight and back, and why the check
 * failed if it did. `label` says how it went: `minimised`, or `hidden by the
 * close button`.
 *
 * `before` is the sample taken just before it went; `away` and `back` are two
 * samples each, some time apart. `changes` is what the two `visibilitychange`
 * listeners saw, `at` being `first` or `last`. `sizes` is the page's size before
 * and after.
 */
export function awayReport(label, { before, away, back, changes, sizes }) {
  const all = [
    [`before being ${label}`, before],
    [`${label} 1`, away[0]],
    [`${label} 2`, away[1]],
    ["back 1", back[0]],
    ["back 2", back[1]],
  ];
  const lines = all.map(([name, sample]) => sampleLine(name, sample));
  const failed = (failure) => ({ lines, failure: `${label}: ${failure}` });

  const over = all.find(([, sample]) => ranOut(sample));
  if (over) return failed(`the recording ran out during the check (sample ${over[0]})`);
  if (before.paused) return failed("the video was not playing just before");
  if (before.visibility !== "visible") {
    return failed(`the page was ${before.visibility}, not visible, just before`);
  }

  const heard = changes.some((change) => change.visibility === "hidden");
  const hidden = away.every((sample) => sample.visibility === "hidden");
  lines.push(
    `recorded: page hidden while ${label}: ${yesNo(hidden)} ` +
      `(visibilitychange heard: ${yesNo(heard)})`,
  );

  const stopped = !moving(away[0], away[1]);
  const who = stopped ? stoppedBy(changes) : "nothing";
  lines.push(
    `recorded: playback stopped while ${label}: ${yesNo(stopped)}, ` +
      `stopped by: ${who} (the file has no sound)`,
  );

  const resumed = stopped && moving(back[0], back[1]);
  lines.push(
    `recorded: playback resumed afterwards: ${stopped ? yesNo(resumed) : "it never stopped"}`,
  );

  if (!hidden) return failed("the page was not hidden");
  if (!heard) return failed("the page heard no visibilitychange");
  if (who !== "the player") return failed(`playback was stopped by ${who}, not the player`);
  if (back.some((sample) => sample.visibility !== "visible")) {
    return failed("the page was not visible again");
  }
  if (!resumed) return failed("playback did not resume");
  const { before: was, after: is } = sizes;
  if (was.width !== is.width || was.height !== is.height) {
    return failed(
      `the page came back ${is.width}x${is.height}, having been ${was.width}x${was.height}`,
    );
  }
  return { lines, failure: null };
}
