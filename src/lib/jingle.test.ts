import { describe, expect, test } from "bun:test";
import { JINGLE_LOOP, JINGLE_NOTES, jingleDuration, startJingle, stopJingle } from "./jingle";

describe("the jingle", () => {
  test("schedules its notes in playing order", () => {
    const starts = JINGLE_NOTES.map((note) => note.start);
    expect(starts).toEqual([...starts].sort((a, b) => a - b));
  });

  test("gives every note a positive duration and gain", () => {
    for (const note of JINGLE_NOTES) {
      expect(note.start).toBeGreaterThanOrEqual(0);
      expect(note.duration).toBeGreaterThan(0);
      expect(note.gain).toBeGreaterThan(0);
      expect(note.frequency).toBeGreaterThan(0);
    }
  });

  test("lands on its highest note", () => {
    const highest = Math.max(...JINGLE_NOTES.map((note) => note.frequency));
    const last = JINGLE_NOTES.reduce((latest, note) => (note.start > latest.start ? note : latest));

    expect(last.frequency).toBe(highest);
  });

  test("lasts as long as its longest note", () => {
    const ends = JINGLE_NOTES.map((note) => note.start + note.duration);

    expect(jingleDuration()).toBe(Math.max(...ends));
  });

  test("leaves a short breath between two turns of the crank", () => {
    expect(JINGLE_LOOP).toBeGreaterThan(jingleDuration());
    expect(JINGLE_LOOP).toBeLessThan(jingleDuration() + 0.5);
  });
});

// Bun exposes no Web Audio; this is also the guard for any non-browser host.
test.skipIf(typeof AudioContext !== "undefined")(
  "stays silent instead of throwing without Web Audio",
  () => {
    expect(startJingle()).toBe(false);
    expect(() => stopJingle()).not.toThrow();
  },
);
