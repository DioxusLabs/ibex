// Model of a client using a three-slot pool. The client remembers the last two handles it was given
// for each slot, so it can also present handles that should no longer work.
import { fail, requires, type InOut, type Ranged, type ViewBundle, type i32 } from "@ibex/prelude";
import { slotAlloc, slotFree, slotIsLive } from "@ibex/std/pool";

type State = ViewBundle<{
  readonly gens: InOut<Int32Array>;
  readonly free: InOut<Int32Array>;
  readonly counts: InOut<Int32Array>; // nextFresh, freeTop, liveCount
  readonly held: InOut<Int32Array>;
  readonly stale: InOut<Int32Array>;
  readonly owned: InOut<Uint8Array>;
}>;

export function modelInit(s: State, start: Ranged<i32, 0, 2>): void {
  requires(s.gens.length === 3 && s.free.length === 3 && s.counts.length === 3);
  requires(s.held.length === 3 && s.stale.length === 3 && s.owned.length === 3);
  if (start === 0) return;
  // One slot, or three freed in order, after 1,073,741,822 allocations each.
  const used: i32 = start === 1 ? 1 : 3;
  for (let i: i32 = 0; i < used; i++) {
    s.gens[i] = 2147483644;
    s.held[i] = 2147483643;
    s.stale[i] = 2147483641;
    s.free[i] = i;
  }
  s.counts[0] = used;
  s.counts[1] = used;
}

export function actionAlloc(s: State): boolean {
  let usable: boolean = false;
  for (let i: i32 = 0; i < 3; i++) {
    if (s.owned[i] === 0 && s.gens[i] < 2147483646) usable = true;
  }
  const r = slotAlloc(s.gens, s.free, s.counts[0], s.counts[1], s.counts[2]);
  if (!r.ok) {
    if (usable) fail(1, "allocation failed with a usable slot left");
    return false;
  }
  const i: i32 = r.index;
  if (!usable) fail(2, "allocated a worn-out slot");
  if (s.owned[i] !== 0) fail(3, "allocated a slot that is in use");
  if (r.gen === s.held[i] || r.gen === s.stale[i]) fail(4, "reissued an old handle");
  s.stale[i] = s.held[i];
  s.held[i] = r.gen;
  s.owned[i] = 1;
  s.counts[0] = r.nextFresh;
  s.counts[1] = r.freeTop;
  s.counts[2] = r.liveCount;
  return true;
}

export function actionFree(s: State, i: Ranged<i32, 0, 2>, old: boolean): boolean {
  const gen: i32 = old ? s.stale[i] : s.held[i];
  const r = slotFree(s.gens, s.free, s.counts[0], s.counts[1], s.counts[2], i, gen);
  const valid: boolean = !old && s.owned[i] !== 0;
  if (r.ok !== valid) fail(5, "freed a dead handle or refused a live one");
  if (!r.ok) return false;
  s.owned[i] = 0;
  s.counts[0] = r.nextFresh;
  s.counts[1] = r.freeTop;
  s.counts[2] = r.liveCount;
  return true;
}

export function alwaysHandlesMatch(s: State): boolean {
  let live: i32 = 0;
  for (let i: i32 = 0; i < 3; i++) {
    if (s.owned[i] !== 0) live = live + 1;
    if (slotIsLive(s.gens, i, s.held[i]) !== (s.owned[i] !== 0)) return false;
    if (slotIsLive(s.gens, i, s.stale[i])) return false;
  }
  return live === s.counts[2];
}

// Generations only rise, so a run from an empty pool has to be cut somewhere.
export function modelBound(s: State): boolean {
  for (let i: i32 = 0; i < 3; i++) {
    if (s.gens[i] > 6 && s.gens[i] < 2147483644) return false;
  }
  return true;
}

// What a pool built only by these calls looks like. `--prove` needs it to rule out impossible states.
export function alwaysWellFormed(s: State): boolean {
  const fresh: i32 = s.counts[0];
  const top: i32 = s.counts[1];
  if (fresh < 0 || fresh > 3 || top < 0 || top > fresh) return false;
  for (let i: i32 = 0; i < 3; i++) {
    let onStack: i32 = 0;
    for (let j: i32 = 0; j < top; j++) {
      if (s.free[j] === i) onStack = onStack + 1;
    }
    const gen: i32 = s.gens[i];
    const inUse: boolean = s.owned[i] !== 0;
    if (i >= fresh && (gen !== 0 || inUse || s.held[i] !== 0)) return false;
    if (gen < 0 || gen > 2147483646 || (gen & 1) !== (inUse ? 1 : 0)) return false;
    // Free slots are on the stack exactly once, unless they are fresh or worn out.
    const reusable: boolean = i < fresh && !inUse && gen < 2147483646;
    if (onStack !== (reusable ? 1 : 0)) return false;
    // Handles are odd and only get newer.
    if (s.held[i] < 0 || s.held[i] > gen || s.stale[i] < 0 || s.stale[i] > s.held[i]) return false;
    if (s.stale[i] === s.held[i] && s.held[i] !== 0) return false;
  }
  for (let j: i32 = 0; j < top; j++) {
    if (s.free[j] < 0 || s.free[j] >= 3) return false;
  }
  return true;
}
