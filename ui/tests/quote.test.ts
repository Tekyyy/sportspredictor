import { test } from "node:test";
import { equal, deepEqual, ok } from "node:assert/strict";
import { askAgain, byQuote, localExpiry, quoteSide, roomText, secondsLeft } from "../src/lib/quote.ts";

const q = { qty: "5", bid: "158.62", ask: "159.71", maxBuyQty: "20", maxSellQty: "35", createdMs: 1_000, expiresMs: 11_000 };

test("quoteSide: buying pays the ask, selling gets the bid", () => {
  deepEqual(quoteSide(q, "buy"), { price: 159.71, max: 20 });
  deepEqual(quoteSide(q, "sell"), { price: 158.62, max: 35 });
  deepEqual(quoteSide({ ...q, ask: null, maxBuyQty: "2" }, "buy"), { price: null, max: 2 });
});

test("localExpiry: the quote's lifetime from when it arrived, whatever this clock says", () => {
  equal(localExpiry(q, 500), 10_500);
  equal(localExpiry(q, 99_000), 109_000);
});

test("secondsLeft rounds up and stops at zero", () => {
  equal(secondsLeft(10_500, 10_000), 1);
  equal(secondsLeft(10_500, 500), 10);
  equal(secondsLeft(10_500, 11_000), 0);
});

test("roomText says how much the desk can do", () => {
  equal(roomText("buy", 20), "Right now the desk can sell you up to 20 contracts.");
  equal(roomText("sell", 1), "Right now the desk can buy up to 1 contract from you.");
  equal(roomText("buy", 0), "The desk can't sell you any more right now.");
  equal(roomText("sell", 0), "The desk can't buy any more from you right now.");
});

test("byQuote: markets whose venue is rfq", () => {
  ok(byQuote({ venue: "rfq" }));
  ok(!byQuote({ venue: "book" }));
  ok(!byQuote({}), "markets from before venues trade on the book");
});

test("askAgain: the errors that mean the price is gone, not the trade refused", () => {
  ok(askAgain("This quote has expired. Ask for a new price."));
  ok(askAgain("The price moved since this quote (a game update). Ask for a new price."));
  ok(askAgain("quote not found — it was used, or it expired"));
  ok(!askAgain("insufficient margin: this order needs $5.00 more collateral"));
});
