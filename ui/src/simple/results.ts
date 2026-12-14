// What a close or an order actually did, in plain words for the toast.
// Pure: reads the exchange's acknowledgement, never assumes success.
import type { OrderAck } from "../api/types";

export interface Notice {
  title: string;
  body?: string;
  tone?: "up" | "down" | "info";
}

const count = (v: string | number): number => {
  const n = typeof v === "number" ? v : parseFloat(v);
  return Number.isFinite(n) ? Math.abs(n) : 0;
};
export const contractsLabel = (n: number): string => `${n.toLocaleString("en-US")} contract${n === 1 ? "" : "s"}`;

/** After POST /api/close on a holding of `held` contracts; `at` is the average price, formatted. */
export function closeResult(ack: Pick<OrderAck, "status" | "filled">, held: number, name: string, at?: string): Notice {
  const filled = count(ack.filled);
  if (filled === 0) {
    return { title: `Couldn't close ${name}`, body: "Nobody is trading near the current price right now. Try again in a moment.", tone: "down" };
  }
  if (filled < held) {
    return { title: `Closed ${filled.toLocaleString("en-US")} of ${contractsLabel(held)} of ${name}`, body: `${at ? `At ${at}. ` : ""}The rest couldn't close near the current price.` };
  }
  return { title: `Closed ${name}`, body: at ? `At ${at}` : undefined };
}

export interface OrderContext {
  type: "market" | "limit";
  dir: "up" | "down";
  requested: number;
  /** the signed size held before the order */
  current: number;
  name: string;
  /** the own price, formatted, for a resting order */
  limitText: string;
}

/** After POST /api/orders. */
export function orderResult(ack: Pick<OrderAck, "status" | "filled" | "remaining">, o: OrderContext): Notice {
  const filled = count(ack.filled);
  const tone = o.dir === "up" ? "up" : "down";
  if (filled === 0) {
    if (ack.status === "resting") return { title: `Order placed at ${o.limitText}`, body: "It fills when the price gets there. You can cancel it any time." };
    return { title: "Nothing filled — try setting your own price", body: "No one was trading close enough to the current price." };
  }

  const after = o.current + (o.dir === "up" ? filled : -filled);
  const side = (n: number) => (n > 0 ? "long" : "short");
  let title: string;
  if (after === 0) title = `Closed ${o.name}`;
  else if (o.current !== 0 && Math.sign(after) === Math.sign(o.current) && Math.abs(after) < Math.abs(o.current)) {
    title = `Reduced ${o.name} to ${contractsLabel(Math.abs(after))}, still ${side(after)}`;
  } else if (o.current !== 0 && Math.sign(after) !== Math.sign(o.current)) {
    title = `You're in: ${side(after)} ${contractsLabel(Math.abs(after))} of ${o.name}`;
  } else title = `You're in: ${side(after)} ${contractsLabel(filled)} of ${o.name}`;

  let body: string | undefined;
  if (ack.status === "partial") {
    body = o.type === "market" ? `The other ${Math.max(0, o.requested - filled).toLocaleString("en-US")} couldn't fill near the current price.` : `${count(ack.remaining).toLocaleString("en-US")} more wait at your price.`;
  }
  return { title, body, tone };
}
