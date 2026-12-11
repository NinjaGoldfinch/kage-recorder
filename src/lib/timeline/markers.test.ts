import { describe, expect, it } from "vitest";
import type { MarkerRow } from "../../types";
import {
  isElder,
  isShown,
  MARKER_STYLE,
  markerLabel,
  markerStyle,
  markerTint,
  multikillLabel,
  splitByFootage,
} from "./markers";

const marker = (kind: string, payload: unknown = {}): MarkerRow =>
  ({
    id: 1,
    recording_id: 1,
    game_time_s: 0,
    video_time_s: 0,
    kind,
    payload_json: typeof payload === "string" ? payload : JSON.stringify(payload),
  }) as MarkerRow;

describe("markerLabel", () => {
  describe("the three that name somebody", () => {
    it("names who you killed, who killed you, and whose kill you helped with", () => {
      expect(markerLabel(marker("kill", { victim: "Zed" }))).toBe("Killed Zed");
      expect(markerLabel(marker("death", { killer: "Darius" }))).toBe("Killed by Darius");
      expect(markerLabel(marker("assist", { killer: "Lux", victim: "Zed" }))).toBe(
        "Lux killed Zed",
      );
    });

    it("names the champion rather than the player when the marker has one", () => {
      expect(markerLabel(marker("kill", { victim: "EnemyB#NA1", victim_champion: "Lux" }))).toBe(
        "Killed Lux",
      );
      expect(markerLabel(marker("death", { killer: "EnemyA#NA1", killer_champion: "Zed" }))).toBe(
        "Killed by Zed",
      );
      expect(
        markerLabel(
          marker("assist", {
            killer: "Blitz#NA1",
            killer_champion: "Garen",
            victim: "EnemyA#NA1",
            victim_champion: "Zed",
          }),
        ),
      ).toBe("Garen killed Zed");
    });

    it("falls back to the name where there is no champion", () => {
      // A marker recorded before champions were, and a turret, which is not
      // a player and has none.
      expect(
        markerLabel(marker("death", { killer: "Turret_T1_C_05_A", killer_champion: null })),
      ).toBe("Killed by Turret_T1_C_05_A");
      expect(markerLabel(marker("kill", { victim: "EnemyB", victim_champion: "" }))).toBe(
        "Killed EnemyB",
      );
    });

    it("shows a question mark rather than undefined for a missing name", () => {
      expect(markerLabel(marker("kill", {}))).toBe("Killed ?");
      expect(markerLabel(marker("kill", { victim: 42 }))).toBe("Killed ?");
    });
  });

  describe("the objectives, which name nobody", () => {
    it("says just the objective", () => {
      // `classify_event` only writes these when you took part, so the killer
      // is you or an ally, and printing it told you your own champion's name.
      expect(markerLabel(marker("baron", { killer: "Ahri" }))).toBe("Baron");
      expect(markerLabel(marker("herald", {}))).toBe("Herald");
      expect(markerLabel(marker("voidgrubs", {}))).toBe("Voidgrubs");
      expect(markerLabel(marker("turret", {}))).toBe("Turret");
      expect(markerLabel(marker("inhibitor", {}))).toBe("Inhibitor");
    });

    it("marks a steal, and only when it was said out loud", () => {
      // `undefined` is not "it wasn't stolen", it is "nobody asked": the flag
      // is absent on every marker recorded before steals were captured.
      expect(markerLabel(marker("baron", { stolen: true }))).toBe("Baron (stolen)");
      expect(markerLabel(marker("baron", { stolen: false }))).toBe("Baron");
      expect(markerLabel(marker("baron", {}))).toBe("Baron");
      expect(markerLabel(marker("baron", { stolen: "yes" }))).toBe("Baron");
    });

    it("keeps Elder apart from the elemental drakes", () => {
      // The elementals are interchangeable to someone scrubbing a VOD. Elder
      // usually decides the game and is a thing you go looking for by name.
      expect(markerLabel(marker("dragon", { dragon_type: "Elder" }))).toBe("Elder Dragon");
      expect(markerLabel(marker("dragon", { dragon_type: "Fire" }))).toBe("Dragon");
      expect(markerLabel(marker("dragon", {}))).toBe("Dragon");
    });

    it("combines Elder with a steal", () => {
      expect(markerLabel(marker("dragon", { dragon_type: "elder", stolen: true }))).toBe(
        "Elder Dragon (stolen)",
      );
    });
  });

  describe("the ones that were constants dressed as data", () => {
    it("says just Ace and First Blood", () => {
      // `Ace` is only recorded when you landed the closing kill, `FirstBlood`
      // only when you got it, so a "— your team" suffix said nothing.
      expect(markerLabel(marker("ace", { team: "ORDER" }))).toBe("Ace");
      expect(markerLabel(marker("first_blood", {}))).toBe("First Blood");
    });
  });

  it("names a multikill by its streak", () => {
    expect(markerLabel(marker("multikill", { kill_streak: 3 }))).toBe("Triple Kill");
  });

  it("falls back to the kind for something it has never heard of", () => {
    // `kind` is a TEXT column and a newer build can write one this build does
    // not know. A blank label would be worse than the raw word.
    expect(markerLabel(marker("supermassive_objective", {}))).toBe("supermassive_objective");
  });

  it("survives a payload that is not JSON", () => {
    expect(markerLabel(marker("kill", "not json at all"))).toBe("Killed ?");
    expect(markerLabel(marker("baron", "{"))).toBe("Baron");
  });
});

