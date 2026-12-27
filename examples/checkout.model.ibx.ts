// Model of one checkout running against an unreliable provider and an unreliable process.
//
// Assumptions:
// - The provider may act and its reply still be lost. It ignores a repeated key.
// - Progress is saved before each request is sent. Without that, a crash after the charge can go back to
//   the reservation step, fail there, and report that nothing was bought.
// - A crash loses everything except the last saved copy of the workflow. What the provider did stays.
// - A reply to a request made before a crash is dropped, not delivered to the resumed workflow.
import { fail, requires, type In, type InOut, type ViewBundle, type i32 } from "@ibex/prelude";
import { checkout_FRAME_BYTES, checkout_next, checkout_start } from "./checkout.ibx.ts";

type State = ViewBundle<{
  readonly frame: InOut<Uint8Array>; // the workflow's own progress
  readonly step: InOut<Int32Array>; // status, op, key and result, then whether the last reply arrived
  readonly savedFrame: InOut<Uint8Array>;
  readonly savedStep: InOut<Int32Array>;
  readonly charges: InOut<Uint8Array>; // charges[i] counts charges made with key 7 + i
  readonly reserved: InOut<Uint8Array>;
}>;

export function modelInit(s: State): void {
  requires(s.frame.length === checkout_FRAME_BYTES && s.savedFrame.length === checkout_FRAME_BYTES);
  requires(s.step.length === 5 && s.savedStep.length === 5);
  requires(s.charges.length === 4 && s.reserved.length === 1);
  const step = checkout_start(s.frame, 7);
  s.step[0] = step.status;
  s.step[1] = step.y_op;
  s.step[2] = step.y_key;
  for (let i: i32 = 0; i < checkout_FRAME_BYTES; i++) s.savedFrame[i] = s.frame[i];
  for (let i: i32 = 0; i < 5; i++) s.savedStep[i] = s.step[i];
}

export function actionReply(s: State, acted: boolean, ok: boolean): boolean {
  if (s.step[0] !== 0 || (ok && !acted)) return false;
  if (!isSaved(s)) return false;
  if (acted && s.step[1] === 2) {
    const i: i32 = s.step[2] - 7;
    if (i < 0 || i > 3) fail(1, "charged with an unexpected key");
    if (s.charges[i] === 0) s.charges[i] = 1;
  }
  if (acted && s.step[1] === 1) s.reserved[0] = 1;
  const step = checkout_next(s.frame, { ok: ok });
  if (step.status < 0) fail(2, "the workflow rejected its own frame");
  s.step[0] = step.status;
  s.step[1] = step.y_op;
  s.step[2] = step.y_key;
  s.step[3] = step.r_val;
  s.step[4] = ok ? 1 : 0;
  return true;
}

function isSaved(s: State): boolean {
  for (let i: i32 = 0; i < checkout_FRAME_BYTES; i++) {
    if (s.savedFrame[i] !== s.frame[i]) return false;
  }
  return true;
}

export function actionSave(s: State): boolean {
  return copyProgress(s.frame, s.step, s.savedFrame, s.savedStep);
}

export function actionCrash(s: State): boolean {
  return copyProgress(s.savedFrame, s.savedStep, s.frame, s.step);
}

function copyProgress(
  frame: In<Uint8Array>, step: In<Int32Array>, toFrame: InOut<Uint8Array>, toStep: InOut<Int32Array>,
): boolean {
  let changed: boolean = false;
  for (let i: i32 = 0; i < checkout_FRAME_BYTES; i++) {
    if (toFrame[i] !== frame[i]) changed = true;
    toFrame[i] = frame[i];
  }
  for (let i: i32 = 0; i < 5; i++) {
    if (toStep[i] !== step[i]) changed = true;
    toStep[i] = step[i];
  }
  return changed;
}

function chargeCount(s: State): i32 {
  return s.charges[0] + s.charges[1] + s.charges[2] + s.charges[3];
}

export function alwaysChargedAtMostOnce(s: State): boolean {
  return chargeCount(s) <= 1;
}

export function alwaysReservedBeforeCharging(s: State): boolean {
  return chargeCount(s) === 0 || s.reserved[0] === 1;
}

// Paid means charged. Giving up means the last reply never came.
export function alwaysFinishesForAReason(s: State): boolean {
  if (s.step[0] !== 1) return true;
  if (s.step[3] === 0) return chargeCount(s) === 1;
  return s.step[4] === 0 && (s.step[3] === 1 ? chargeCount(s) === 0 : s.reserved[0] === 1);
}
