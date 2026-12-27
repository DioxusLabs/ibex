// Model of the two i32 maps, checked against a reference map. Five keys share four slots, so chains
// collide and wrap, and the map also fills up.
import { fail, requires, u32, type InOut, type Ranged, type ViewBundle, type i32, type u32 } from "@ibex/prelude";
import {
  bsMapI32Delete, bsMapI32FastDelete, bsMapI32FastFind, bsMapI32FastInsert, bsMapI32Find, bsMapI32Insert,
} from "@ibex/std/map";

type State = ViewBundle<{
  readonly keys: InOut<Int32Array>;
  readonly vals: InOut<Int32Array>;
  readonly states: InOut<Uint8Array>;
  readonly want: InOut<Uint8Array>; // want[k] is the value key k should have, or 0 when absent
  readonly config: InOut<Uint8Array>; // hash seed, then 1 for the fast map
}>;

// With these seeds, both maps have deletes that must move entries across the end of the table.
export function modelInit(s: State, seed: Ranged<i32, 12, 15>, fast: Ranged<i32, 0, 1>): void {
  requires(s.keys.length === 4 && s.vals.length === 4 && s.states.length === 4);
  requires(s.want.length === 5 && s.config.length === 2);
  s.config[0] = seed;
  s.config[1] = fast;
}

function find(s: State, k: i32): i32 {
  const seed: u32 = u32(s.config[0]);
  return s.config[1] === 1 ? bsMapI32FastFind(s.keys, s.states, k, seed) : bsMapI32Find(s.keys, s.states, k, seed, u32(7));
}

export function actionInsert(s: State, k: Ranged<i32, 0, 4>, v: Ranged<i32, 1, 2>): boolean {
  const seed: u32 = u32(s.config[0]);
  let used: i32 = 0;
  for (let i: i32 = 0; i < 5; i++) {
    if (s.want[i] !== 0) used = used + 1;
  }
  const at: i32 = s.config[1] === 1
    ? bsMapI32FastInsert(s.keys, s.vals, s.states, k, v, seed)
    : bsMapI32Insert(s.keys, s.vals, s.states, k, v, seed, u32(7));
  const fits: boolean = s.want[k] !== 0 || used < 4;
  if ((at >= 0) !== fits) fail(1, "insert was wrong about whether the key fits");
  if (at < 0) return false;
  s.want[k] = v;
  return true;
}

export function actionDelete(s: State, k: Ranged<i32, 0, 4>): boolean {
  const seed: u32 = u32(s.config[0]);
  const deleted: boolean = s.config[1] === 1
    ? bsMapI32FastDelete(s.keys, s.vals, s.states, k, seed)
    : bsMapI32Delete(s.keys, s.vals, s.states, k, seed, u32(7));
  if (deleted !== (s.want[k] !== 0)) fail(2, "delete was wrong about whether the key exists");
  s.want[k] = 0;
  return deleted;
}

export function alwaysMatchesReference(s: State): boolean {
  for (let k: i32 = 0; k < 5; k++) {
    const at: i32 = find(s, k);
    if (at < 0) {
      if (s.want[k] !== 0) return false;
    } else if (s.vals[at] !== s.want[k]) return false;
  }
  return true;
}
