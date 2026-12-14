"""Franchise trading API client: one file, Python 3.9+, no packages needed for REST.

    from franchise_client import Franchise

    fr = Franchise(key="fk_…", secret="…", base_url="http://localhost:7878")
    print(fr.book("KC")["bids"][:3])
    order = fr.place_order("KC", "buy", qty=1, price="9.20", client_order_id="my-first-order")
    print(order)
    fr.cancel_all("KC")

    # most player markets trade by quote: ask the desk, then take it within 10 seconds
    q = fr.quote("MAHOMES", 5)["quote"]
    fr.accept_quote(q["id"], "buy")

The socket needs the `websockets` package (pip install websockets); see stream() below.

Every account call is signed: HMAC-SHA256 under your secret of
    timestamp_ms + METHOD + path?query + body
sent as FR-API-KEY, FR-API-TIMESTAMP and FR-API-SIGNATURE. Errors raise FranchiseError
with the API's code ("rejected", "rate_limited", …); a 429 carries retry_after seconds.
"""

from __future__ import annotations

import hashlib
import hmac
import json
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Optional

__all__ = ["Franchise", "FranchiseError", "sign"]


def sign(secret: str, timestamp_ms: str, method: str, path_and_query: str, body: str = "") -> str:
    """The signature the API expects, as lowercase hex."""
    message = f"{timestamp_ms}{method.upper()}{path_and_query}{body}".encode()
    return hmac.new(secret.encode(), message, hashlib.sha256).hexdigest()


class FranchiseError(Exception):
    def __init__(self, status: int, code: str, message: str, retry_after: Optional[float] = None):
        super().__init__(f"{status} {code}: {message}")
        self.status = status
        self.code = code
        self.message = message
        self.retry_after = retry_after


