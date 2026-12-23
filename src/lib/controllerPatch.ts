import { driverById, driverOptions } from "./pidev/drivers";
import type { Controller, Machine } from "./types";

/** Another controller. Marlin's is kept as a family of the G-code lasers, with its own power scale: S 0-255 where GRBL's is
 *  mostly 0-1000, so a power meant for one isn't sent to the other. */
export function controllerPatch(m: Machine, c: Controller | "marlin"): Partial<Machine> {
  if (c === "marlin") return { controller: "grbl", family: "marlin", sMax: 255, dynamicPower: false, arcFitting: false, options: driverOptions(driverById("marlin")!, undefined) };
  return { controller: c, ...(m.family === "marlin" ? { family: "" } : {}) };
}