describe("multikillLabel", () => {
  it("uses the names everyone uses", () => {
    expect(multikillLabel(2)).toBe("Double Kill");
    expect(multikillLabel(5)).toBe("Penta Kill");
  });

  it("counts up beyond a penta rather than inventing a word", () => {
    // Either a pentakill already, or a game mode where counting up is the
    // wrong answer. Neither has a name worth guessing.
    expect(multikillLabel(7)).toBe("7× Multikill");
  });

  it("falls back when the streak is not a number", () => {
    expect(multikillLabel(undefined)).toBe("Multikill");
    expect(multikillLabel("three")).toBe("Multikill");
  });
});

describe("isElder", () => {
  it("is case- and whitespace-insensitive", () => {
    expect(isElder({ dragon_type: "  ELDER " })).toBe(true);
    expect(isElder({ dragon_type: "elder" })).toBe(true);
  });

  it("is false for anything else", () => {
    expect(isElder({ dragon_type: "Mountain" })).toBe(false);
    expect(isElder({})).toBe(false);
    expect(isElder({ dragon_type: 1 })).toBe(false);
  });
});

describe("markerStyle", () => {
  it("gives every known kind an icon and says whose it is", () => {
    expect(markerStyle(marker("kill")).icon).toBe("swords");
    expect(markerStyle(marker("death")).icon).toBe("skull");
    expect(markerStyle(marker("kill")).ours).toBe(true);
    expect(markerStyle(marker("death")).ours).toBe(false);
  });

  it("makes every kind but a death ours, with an icon of its own", () => {
    const kinds = Object.keys(MARKER_STYLE);
    for (const kind of kinds) {
      expect(markerStyle(marker(kind)).ours).toBe(kind !== "death");
    }
    expect(new Set(kinds.map((k) => MARKER_STYLE[k].icon)).size).toBe(kinds.length);
  });

  it("still draws a marker it has never heard of", () => {
    // A marker that vanished would be worse than a muted dot.
    const style = markerStyle(marker("from_the_future"));
    expect(style.icon).toBe("circle-dot");
    expect(style.label).toBe("from_the_future");
    expect(style.ours).toBeNull();
  });
});

describe("markerTint", () => {
  const kill = markerStyle(marker("kill"));
  const death = markerStyle(marker("death"));
  const unknown = markerStyle(marker("from_the_future"));

  it("tints ours in our side's colour and a death in the other's", () => {
    expect(markerTint(kill, "blue")).toBe("team-blue");
    expect(markerTint(death, "blue")).toBe("team-red");
    expect(markerTint(kill, "red")).toBe("team-red");
    expect(markerTint(death, "red")).toBe("team-blue");
  });

  it("is text-2 for a known kind when the side is unknown", () => {
    expect(markerTint(kill, null)).toBe("text-2");
    expect(markerTint(death, null)).toBe("text-2");
  });

  it("is muted for a kind it does not know, whatever the side", () => {
    for (const side of ["blue", "red", null] as const) {
      expect(markerTint(unknown, side)).toBe("muted");
    }
  });
});

describe("splitByFootage", () => {
  const at = (video_time_s: number, id = video_time_s): MarkerRow =>
    ({
      id,
      recording_id: 1,
      game_time_s: video_time_s,
      video_time_s,
      kind: "kill",
      payload_json: "{}",
    }) as MarkerRow;

  it("keeps markers the file reaches", () => {
    const { inside, beyond } = splitByFootage([at(10), at(60)], 120);
    expect(inside.map((m) => m.video_time_s)).toEqual([10, 60]);
    expect(beyond).toEqual([]);
  });

  it("separates the ones past the end rather than dropping them", () => {
    // They are real events, and for a recording whose finalize never ran they
    // are the only record that they happened (#150).
    const { inside, beyond } = splitByFootage([at(10), at(200)], 120);
    expect(inside.map((m) => m.video_time_s)).toEqual([10]);
    expect(beyond.map((m) => m.video_time_s)).toEqual([200]);
  });

  it("keeps a marker exactly at the end", () => {
    // The last frame is in the file. Only past it is not.
    expect(splitByFootage([at(120)], 120).inside).toHaveLength(1);
  });

  it("draws everything while the duration is still unknown", () => {
    // Before `loadedmetadata` lands the duration is 0, and treating that as
    // "no footage" would empty the whole timeline for a frame.
    for (const unknown of [0, Number.NaN, Number.POSITIVE_INFINITY, -1]) {
      const { inside, beyond } = splitByFootage([at(10), at(200)], unknown);
      expect(inside, String(unknown)).toHaveLength(2);
      expect(beyond, String(unknown)).toHaveLength(0);
    }
  });

  it("holds the order it was given, in both halves", () => {
    const { inside, beyond } = splitByFootage([at(5), at(300), at(9), at(400)], 60);
    expect(inside.map((m) => m.video_time_s)).toEqual([5, 9]);
    expect(beyond.map((m) => m.video_time_s)).toEqual([300, 400]);
  });

  it("copies rather than aliasing, so a caller cannot sort the store's array", () => {
    const markers = [at(10)];
    const { inside } = splitByFootage(markers, 120);
    expect(inside).not.toBe(markers);
  });

  it("says nothing is beyond an empty list", () => {
    expect(splitByFootage([], 120)).toEqual({ inside: [], beyond: [] });
  });
});

describe("isShown", () => {
  it("hides the announcer's kinds, which repeat a kill the review already shows", () => {
    expect(isShown(marker("multikill"))).toBe(false);
    expect(isShown(marker("first_blood"))).toBe(false);
    expect(isShown(marker("ace"))).toBe(false);
  });

  it("shows everything else, including a kind it has never heard of", () => {
    for (const kind of ["kill", "death", "assist", "dragon", "turret", "supermassive_objective"]) {
      expect(isShown(marker(kind))).toBe(true);
    }
  });
});
