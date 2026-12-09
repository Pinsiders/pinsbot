"""A stand-in for the bot's site API, for previewing apps/web without starting the bot (which
would sync stream rules on the real X app). Serves /api/config with the code tables read from
crates/bot/src/codes.rs, and answers /api/me as signed out. Local use only."""

import json
import os
import re
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = (ROOT / "crates/bot/src/codes.rs").read_text()


def table(name):
    body = re.search(rf"pub const {name}: &\[\(&str, &str\)\] = &\[(.*?)\];", SRC, re.S).group(1)
    return re.findall(r'\("([^"]+)", "([^"]+)"\)', body)


def group(ticker):
    if ticker in ("US500", "TECH100", "JP225", "KR200"):
        return "Indices"
    if ticker in ("XAU", "XAG", "CL", "BZ"):
        return "Commodities"
    return "Stocks, ETFs and pre-IPO"


CONFIG = {
    "bot": "pinsbot",
    "network": "testnet",
    "chain_id": 1,
    "rpc": "https://testnet-api.popdex.xyz/api/v1/web3/rpc",
    "fee": {"rate": "0.00005", "builder": "0x0000000000000000000000000000000000000000"},
    "min_trade_usd": 15,
    "agent_days": 30,
    "exec": "paper",
    "default_venue": "PopDEX",
    "codes": {
        "ctc": [[c, "kPEPE" if t == "KPEPE" else t] for c, t in table("CTC")],
        "ttc": [[c, t, group(t)] for c, t in table("TTC")],
        "reserved": [list(r) for r in table("RESERVED")],
    },
    "strikes_to_block": 2,
    "admin": "pinsiderorg",
}


# MOCK_ME=blocked previews a signed-in user blocked after two strikes
BLOCKED_ME = {
    "wallet": "0x0000000000000000000000000000000000000abc",
    "x": {"handle": "ana", "user_id": "111"},
    "default_venue": "PopDEX",
    "popdex": {"agent": None, "fee": None, "ready": False, "blocked": "blocked"},
    "ready": False,
    "blocked": "this account is blocked after two commands PINS could not read",
    "strikes": [
        {"at_ms": 1796200000000, "text": "@bigaccount @pinsbot lzzz50", "reason": "unknown market code \"zzz\" (\"lzzz50\")"},
        {"at_ms": 1796203600000, "text": "@pinsbot l0b50", "reason": "leverage 0 cannot be used (\"l0b50\")"},
    ],
    "blocked_ms": 1796203600000,
}


class Handler(BaseHTTPRequestHandler):
    def _send(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path.startswith("/api/config"):
            self._send(200, CONFIG)
        elif self.path.startswith("/api/me"):
            if os.environ.get("MOCK_ME") == "blocked":
                self._send(200, BLOCKED_ME)
            else:
                self._send(401, {"error": "not signed in"})
        else:
            self._send(404, {"error": "not in the stand-in"})

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8080
    HTTPServer(("127.0.0.1", port), Handler).serve_forever()
