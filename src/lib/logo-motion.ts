import { JINGLE_LOOP } from "./jingle";

// Orthographic camera: 25 degrees of yaw and 8 degrees of elevation. Every
// circular part uses this same plane; the handle extends along its normal.
const YAW = (25 * Math.PI) / 180;
const PITCH = (8 * Math.PI) / 180;
const XX = Math.cos(YAW);
const XY = -Math.sin(YAW) * Math.sin(PITCH);
const YY = Math.cos(PITCH);
const ZX = Math.sin(YAW);
const ZY = Math.cos(YAW) * Math.sin(PITCH);

export type LogoMatrix = readonly [number, number, number, number, number, number];
export type CrankState = { angle: number; velocity: number };
export const CRANK_ATTACHMENT = { x: 173.6, y: -161.82 };
// The rear collar is wider than the 44-unit end cap.
export const GRIP_RADIUS = 48;
export const CASE_FLOOR = 303;

export function projectLogoPoint(x: number, y: number, z: number) {
  return { x: 685 + XX * x + ZX * z, y: 658 + XY * x + YY * y + ZY * z };
}

export function crankPose(angle: number): { arm: LogoMatrix; grip: LogoMatrix } {
  const cos = Math.cos(angle);
  const sin = Math.sin(angle);
  const axle = projectLogoPoint(0, 0, 50);
  const { x, y } = CRANK_ATTACHMENT;
  const grip = projectLogoPoint(x * cos - y * sin, x * sin + y * cos, 50);
  return {
    arm: [XX * cos, XY * cos + YY * sin, -XX * sin, -XY * sin + YY * cos, axle.x, axle.y],
    grip: [XX, XY, 0, YY, grip.x, grip.y],
  };
}

export function svgMatrix(matrix: LogoMatrix): string {
  return `matrix(${matrix.map((value) => Number(value.toFixed(6))).join(" ")})`;
}

export function advanceCrank(state: CrankState, held: boolean, seconds: number): CrankState {
  if (seconds <= 0 || (!held && state.velocity === 0)) return state;
  const target = held ? (2 * Math.PI) / JINGLE_LOOP : 0;
  const response = held ? 0.09 : 0.11;
  const decay = Math.exp(-seconds / response);
  const velocity = target + (state.velocity - target) * decay;
  const angle = state.angle + target * seconds + (state.velocity - target) * response * (1 - decay);
  return { angle, velocity: !held && velocity < 0.01 ? 0 : velocity };
}
