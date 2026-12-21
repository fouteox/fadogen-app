import { describe, expect, test } from "bun:test";
import {
  advanceCrank,
  CASE_FLOOR,
  CRANK_ATTACHMENT,
  crankPose,
  GRIP_RADIUS,
  projectLogoPoint,
  svgMatrix,
} from "./logo-motion";

test("holds the compressed ground shadow while the welcome logo's shadows fade", async () => {
  const artwork = await Bun.file(new URL("../assets/welcome.svg", import.meta.url)).text();
  const ground = artwork.match(/\.fd-ground\s*\{([^}]+)\}/)?.[1];
  expect(ground).toMatch(/animation:\s*fd-ground\b[^;]*\b(forwards|both)\b/);
});

describe("the crank geometry", () => {
  test("starts exactly where the authored SVG places both moving parts", async () => {
    const artwork = await Bun.file(new URL("../assets/logo.svg", import.meta.url)).text();
    const rest = crankPose(0);
    expect(artwork).toContain(`data-logo-arm="" transform="${svgMatrix(rest.arm)}"`);
    expect(artwork).toContain(`data-logo-grip="" transform="${svgMatrix(rest.grip)}"`);
  });
  test("keeps its shaft on the axle throughout a turn", () => {
    const axle = projectLogoPoint(0, 0, 50);
    for (let angle = 0; angle <= Math.PI * 2; angle += Math.PI / 12) {
      const { arm } = crankPose(angle);
      expect(arm[4]).toBeCloseTo(axle.x, 8);
      expect(arm[5]).toBeCloseTo(axle.y, 8);
    }
  });

  test("keeps the grip attached while its own axis stays parallel to the axle", () => {
    const rest = crankPose(0);
    for (let angle = 0; angle < Math.PI * 2; angle += Math.PI / 16) {
      const { arm, grip } = crankPose(angle);
      expect(grip.slice(0, 4)).toEqual(rest.grip.slice(0, 4));
      const { x, y } = CRANK_ATTACHMENT;
      expect(grip[4]).toBeCloseTo(arm[0] * x + arm[2] * y + arm[4], 8);
      expect(grip[5]).toBeCloseTo(arm[1] * x + arm[3] * y + arm[5], 8);
    }
  });

  test("closes its orbit without a seam", () => {
    const rest = crankPose(0);
    const fullTurn = crankPose(2 * Math.PI);
    for (const part of ["arm", "grip"] as const) {
      rest[part].forEach((value, index) => expect(fullTurn[part][index]).toBeCloseTo(value, 8));
    }
  });

  test("leaves clearance under the grip when the case rests on a table", async () => {
    const artwork = await Bun.file(new URL("../assets/logo.svg", import.meta.url)).text();
    expect(artwork).toMatch(new RegExp(`data-logo-grip=""[^>]*>\\s*<circle r="${GRIP_RADIUS}"`));
    const lowestPoint = Math.hypot(CRANK_ATTACHMENT.x, CRANK_ATTACHMENT.y) + GRIP_RADIUS;
    expect(CASE_FLOOR - lowestPoint).toBeGreaterThan(16);
  });

  test("uses the same projection for the wheel and the grip caps", () => {
    const { grip } = crankPose(0);
    const origin = projectLogoPoint(0, 0, 0);
    const x = projectLogoPoint(1, 0, 0);
    const y = projectLogoPoint(0, 1, 0);
    expect(grip[0]).toBeCloseTo(x.x - origin.x, 8);
    expect(grip[1]).toBeCloseTo(x.y - origin.y, 8);
    expect(grip[2]).toBeCloseTo(y.x - origin.x, 8);
    expect(grip[3]).toBeCloseTo(y.y - origin.y, 8);
  });
});

describe("the crank momentum", () => {
  test("accelerates continuously instead of jumping to full speed", () => {
    const state = advanceCrank({ angle: 1, velocity: 0 }, true, 1 / 60);
    expect(state.angle).toBeGreaterThan(1);
    expect(state.velocity).toBeGreaterThan(0);
    expect(state.velocity).toBeLessThan(2);
  });

  test("coasts to a stop without returning to the initial position", () => {
    let state = { angle: 1, velocity: 4 };
    let previous = state;
    for (let frame = 0; frame < 120; frame++) {
      state = advanceCrank(state, false, 1 / 60);
      expect(state.angle).toBeGreaterThanOrEqual(previous.angle);
      expect(state.velocity).toBeLessThanOrEqual(previous.velocity);
      previous = state;
    }
    expect(state.velocity).toBe(0);
    expect(state.angle).toBeGreaterThan(1.3);
    expect(state.angle).toBeLessThan(1.6);
    expect(advanceCrank(state, false, 1)).toEqual(state);
  });

  test("moves at the same speed on 60 Hz and 144 Hz displays", () => {
    const run = (rate: number) => {
      let state = { angle: 0, velocity: 0 };
      for (let frame = 0; frame < rate; frame++) state = advanceCrank(state, true, 1 / rate);
      return state;
    };
    expect(run(60).angle).toBeCloseTo(run(144).angle, 8);
    expect(run(60).velocity).toBeCloseTo(run(144).velocity, 8);
  });
});
