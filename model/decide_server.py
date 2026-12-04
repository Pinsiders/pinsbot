"""Optional local decision model for pinmaker-mvp's smart resolution.

Serves POST /decide on 127.0.0.1:8090 with GLiNER2.5-Decide (Fastino, Apache 2.0, runs on CPU).

  request:  {"text": "...", "fields": {"action": ["long", "short", "close", "none"], ...}}
  response: {"action": {"label": "long", "confidence": 0.93}, ...}

The Rust side uses an answer only when its confidence is at least MVP_MODEL_MIN_CONFIDENCE, and
only for a missing action or market; sizes and leverage never come from here.

Setup:  pip install "gliner2[local]"   then   python model/decide_server.py
Point pinmaker-mvp at it with MVP_MODEL_URL=http://127.0.0.1:8090

Needs a live test: the model card shows classify_text returning labels, not confidences. This
server asks for confidences (include_confidence=True) and, if the installed gliner2 does not
support that, returns "confidence": null, which pinmaker-mvp treats as not confident (it then
refuses the incomplete post instead of guessing).
"""

import json
from http.server import BaseHTTPRequestHandler, HTTPServer

from gliner2 import AutoExtractor

MODEL = AutoExtractor.from_pretrained("fastino/GLiNER2.5-Decide")


def decide(text, fields):
    try:
        raw = MODEL.classify_text(text, fields, include_confidence=True)
    except TypeError:
        raw = MODEL.classify_text(text, fields)
    out = {}
    for key in fields:
        value = raw.get(key)
        if isinstance(value, dict):
            out[key] = {"label": value.get("label"), "confidence": value.get("confidence")}
        elif isinstance(value, (list, tuple)) and value and isinstance(value[0], (list, tuple)):
            out[key] = {"label": value[0][0], "confidence": value[0][1]}
        else:
            out[key] = {"label": value, "confidence": None}
    return out


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != "/decide":
            self.send_error(404)
            return
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        fields = {k: list(v) for k, v in (body.get("fields") or {}).items()}
        result = json.dumps(decide(str(body.get("text", ""))[:1000], fields)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(result)))
        self.end_headers()
        self.wfile.write(result)

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    HTTPServer(("127.0.0.1", 8090), Handler).serve_forever()
