// Reserve stock, then charge the customer. Each effect is sent up to three times, because a missing
// reply does not say whether the provider acted. Every attempt uses the same key, so the provider can
// ignore repeats. `checkout.model.ibx.ts` checks this against lost replies and crashes.
import { certify, requires, type Generator, type Value, type i32 } from "@ibex/prelude";

export type Effect = Value<{ readonly op: i32; readonly key: i32 }>; // op 1 reserves, op 2 charges
export type Reply = Value<{ readonly ok: boolean }>;

/** Returns 0 when paid, 1 when the stock could not be reserved, 2 when the charge was never confirmed. */
export function* checkout(order: i32): Generator<Effect, i32, Reply> {
  certify("no-alloc", "no-trap", "terminates");
  requires(order > 0);
  let reserved: boolean = false;
  for (let attempt: i32 = 0; attempt < 3; attempt++) {
    const reply: Reply = yield { op: 1, key: order };
    if (reply.ok) {
      reserved = true;
      break;
    }
  }
  if (!reserved) return 1;
  for (let attempt: i32 = 0; attempt < 3; attempt++) {
    const reply: Reply = yield { op: 2, key: order };
    if (reply.ok) return 0;
  }
  return 2;
}