class Franchise:
    def __init__(self, key: Optional[str] = None, secret: Optional[str] = None, base_url: str = "http://localhost:7878", timeout: float = 10.0):
        self.key = key
        self.secret = secret
        self.base_url = base_url.rstrip("/")
        self.timeout = timeout
        # server clock minus ours, in ms; sync_clock() sets it if yours drifts
        self.clock_offset_ms = 0

    # -- plumbing -------------------------------------------------------------

    def _request(self, method: str, path: str, params: Optional[dict] = None, body: Optional[dict] = None, signed: bool = False) -> Any:
        query = urllib.parse.urlencode({k: v for k, v in (params or {}).items() if v is not None})
        path_and_query = f"{path}?{query}" if query else path
        data = json.dumps(body, separators=(",", ":")) if body is not None else ""
        headers = {"Accept": "application/json"}
        if data:
            headers["Content-Type"] = "application/json"
        if signed:
            if not (self.key and self.secret):
                raise FranchiseError(0, "missing_key", "this call needs an API key and its secret")
            ts = str(int(time.time() * 1000) + self.clock_offset_ms)
            headers["FR-API-KEY"] = self.key
            headers["FR-API-TIMESTAMP"] = ts
            headers["FR-API-SIGNATURE"] = sign(self.secret, ts, method, path_and_query, data)
        req = urllib.request.Request(self.base_url + path_and_query, data=data.encode() if data else None, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as r:
                return json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            try:
                err = json.loads(e.read())["error"]
            except Exception:
                err = {"code": "http_error", "message": e.reason}
            retry = e.headers.get("Retry-After")
            raise FranchiseError(e.code, err.get("code", "error"), err.get("message", ""), float(retry) if retry else None) from None

    def sync_clock(self) -> int:
        """Match the server clock (signed requests must be within 10 s of it)."""
        before = time.time() * 1000
        server = self.server_time()
        after = time.time() * 1000
        self.clock_offset_ms = int(server - (before + after) / 2)
        return self.clock_offset_ms

    # -- market data (no key) -------------------------------------------------

    def server_time(self) -> int:
        return self._request("GET", "/v1/time")["serverTime"]

    def markets(self, league: Optional[str] = None, kind: Optional[str] = None) -> list:
        """league: pro, college or spain. kind: team or player."""
        return self._request("GET", "/v1/markets", {"league": league, "kind": kind})["markets"]

    def market(self, symbol: str) -> dict:
        return self._request("GET", f"/v1/markets/{symbol}")

    def book(self, symbol: str, depth: int = 20) -> dict:
        return self._request("GET", f"/v1/markets/{symbol}/book", {"depth": depth})

    def trades(self, symbol: str, limit: int = 50) -> list:
        return self._request("GET", f"/v1/markets/{symbol}/trades", {"limit": limit})["trades"]

    def candles(self, symbol: str, tf: int = 60, limit: int = 500) -> list:
        return self._request("GET", f"/v1/markets/{symbol}/candles", {"tf": tf, "limit": limit})["candles"]

    def funding(self, symbol: str, limit: int = 48) -> dict:
        return self._request("GET", f"/v1/markets/{symbol}/funding", {"limit": limit})

    # -- your account (signed; a read-only key is enough) ---------------------

    def account(self) -> dict:
        return self._request("GET", "/v1/account", signed=True)

    def positions(self) -> list:
        return self._request("GET", "/v1/positions", signed=True)["positions"]

    def open_orders(self, market: Optional[str] = None) -> list:
        return self._request("GET", "/v1/orders", {"market": market}, signed=True)["orders"]

    def fills(self, market: Optional[str] = None, limit: int = 100) -> list:
        return self._request("GET", "/v1/fills", {"market": market, "limit": limit}, signed=True)["fills"]

    def funding_payments(self, market: Optional[str] = None, limit: int = 100) -> list:
        return self._request("GET", "/v1/funding-payments", {"market": market, "limit": limit}, signed=True)["payments"]

    # -- trading (signed with a key that can trade) ---------------------------

    def place_order(self, market: str, side: str, qty, price=None, type: str = "limit", tif: Optional[str] = None,
                    post_only: bool = False, reduce_only: bool = False, client_order_id: Optional[str] = None) -> dict:
        """side: buy or sell. qty: whole contracts. price: a multiple of the market's tick (limit orders).
        A client_order_id makes a retry safe: the same id within a day returns the first answer."""
        body: dict = {"market": market, "side": side, "type": type, "qty": str(qty)}
        if price is not None:
            body["price"] = str(price)
        if tif:
            body["tif"] = tif
        if post_only:
            body["postOnly"] = True
        if reduce_only:
            body["reduceOnly"] = True
        if client_order_id:
            body["clientOrderId"] = client_order_id
        return self._request("POST", "/v1/orders", body=body, signed=True)

    def cancel_order(self, order_id: int) -> dict:
        return self._request("DELETE", f"/v1/orders/{order_id}", signed=True)

    def cancel_by_client_id(self, client_order_id: str) -> dict:
        return self._request("DELETE", "/v1/orders", {"clientOrderId": client_order_id}, signed=True)

    def cancel_all(self, market: Optional[str] = None) -> dict:
        return self._request("DELETE", "/v1/orders", {"market": market}, signed=True)

    def close_position(self, market: str) -> dict:
        return self._request("POST", f"/v1/positions/{market}/close", signed=True)

    def set_leverage(self, market: str, leverage: int) -> dict:
        return self._request("POST", "/v1/leverage", body={"market": market, "leverage": leverage}, signed=True)

    # -- quotes, in markets whose venue is "rfq" --------------------------------

    def quote(self, market: str, qty) -> dict:
        """A firm two-way price from the desk for qty contracts: {"quote": {"id", "bid", "ask",
        "maxBuyQty", "maxSellQty", "expiresMs", …}}. A side the desk has no room for is None."""
        return self._request("POST", "/v1/rfq", body={"market": market, "qty": str(qty)}, signed=True)

    def accept_quote(self, quote_id: int, side: str, reduce_only: bool = False) -> dict:
        """Take a quote whole: side "buy" pays its ask, "sell" gets its bid. Raises FranchiseError
        with code quote_expired or quote_void when it's time to ask again."""
        body: dict = {"side": side}
        if reduce_only:
            body["reduceOnly"] = True
        return self._request("POST", f"/v1/rfq/{quote_id}/accept", body=body, signed=True)

    # -- the socket -----------------------------------------------------------

    async def stream(self, market: Optional[str] = None):
        """Yield socket messages: markets every second, the book and its order flow for `market`,
        and your account every second once signed in. Needs `pip install websockets`.

            async for msg in fr.stream("KC"):
                if msg["t"] == "book": ...
        """
        import websockets  # type: ignore

        url = self.base_url.replace("http", "ws", 1) + "/v1/ws"
        async with websockets.connect(url, max_size=None) as ws:
            if self.key and self.secret:
                ts = str(int(time.time() * 1000) + self.clock_offset_ms)
                await ws.send(json.dumps({"op": "auth", "key": self.key, "ts": int(ts), "sign": sign(self.secret, ts, "GET", "/v1/ws")}))
            if market:
                await ws.send(json.dumps({"op": "subscribe", "market": market}))
            async for raw in ws:
                yield json.loads(raw)


if __name__ == "__main__":
    import sys

    fr = Franchise(base_url=sys.argv[1] if len(sys.argv) > 1 else "http://localhost:7878")
    print("server time", fr.server_time())
    for m in sorted(fr.markets(kind="team"), key=lambda m: -m["mark"])[:5]:
        print(f'{m["symbol"]:>8} {m["league"]:<8} {m["mark"]:>10.3f}  {m["name"]}')
