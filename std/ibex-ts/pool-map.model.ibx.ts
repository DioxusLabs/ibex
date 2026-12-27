// Model of the byte-key map, checked against a reference map. Keys are spans of the text "aab", and
// "a" appears at two offsets, so equal keys do not always share an offset.
import {
  bytes, fail, requires, u32, type InOut, type Ranged, type ViewBundle, type i32, type u32,
} from "@ibex/prelude";
import { poolMapDeleteSlice, poolMapFindRange, poolMapInsert } from "@ibex/std/map";

type State = ViewBundle<{
  readonly offs: InOut<Int32Array>;
  readonly lens: InOut<Int32Array>;
  readonly hashes: InOut<Uint32Array>;
  readonly vals: InOut<Int32Array>;
  readonly states: InOut<Uint8Array>;
  readonly text: InOut<Uint8Array>;
  readonly want: InOut<Uint8Array>; // want[k] is the value key k should have, or 0 when absent
  readonly seed: InOut<Uint8Array>;
}>;

// Spans 0 to 3 are "", "a", "aa" and "ab". Span 4 is the other "a" and span 5 is "" at the end of the
// text. Spans 6 to 8 are not inside the text.
function spanStart(i: i32): i32 {
  return i === 7 ? -1 : i === 5 ? 3 : i === 6 ? 2 : i === 3 || i === 4 ? 1 : 0;
}
function spanLength(i: i32): i32 {
  return i === 8 ? -1 : i === 0 || i === 5 ? 0 : i === 1 || i === 4 || i === 7 ? 1 : 2;
}

export function modelInit(s: State, seed: Ranged<i32, 0, 7>): void {
  requires(s.offs.length === 3 && s.lens.length === 3 && s.hashes.length === 3 && s.vals.length === 3);
  requires(s.states.length === 3 && s.text.length === 3 && s.want.length === 4 && s.seed.length === 1);
  s.text[0] = 97;
  s.text[1] = 97;
  s.text[2] = 98;
  s.seed[0] = seed;
}

export function actionInsert(s: State, span: Ranged<i32, 0, 8>, v: Ranged<i32, 1, 2>): boolean {
  const seed: u32 = u32(s.seed[0]);
  const k: i32 = span === 4 ? 1 : span >= 5 ? 0 : span;
  let used: i32 = 0;
  for (let i: i32 = 0; i < 4; i++) {
    if (s.want[i] !== 0) used = used + 1;
  }
  const at: i32 = poolMapInsert(
    s.offs, s.lens, s.hashes, s.vals, s.states, s.text, spanStart(span), spanLength(span), v, seed, u32(7),
  );
  const fits: boolean = span <= 5 && (s.want[k] !== 0 || used < 3);
  if ((at >= 0) !== fits) fail(1, "insert was wrong about whether the key fits");
  if (at < 0) return false;
  s.want[k] = v;
  return true;
}

export function actionDelete(s: State, k: Ranged<i32, 0, 3>): boolean {
  const seed: u32 = u32(s.seed[0]);
  const deleted: boolean = k === 0
    ? poolMapDeleteSlice(s.offs, s.lens, s.hashes, s.vals, s.states, s.text, bytes(""), seed, u32(7))
    : k === 1
    ? poolMapDeleteSlice(s.offs, s.lens, s.hashes, s.vals, s.states, s.text, bytes("a"), seed, u32(7))
    : k === 2
    ? poolMapDeleteSlice(s.offs, s.lens, s.hashes, s.vals, s.states, s.text, bytes("aa"), seed, u32(7))
    : poolMapDeleteSlice(s.offs, s.lens, s.hashes, s.vals, s.states, s.text, bytes("ab"), seed, u32(7));
  if (deleted !== (s.want[k] !== 0)) fail(2, "delete was wrong about whether the key exists");
  s.want[k] = 0;
  return deleted;
}

export function alwaysMatchesReference(s: State): boolean {
  const seed: u32 = u32(s.seed[0]);
  for (let i: i32 = 0; i < 9; i++) {
    const at: i32 = poolMapFindRange(
      s.offs, s.lens, s.hashes, s.states, s.text, s.text, spanStart(i), spanStart(i) + spanLength(i), seed, u32(7),
    );
    const k: i32 = i === 4 ? 1 : i === 5 ? 0 : i;
    if (k > 3) {
      if (at !== -1) return false;
    } else if (at < 0) {
      if (s.want[k] !== 0) return false;
    } else if (s.vals[at] !== s.want[k]) return false;
  }
  return true;
}
