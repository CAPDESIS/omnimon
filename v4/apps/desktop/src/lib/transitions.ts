import { cubicOut } from "svelte/easing";
import type { FadeParams, ScaleParams } from "svelte/transition";

export const defaultDuration = 200;

export const fadeConfig: FadeParams = {
  duration: defaultDuration,
  easing: cubicOut,
};

export const scaleConfig: ScaleParams = {
  duration: defaultDuration,
  easing: cubicOut,
  start: 0.95,
};
